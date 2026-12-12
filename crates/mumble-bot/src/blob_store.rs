//! On-disk blob cache under the configured blob directory.
//!
//! The store is a task of its own that owns every file operation, so the actor never awaits file I/O: the actor
//! queues a [`BlobRead`] request and parks the command, the task answers on the channel the request carries, and a
//! write is queued and forgotten. The queue is bounded; a read or a write that does not fit is not queued (a read
//! then counts as a miss, a write is counted in the statistics and the blob is fetched again some other time).
//!
//! Layout: `<dir>/<server>/<hh>/<hash-hex>`, where `<server>` is the lower-cased `host_port` with every character
//! outside `[a-z0-9._-]` replaced by `_`, and `<hh>` the first two hex digits of the hash. The key is the hash the
//! server announced and is not verified against the content (that would need a SHA-1 implementation), so the
//! per-server directory is what keeps one server from poisoning the entries of another. Writes go to a temporary
//! file in the same directory and are renamed into place, so bots of one server may share the directory and a
//! reader never sees half a file. A file that cannot be read counts as a miss.
//!
//! A crash during a write leaves its `<hash-hex>.tmp-<pid>-<n>` file behind. When the store starts it removes the
//! ones older than [`STALE_TEMP_AGE`]; a younger one may belong to a bot of the same server that is writing it.
//!
//! # The disk bound
//!
//! With a cap (`ResourceLimits::blob_disk_bytes`) the store keeps the blob files of its server directory under it and
//! sweeps the server directories nobody uses any more:
//!
//! - **Size and eviction.** At start the store sums the sizes of the blob files in the walk that removes stale temporary
//!   files, and then adds each completed write (subtracting the file a write replaces). When the sum passes the cap it
//!   rescans the directory and removes blob files, oldest modification time first, until the sum is at most
//!   [`EVICT_TO_PERCENT`] percent of the cap: the hysteresis keeps eviction from running at every write, and the rescan
//!   makes the stores of one server converge on the real size although each sees only its own writes between scans.
//!   Temporary files are neither counted nor evicted. A read hit sets the file's modification time to now, so a blob in
//!   use outlives one that is not; a failure to do so is ignored.
//! - **The sweep.** Each server directory holds a [`MARKER`] file (excluded from size and eviction) that the store
//!   touches when it starts and then at most once an hour. When it starts, the store removes the sibling server
//!   directories whose marker, or without one the directory itself, is older than [`SWEEP_AGE`], best effort and never
//!   its own. A bot that starts on a directory being removed loses at most a few blobs: writes recreate directories and
//!   a missing file is a miss.
//!
//! The bound is therefore per server directory: the total is the cap times the servers used in the last 30 days. Without
//! a cap nothing is evicted, swept or touched.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::{debug, warn};

use crate::config::ServerAddress;
use crate::ids::BlobHash;
use crate::redact::Len;
use crate::stats::StatsAtomics;

/// Jobs the store's queue holds.
const QUEUE_CAPACITY: usize = 64;

/// Files larger than this are not read: no server message is larger than the frame limit.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Age after which a temporary file of a write is taken to be left over by a crash.
const STALE_TEMP_AGE: Duration = Duration::from_hours(1);

/// The name of the marker file that dates the last use of a server directory.
const MARKER: &str = ".last-used";

/// How often a running store refreshes its marker, at most.
const MARKER_REFRESH: Duration = Duration::from_hours(1);

/// Age after which the directory of a server that no store has used is removed.
const SWEEP_AGE: Duration = Duration::from_hours(30 * 24);

/// Eviction stops when the blob files take at most this percent of the cap.
const EVICT_TO_PERCENT: u64 = 90;

/// Distinguishes the temporary files of one process.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The result of a read, sent to the channel the request carried.
///
/// `Debug` prints the length of the content, never the content.
pub(crate) struct BlobRead {
    /// The id the requester gave.
    pub(crate) id: u64,
    /// The content, `None` for a miss.
    pub(crate) content: Option<Arc<[u8]>>,
}

impl std::fmt::Debug for BlobRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlobRead")
            .field("id", &self.id)
            .field("content", &self.content.as_ref().map(|content| Len(content.len())))
            .finish()
    }
}

enum Job {
    Read {
        id: u64,
        hash: BlobHash,
        reply: mpsc::Sender<BlobRead>,
    },
    Write {
        hash: BlobHash,
        content: Arc<[u8]>,
    },
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { id, hash, .. } => f.debug_struct("Read").field("id", id).field("hash", hash).finish(),
            Self::Write { hash, content } => f
                .debug_struct("Write")
                .field("hash", hash)
                .field("content", &Len(content.len()))
                .finish(),
        }
    }
}

/// The handle of a bot's blob store task; the task ends once every handle is gone and the queue is worked off.
#[derive(Debug, Clone)]
pub(crate) struct BlobStore {
    jobs: mpsc::Sender<Job>,
    stats: Arc<StatsAtomics>,
}

impl BlobStore {
    /// Starts the task for the blobs of `server` below `dir`, keeping the server's directory under `disk_bytes` when
    /// that is `Some` (see the module documentation). Needs a tokio runtime.
    pub(crate) fn spawn(dir: &Path, server: &ServerAddress, stats: Arc<StatsAtomics>, disk_bytes: Option<u64>) -> Self {
        Self::spawn_with_capacity(dir, server, stats, disk_bytes, QUEUE_CAPACITY)
    }

    fn spawn_with_capacity(
        dir: &Path,
        server: &ServerAddress,
        stats: Arc<StatsAtomics>,
        disk_bytes: Option<u64>,
        capacity: usize,
    ) -> Self {
        let (jobs, queue) = mpsc::channel(capacity);
        tokio::spawn(run(dir.join(server_dir_name(server)), queue, disk_bytes));
        Self { jobs, stats }
    }

    /// Queues a read of `hash`; `id` comes back with the result on `reply`. `false` when the queue is full or the
    /// task is gone: the caller treats it as a miss.
    pub(crate) fn try_read(&self, id: u64, hash: BlobHash, reply: mpsc::Sender<BlobRead>) -> bool {
        self.jobs.try_send(Job::Read { id, hash, reply }).is_ok()
    }

    /// Queues a write of `content` under `hash`; a write that does not fit is dropped and counted.
    pub(crate) fn write(&self, hash: BlobHash, content: Arc<[u8]>) {
        if self.jobs.try_send(Job::Write { hash, content }).is_err() {
            self.stats.add_blob_write_dropped();
        }
    }
}

/// The name of the directory of `server`: its `host_port`, lower-cased, with every character outside
/// `[a-z0-9._-]` replaced by `_`.
pub(crate) fn server_dir_name(server: &ServerAddress) -> String {
    format!("{}_{}", server.host, server.port)
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `<root>/<hh>/<hash-hex>`; `None` for a hash too short to have two hex digits.
fn blob_path(root: &Path, hash: &BlobHash) -> Option<PathBuf> {
    let hex = hash.to_hex();
    let prefix = hex.get(..2)?;
    Some(root.join(prefix).join(&hex))
}

/// A blob file of a server directory.
struct BlobFile {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
}

/// Lists the blob files below `root` (`<hh>/<hash-hex>`), without the temporary files, and removes the temporary
/// files last modified more than `stale_after` ago, which a crash left behind. Best effort: anything that cannot be
/// listed or removed is left alone.
async fn walk(root: &Path, stale_after: Option<Duration>) -> Vec<BlobFile> {
    let mut found = Vec::new();
    let Ok(mut prefixes) = tokio::fs::read_dir(root).await else {
        return found;
    };
    let now = SystemTime::now();
    while let Ok(Some(prefix)) = prefixes.next_entry().await {
        // The marker and any other plain file of the directory is not a shard.
        let Ok(mut files) = tokio::fs::read_dir(prefix.path()).await else {
            continue;
        };
        while let Ok(Some(file)) = files.next_entry().await {
            let Ok(meta) = file.metadata().await else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(now);
            if file.file_name().to_string_lossy().contains(".tmp-") {
                let age = now.duration_since(modified).ok();
                if let Some(max_age) = stale_after
                    && age.is_some_and(|age| age > max_age)
                {
                    match tokio::fs::remove_file(file.path()).await {
                        Ok(()) => debug!("a stale temporary blob file was removed"),
                        Err(error) => debug!(%error, "a stale temporary blob file could not be removed"),
                    }
                }
                continue;
            }
            found.push(BlobFile {
                path: file.path(),
                len: meta.len(),
                modified,
            });
        }
    }
    found
}

/// The disk bound of a store: the cap and what the store knows of the size of its directory.
struct Disk {
    cap: u64,
    /// The sum of the blob file sizes as of the last scan plus the writes since.
    size: u64,
    /// When the marker was last touched.
    marked: Instant,
}

impl Disk {
    /// Removes the oldest files until what is left is at most [`EVICT_TO_PERCENT`] percent of the cap, when the
    /// recorded size passes the cap. Rescans the directory, so the size is the real one afterwards.
    async fn evict_if_over(&mut self, root: &Path) {
        if self.size <= self.cap {
            return;
        }
        let mut files = walk(root, None).await;
        let mut total: u64 = files.iter().map(|file| file.len).sum();
        let target = self.cap / 100 * EVICT_TO_PERCENT;
        files.sort_by_key(|file| file.modified);
        for file in files {
            if total <= target {
                break;
            }
            match tokio::fs::remove_file(&file.path).await {
                Ok(()) => total = total.saturating_sub(file.len),
                // Another bot of the server removed it first, or it cannot be removed: either way it is not ours.
                Err(error) => debug!(%error, "a blob file could not be evicted"),
            }
        }
        self.size = total;
    }

    /// Dates the use of the server directory now, at most once per [`MARKER_REFRESH`] unless `force`.
    async fn touch_marker(&mut self, root: &Path, force: bool) {
        if !force && self.marked.elapsed() < MARKER_REFRESH {
            return;
        }
        self.marked = Instant::now();
        let marked = async {
            tokio::fs::create_dir_all(root).await?;
            let file = tokio::fs::File::create(root.join(MARKER)).await?;
            let file = file.into_std().await;
            tokio::task::spawn_blocking(move || file.set_modified(SystemTime::now()))
                .await
                .map_err(std::io::Error::other)?
        }
        .await;
        if let Err(error) = marked {
            debug!(%error, "the server directory marker could not be touched");
        }
    }
}

/// Whether `name` has the form of [`server_dir_name`]: lower-case letters, digits, `.`, `_` and `-`, ending in `_` and
/// a port number.
fn is_server_dir_name(name: &str) -> bool {
    let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-');
    name.chars().all(valid)
        && name
            .rsplit_once('_')
            .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok())
}

/// Removes the directories next to `own` (the server directories of the blob directory) that no store has used for
/// [`SWEEP_AGE`]: their marker is older. Best effort, and never `own`.
///
/// Only a directory that has a marker **and** a name of the form of [`server_dir_name`] is removed: the blob directory
/// may hold other things (a consumer that points it at a shared directory), and a directory's own modification time
/// says nothing about when its files were used. A server directory made before the marker existed is kept.
async fn sweep_unused_directories(own: &Path) {
    let (Some(parent), Some(own_name)) = (own.parent(), own.file_name()) else {
        return;
    };
    let Ok(mut siblings) = tokio::fs::read_dir(parent).await else {
        return;
    };
    let now = SystemTime::now();
    while let Ok(Some(entry)) = siblings.next_entry().await {
        if entry.file_name() == own_name {
            continue;
        }
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        if !entry.file_name().to_str().is_some_and(is_server_dir_name) {
            continue;
        }
        let Ok(marker) = tokio::fs::metadata(entry.path().join(MARKER)).await else {
            continue;
        };
        if marker
            .modified()
            .ok()
            .and_then(|used| now.duration_since(used).ok())
            .is_some_and(|age| age > SWEEP_AGE)
        {
            match tokio::fs::remove_dir_all(entry.path()).await {
                Ok(()) => debug!("the blob directory of a server nobody uses was removed"),
                Err(error) => debug!(%error, "the blob directory of an unused server could not be removed"),
            }
        }
    }
}

async fn run(root: PathBuf, mut queue: mpsc::Receiver<Job>, disk_bytes: Option<u64>) {
    let found = walk(&root, Some(STALE_TEMP_AGE)).await;
    let mut disk = match disk_bytes {
        Some(cap) => {
            let mut disk = Disk {
                cap,
                size: found.iter().map(|file| file.len).sum(),
                marked: Instant::now(),
            };
            drop(found);
            disk.touch_marker(&root, true).await;
            sweep_unused_directories(&root).await;
            disk.evict_if_over(&root).await;
            Some(disk)
        }
        None => None,
    };
    while let Some(job) = queue.recv().await {
        if let Some(disk) = &mut disk {
            disk.touch_marker(&root, false).await;
        }
        match job {
            Job::Read { id, hash, reply } => {
                let content = read(&root, &hash).await;
                if content.is_some() && disk.is_some() {
                    refresh_modified(&root, &hash).await;
                }
                // The connection that asked may be gone.
                let _ = reply.send(BlobRead { id, content }).await;
            }
            Job::Write { hash, content } => {
                let stored = write(&root, &hash, &content).await;
                if let (Some(disk), Some(stored)) = (&mut disk, stored) {
                    disk.size = disk.size.saturating_sub(stored.replaced).saturating_add(stored.len);
                    disk.evict_if_over(&root).await;
                }
            }
        }
    }
}

/// Sets the modification time of the file of `hash` to now, so that eviction takes the blobs not in use first. A
/// failure is ignored: the blob may then be evicted earlier and is fetched again if needed.
async fn refresh_modified(root: &Path, hash: &BlobHash) {
    let Some(path) = blob_path(root, hash) else {
        return;
    };
    let touched = async {
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .await?
            .into_std()
            .await;
        tokio::task::spawn_blocking(move || file.set_modified(SystemTime::now()))
            .await
            .map_err(std::io::Error::other)?
    }
    .await;
    if let Err(error) = touched {
        debug!(%error, "the modification time of a cached blob could not be set");
    }
}

async fn read(root: &Path, hash: &BlobHash) -> Option<Arc<[u8]>> {
    let path = blob_path(root, hash)?;
    let found = async {
        let meta = tokio::fs::metadata(&path).await?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return Err(std::io::Error::other("not a regular file of acceptable size"));
        }
        tokio::fs::read(&path).await
    }
    .await;
    match found {
        // No blob is empty (an empty field is announced as such), so an empty file is what a crash left behind.
        Ok(bytes) if bytes.is_empty() => {
            warn!(?hash, "a cached blob is empty, fetching it again");
            None
        }
        Ok(bytes) => Some(Arc::from(bytes)),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                warn!(?hash, %error, "a cached blob could not be read, fetching it again");
            }
            None
        }
    }
}

/// A blob file that a write put in place.
struct Stored {
    /// Its size.
    len: u64,
    /// The size of the file it replaced, 0 when there was none.
    replaced: u64,
}

async fn write(root: &Path, hash: &BlobHash, content: &[u8]) -> Option<Stored> {
    let path = blob_path(root, hash)?;
    let dir = path.parent()?;
    let temp = dir.join(format!(
        "{}.tmp-{}-{}",
        hash.to_hex(),
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let stored = async {
        tokio::fs::create_dir_all(dir).await?;
        // The size of the file the rename replaces (the same blob written by another bot, or an unreadable file).
        let replaced = match tokio::fs::metadata(&path).await {
            Ok(meta) if meta.is_file() => meta.len(),
            _ => 0,
        };
        let mut file = tokio::fs::File::create(&temp).await?;
        file.write_all(content).await?;
        // The data reaches the disk before the name does, so that a crash cannot leave a renamed empty file.
        file.sync_all().await?;
        drop(file);
        tokio::fs::rename(&temp, &path).await?;
        // Makes the rename durable; the content is already safe, so a failure here is not an error.
        if let Ok(directory) = tokio::fs::File::open(dir).await {
            let _ = directory.sync_all().await;
        }
        Ok::<u64, std::io::Error>(replaced)
    }
    .await;
    match stored {
        Ok(replaced) => {
            debug!(?hash, bytes = content.len(), "blob stored");
            Some(Stored {
                len: content.len() as u64,
                replaced,
            })
        }
        Err(error) => {
            warn!(?hash, %error, "a blob could not be stored");
            // The temporary file may not exist; nothing else to do about it.
            let _ = tokio::fs::remove_file(&temp).await;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;
    use crate::test_dir::TestDir;

    fn temp_dir(name: &str) -> TestDir {
        let dir = TestDir::new(&format!("blob-{name}"));
        std::fs::create_dir_all(&*dir).unwrap();
        dir
    }

    fn server(host: &str, port: u16) -> ServerAddress {
        ServerAddress {
            host: host.to_owned(),
            port,
        }
    }

    fn hash(bytes: &[u8]) -> BlobHash {
        BlobHash::new(bytes)
    }

    async fn read_back(store: &BlobStore, hash: BlobHash) -> Option<Arc<[u8]>> {
        let (reply, mut results) = mpsc::channel(1);
        // A queue that is still full takes the read once the task has worked something off.
        for _ in 0..1000 {
            if store.try_read(7, hash.clone(), reply.clone()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let result = timeout(Duration::from_secs(10), results.recv()).await.unwrap().unwrap();
        assert_eq!(result.id, 7);
        result.content
    }

    /// Waits until the store has worked off everything queued before this call.
    async fn drained(store: &BlobStore) {
        read_back(store, hash(&[0xee, 0xee])).await;
    }

    #[tokio::test]
    async fn stale_temporary_files_are_removed_when_the_store_starts() {
        let dir = temp_dir("stale-temp");
        let server = server("example.org", 64738);
        let prefix = dir.join(server_dir_name(&server)).join("ab");
        std::fs::create_dir_all(&prefix).unwrap();
        let aged = |name: &str, age: Duration| {
            let path = prefix.join(name);
            let file = std::fs::File::create(&path).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
            path
        };
        let old_temp = aged("ab12.tmp-4242-0", Duration::from_hours(2));
        let fresh_temp = aged("ab34.tmp-4242-1", Duration::from_mins(1));
        let old_blob = aged("ab56", Duration::from_hours(48));
        let store = BlobStore::spawn(&dir, &server, Arc::default(), None);
        drained(&store).await;
        assert!(!old_temp.exists(), "a temporary file of a crashed write is removed");
        assert!(
            fresh_temp.exists(),
            "a recent one may belong to a bot that is writing it"
        );
        assert!(old_blob.exists(), "a stored blob is never removed, however old");
    }

    #[tokio::test]
    async fn a_store_whose_directory_does_not_exist_starts_without_complaint() {
        let dir = temp_dir("no-server-dir");
        let store = BlobStore::spawn(&dir, &server("example.org", 64738), Arc::default(), None);
        assert!(read_back(&store, hash(b"x")).await.is_none());
    }

    #[test]
    fn server_directory_names_are_sanitised() {
        assert_eq!(
            server_dir_name(&server("Mumble.Example.ORG", 64738)),
            "mumble.example.org_64738"
        );
        assert_eq!(server_dir_name(&server("::1", 1)), "__1_1");
        assert_eq!(server_dir_name(&server("../a/b", 1)), ".._a_b_1");
        assert_eq!(server_dir_name(&server("h\u{e9}", 2)), "h__2");
    }

    #[test]
    fn blob_paths_use_the_first_two_hex_digits() {
        let path = blob_path(Path::new("/path/to/blobs"), &hash(&[0xab, 0xcd, 0x01])).unwrap();
        assert_eq!(path, Path::new("/path/to/blobs/ab/abcd01"));
        assert_eq!(blob_path(Path::new("/x"), &hash(&[])), None);
        assert!(blob_path(Path::new("/x"), &hash(&[1])).is_some());
    }

    #[tokio::test]
    async fn a_written_blob_is_read_back_and_survives_a_new_store() {
        let dir = temp_dir("roundtrip");
        let stats = Arc::new(StatsAtomics::default());
        let store = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), Arc::clone(&stats), None);
        let content: Arc<[u8]> = Arc::from(vec![1_u8, 2, 3]);
        assert!(read_back(&store, hash(&[0x12, 0x34])).await.is_none(), "nothing yet");
        store.write(hash(&[0x12, 0x34]), Arc::clone(&content));
        assert_eq!(read_back(&store, hash(&[0x12, 0x34])).await.as_deref(), Some(&*content));
        drop(store);
        let restarted = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), stats, None);
        assert_eq!(
            read_back(&restarted, hash(&[0x12, 0x34])).await.as_deref(),
            Some(&*content)
        );
    }

    #[tokio::test]
    async fn blob_reply_is_written_atomically() {
        let dir = temp_dir("atomic");
        let server_a = server("mumble.example.org", 64738);
        let first = BlobStore::spawn(&dir, &server_a, Arc::default(), None);
        let second = BlobStore::spawn(&dir, &server_a, Arc::default(), None);
        let content: Arc<[u8]> = Arc::from(vec![9_u8; 100_000]);
        // Two bots of one server write the same blob at the same time.
        for _ in 0..8 {
            first.write(hash(&[0xaa, 0xbb]), Arc::clone(&content));
            second.write(hash(&[0xaa, 0xbb]), Arc::clone(&content));
        }
        drained(&first).await;
        drained(&second).await;
        assert_eq!(read_back(&first, hash(&[0xaa, 0xbb])).await.as_deref(), Some(&*content));
        let shard = dir.join("mumble.example.org_64738").join("aa");
        let names: Vec<String> = std::fs::read_dir(&shard)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["aabb"], "no temporary file is left behind");
    }

    #[tokio::test]
    async fn an_empty_blob_file_is_a_miss_and_is_replaced_by_a_write() {
        let dir = temp_dir("empty");
        let store = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), Arc::default(), None);
        let shard = dir.join("mumble.example.org_64738").join("ab");
        std::fs::create_dir_all(&shard).unwrap();
        std::fs::write(shard.join("abcd"), b"").unwrap();
        assert!(read_back(&store, hash(&[0xab, 0xcd])).await.is_none());
        store.write(hash(&[0xab, 0xcd]), Arc::from(vec![4_u8, 2]));
        assert_eq!(
            read_back(&store, hash(&[0xab, 0xcd])).await.as_deref(),
            Some(&[4_u8, 2][..])
        );
    }

    #[tokio::test]
    async fn unreadable_blob_file_is_a_miss() {
        let dir = temp_dir("unreadable");
        let store = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), Arc::default(), None);
        // A directory where the file belongs cannot be read as one.
        std::fs::create_dir_all(dir.join("mumble.example.org_64738").join("cd").join("cdef")).unwrap();
        assert!(read_back(&store, hash(&[0xcd, 0xef])).await.is_none());
    }

    #[tokio::test]
    async fn a_failed_write_leaves_no_temporary_file() {
        let dir = temp_dir("failed");
        let store = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), Arc::default(), None);
        let shard = dir.join("mumble.example.org_64738").join("de");
        // The target is a non-empty directory, so the rename fails.
        std::fs::create_dir_all(shard.join("def0").join("inner")).unwrap();
        store.write(hash(&[0xde, 0xf0]), Arc::from(vec![1_u8]));
        drained(&store).await;
        let names: Vec<String> = std::fs::read_dir(&shard)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["def0"]);
    }

    #[tokio::test]
    async fn blob_dir_is_per_server() {
        let dir = temp_dir("servers");
        let stats = Arc::new(StatsAtomics::default());
        let a = BlobStore::spawn(&dir, &server("a.example.org", 64738), Arc::clone(&stats), None);
        let b = BlobStore::spawn(&dir, &server("b.example.org", 64738), Arc::clone(&stats), None);
        let other_port = BlobStore::spawn(&dir, &server("a.example.org", 64739), stats, None);
        a.write(hash(&[0x55, 0x66]), Arc::from(vec![5_u8]));
        assert!(read_back(&a, hash(&[0x55, 0x66])).await.is_some());
        assert!(read_back(&b, hash(&[0x55, 0x66])).await.is_none());
        assert!(read_back(&other_port, hash(&[0x55, 0x66])).await.is_none());
        assert!(dir.join("a.example.org_64738").join("55").join("5566").is_file());
    }

    #[tokio::test]
    async fn blob_store_full_drops_write_and_counts() {
        let dir = temp_dir("full");
        let stats = Arc::new(StatsAtomics::default());
        // The task cannot run before this test awaits (current-thread runtime), so the queue fills up.
        let store =
            BlobStore::spawn_with_capacity(&dir, &server("mumble.example.org", 64738), Arc::clone(&stats), None, 4);
        for byte in 0..6_u8 {
            store.write(hash(&[0x77, byte]), Arc::from(vec![byte]));
        }
        assert_eq!(stats.snapshot().blob_writes_dropped, 2);
        let (reply, _results) = mpsc::channel(1);
        assert!(
            !store.try_read(1, hash(&[0x77, 0]), reply),
            "a full queue refuses a read too"
        );
        drained(&store).await;
        assert!(read_back(&store, hash(&[0x77, 0])).await.is_some());
        assert!(
            read_back(&store, hash(&[0x77, 5])).await.is_none(),
            "the dropped writes never happened"
        );
    }

    // ---- the disk bound -------------------------------------------------------------------------------------

    const SERVER_DIR: &str = "mumble.example.org_64738";

    /// Creates the blob file of the hash `[0xa0 + n, 0x00]` of `len` bytes, last modified `minutes_ago` minutes ago.
    fn blob_file(dir: &Path, n: u8, len: usize, minutes_ago: u64) -> PathBuf {
        let prefix = dir.join(SERVER_DIR).join(format!("{:02x}", 0xa0 + n));
        std::fs::create_dir_all(&prefix).unwrap();
        let path = prefix.join(format!("{:02x}00", 0xa0 + n));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(len as u64).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_mins(minutes_ago))
            .unwrap();
        path
    }

    fn hash_of(n: u8) -> BlobHash {
        hash(&[0xa0 + n, 0x00])
    }

    fn bounded(dir: &Path, cap: u64) -> BlobStore {
        BlobStore::spawn(dir, &server("mumble.example.org", 64738), Arc::default(), Some(cap))
    }

    fn age_marker(dir: &Path, name: &str, age: Duration) {
        let marker = dir.join(name).join(MARKER);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        let file = std::fs::File::create(&marker).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    }

    /// Nine files of 100 bytes, `n` modified `100 - n` minutes ago: file 0 is the oldest.
    fn nine_files(dir: &Path) -> Vec<PathBuf> {
        (0..9).map(|n| blob_file(dir, n, 100, 100 - u64::from(n))).collect()
    }

    #[tokio::test]
    async fn the_store_evicts_the_oldest_files_over_the_cap() {
        let dir = temp_dir("evict");
        let files = nine_files(&dir);
        let store = bounded(&dir, 1000);
        drained(&store).await;
        assert!(
            files.iter().all(|file| file.exists()),
            "900 bytes are under the cap of 1000"
        );
        // 900 + 150 passes the cap: the oldest go until at most 90 % of it (900) is left.
        store.write(hash_of(9), Arc::from(vec![7_u8; 150]));
        drained(&store).await;
        assert!(!files[0].exists() && !files[1].exists(), "the two oldest are evicted");
        assert!(files[2..].iter().all(|file| file.exists()), "the others stay");
        assert!(read_back(&store, hash_of(9)).await.is_some(), "the new blob stays");
    }

    #[tokio::test]
    async fn eviction_leaves_room_below_the_cap() {
        let dir = temp_dir("hysteresis");
        let files = nine_files(&dir);
        let store = bounded(&dir, 1000);
        store.write(hash_of(9), Arc::from(vec![7_u8; 150]));
        drained(&store).await;
        // 1050 -> 850 is under 900; stopping just under the cap (1000) would have removed one file only.
        let left: u64 = files.iter().filter(|file| file.exists()).count() as u64 * 100 + 150;
        assert!(left <= 900, "{left}");
    }

    #[tokio::test]
    async fn the_cap_is_checked_at_start() {
        let dir = temp_dir("start");
        let files = nine_files(&dir);
        let store = bounded(&dir, 850);
        drained(&store).await;
        // 900 > 850: down to at most 765, which takes two files.
        assert!(!files[0].exists() && !files[1].exists() && files[2].exists());
    }

    #[tokio::test]
    async fn a_read_hit_keeps_a_blob() {
        let dir = temp_dir("hit");
        let files = nine_files(&dir);
        let store = bounded(&dir, 1000);
        assert!(read_back(&store, hash_of(0)).await.is_some(), "the oldest file is read");
        store.write(hash_of(9), Arc::from(vec![7_u8; 150]));
        drained(&store).await;
        assert!(files[0].exists(), "a blob that was just read is the newest");
        assert!(!files[1].exists() && !files[2].exists(), "the next oldest go instead");
    }

    #[tokio::test]
    async fn temporary_files_are_neither_counted_nor_evicted() {
        let dir = temp_dir("tmp-files");
        let files = nine_files(&dir);
        let temp = dir.join(SERVER_DIR).join("a0").join("a000.tmp-4242-0");
        std::fs::write(&temp, vec![0_u8; 5000]).unwrap();
        let store = bounded(&dir, 1000);
        drained(&store).await;
        assert!(temp.exists(), "a write in progress is not evicted");
        assert!(files.iter().all(|file| file.exists()), "its size is not counted");
    }

    #[tokio::test]
    async fn a_rewrite_of_the_same_hash_is_counted_once() {
        let dir = temp_dir("rewrite");
        let store = bounded(&dir, 1000);
        for _ in 0..20 {
            store.write(hash_of(0), Arc::from(vec![1_u8; 100]));
        }
        drained(&store).await;
        // Counted twenty times, the blob would pass the cap of 1000 and be evicted.
        assert!(read_back(&store, hash_of(0)).await.is_some());
    }

    #[tokio::test]
    async fn only_a_marked_server_directory_unused_for_30_days_is_swept() {
        let dir = temp_dir("sweep");
        age_marker(&dir, "old.example.org_64738", Duration::from_hours(31 * 24));
        age_marker(&dir, "recent.example.org_64738", Duration::from_hours(24));
        // Not the sweep's to remove: a directory without a marker, whatever its name and age (the blob directory may
        // hold other things), and a marked directory whose name is not a server directory's.
        let old = SystemTime::now() - Duration::from_hours(40 * 24);
        let mut kept = Vec::new();
        for name in ["backups", "unmarked.example.org_64738", "Foreign_Dir_1"] {
            let path = dir.join(name);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("data"), b"x").unwrap();
            std::fs::File::open(&path).unwrap().set_modified(old).unwrap();
            kept.push(path);
        }
        age_marker(&dir, "Marked_Foreign", Duration::from_hours(40 * 24));
        kept.push(dir.join("Marked_Foreign"));
        // The marker, not the directory, says when it was used.
        age_marker(&dir, "used.example.org_64738", Duration::from_hours(24));
        std::fs::File::open(dir.join("used.example.org_64738"))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_hours(40 * 24))
            .unwrap();
        let store = bounded(&dir, 1000);
        drained(&store).await;
        assert!(!dir.join("old.example.org_64738").exists());
        for path in &kept {
            assert!(path.exists(), "{} is not a marked server directory", path.display());
        }
        assert!(dir.join("recent.example.org_64738").exists());
        assert!(
            dir.join("used.example.org_64738").exists(),
            "a fresh marker keeps the directory"
        );
    }

    #[tokio::test]
    async fn the_own_directory_is_never_swept_and_its_marker_is_refreshed() {
        let dir = temp_dir("own");
        age_marker(&dir, SERVER_DIR, Duration::from_hours(40 * 24));
        let file = blob_file(&dir, 0, 10, 10);
        let store = bounded(&dir, 1000);
        drained(&store).await;
        assert!(file.exists());
        let age = std::fs::metadata(dir.join(SERVER_DIR).join(MARKER))
            .unwrap()
            .modified()
            .unwrap()
            .elapsed()
            .unwrap();
        assert!(age < Duration::from_mins(5), "{age:?}");
    }

    #[tokio::test]
    async fn the_marker_is_no_blob() {
        let dir = temp_dir("marker-size");
        let files = nine_files(&dir);
        age_marker(&dir, SERVER_DIR, Duration::from_mins(1));
        std::fs::write(dir.join(SERVER_DIR).join(MARKER), vec![0_u8; 5000]).unwrap();
        let store = bounded(&dir, 1000);
        drained(&store).await;
        assert!(files.iter().all(|file| file.exists()), "the marker is not counted");
        assert!(dir.join(SERVER_DIR).join(MARKER).exists(), "and not evicted");
    }

    #[tokio::test]
    async fn without_a_cap_every_file_stays_and_nothing_is_swept_or_marked() {
        let dir = temp_dir("unbounded");
        let files = nine_files(&dir);
        age_marker(&dir, "old.example.org_64738", Duration::from_hours(400 * 24));
        let store = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), Arc::default(), None);
        store.write(hash_of(9), Arc::from(vec![7_u8; 5000]));
        drained(&store).await;
        assert!(files.iter().all(|file| file.exists()));
        assert!(dir.join("old.example.org_64738").exists());
        assert!(!dir.join(SERVER_DIR).join(MARKER).exists());
    }
}
