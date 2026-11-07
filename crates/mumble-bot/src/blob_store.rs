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

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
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
    /// Starts the task for the blobs of `server` below `dir`. Needs a tokio runtime.
    pub(crate) fn spawn(dir: &Path, server: &ServerAddress, stats: Arc<StatsAtomics>) -> Self {
        Self::spawn_with_capacity(dir, server, stats, QUEUE_CAPACITY)
    }

    fn spawn_with_capacity(dir: &Path, server: &ServerAddress, stats: Arc<StatsAtomics>, capacity: usize) -> Self {
        let (jobs, queue) = mpsc::channel(capacity);
        tokio::spawn(run(dir.join(server_dir_name(server)), queue));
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

/// Removes the temporary files below `root` that a crash left behind: `*.tmp-*` files last modified more than
/// `max_age` ago. Best effort: anything that cannot be listed or removed is left alone.
async fn remove_stale_temp_files(root: &Path, max_age: Duration) {
    let Ok(mut prefixes) = tokio::fs::read_dir(root).await else {
        return;
    };
    let now = SystemTime::now();
    while let Ok(Some(prefix)) = prefixes.next_entry().await {
        let Ok(mut files) = tokio::fs::read_dir(prefix.path()).await else {
            continue;
        };
        while let Ok(Some(file)) = files.next_entry().await {
            if !file.file_name().to_string_lossy().contains(".tmp-") {
                continue;
            }
            let Ok(meta) = file.metadata().await else {
                continue;
            };
            let age = meta
                .modified()
                .ok()
                .and_then(|modified| now.duration_since(modified).ok());
            if meta.is_file() && age.is_some_and(|age| age > max_age) {
                match tokio::fs::remove_file(file.path()).await {
                    Ok(()) => debug!("a stale temporary blob file was removed"),
                    Err(error) => debug!(%error, "a stale temporary blob file could not be removed"),
                }
            }
        }
    }
}

async fn run(root: PathBuf, mut queue: mpsc::Receiver<Job>) {
    remove_stale_temp_files(&root, STALE_TEMP_AGE).await;
    while let Some(job) = queue.recv().await {
        match job {
            Job::Read { id, hash, reply } => {
                let content = read(&root, &hash).await;
                // The connection that asked may be gone.
                let _ = reply.send(BlobRead { id, content }).await;
            }
            Job::Write { hash, content } => write(&root, &hash, &content).await,
        }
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

async fn write(root: &Path, hash: &BlobHash, content: &[u8]) {
    let Some(path) = blob_path(root, hash) else {
        return;
    };
    let Some(dir) = path.parent() else {
        return;
    };
    let temp = dir.join(format!(
        "{}.tmp-{}-{}",
        hash.to_hex(),
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let stored = async {
        tokio::fs::create_dir_all(dir).await?;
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
        Ok::<(), std::io::Error>(())
    }
    .await;
    match stored {
        Ok(()) => debug!(?hash, bytes = content.len(), "blob stored"),
        Err(error) => {
            warn!(?hash, %error, "a blob could not be stored");
            // The temporary file may not exist; nothing else to do about it.
            let _ = tokio::fs::remove_file(&temp).await;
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
        let store = BlobStore::spawn(&dir, &server, Arc::default());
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
        let store = BlobStore::spawn(&dir, &server("example.org", 64738), Arc::default());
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
        let store = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), Arc::clone(&stats));
        let content: Arc<[u8]> = Arc::from(vec![1_u8, 2, 3]);
        assert!(read_back(&store, hash(&[0x12, 0x34])).await.is_none(), "nothing yet");
        store.write(hash(&[0x12, 0x34]), Arc::clone(&content));
        assert_eq!(read_back(&store, hash(&[0x12, 0x34])).await.as_deref(), Some(&*content));
        drop(store);
        let restarted = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), stats);
        assert_eq!(
            read_back(&restarted, hash(&[0x12, 0x34])).await.as_deref(),
            Some(&*content)
        );
    }

    #[tokio::test]
    async fn blob_reply_is_written_atomically() {
        let dir = temp_dir("atomic");
        let server_a = server("mumble.example.org", 64738);
        let first = BlobStore::spawn(&dir, &server_a, Arc::default());
        let second = BlobStore::spawn(&dir, &server_a, Arc::default());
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
        let store = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), Arc::default());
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
        let store = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), Arc::default());
        // A directory where the file belongs cannot be read as one.
        std::fs::create_dir_all(dir.join("mumble.example.org_64738").join("cd").join("cdef")).unwrap();
        assert!(read_back(&store, hash(&[0xcd, 0xef])).await.is_none());
    }

    #[tokio::test]
    async fn a_failed_write_leaves_no_temporary_file() {
        let dir = temp_dir("failed");
        let store = BlobStore::spawn(&dir, &server("mumble.example.org", 64738), Arc::default());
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
        let a = BlobStore::spawn(&dir, &server("a.example.org", 64738), Arc::clone(&stats));
        let b = BlobStore::spawn(&dir, &server("b.example.org", 64738), Arc::clone(&stats));
        let other_port = BlobStore::spawn(&dir, &server("a.example.org", 64739), stats);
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
        let store = BlobStore::spawn_with_capacity(&dir, &server("mumble.example.org", 64738), Arc::clone(&stats), 4);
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
}
