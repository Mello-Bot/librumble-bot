# Rust review: librumble-bot (`mumble-bot`, `mumble-bot-fake`), 2026-12-11

Revisione completa del workspace `librumble-bot` a `52a1616` (origin/main), con `mumble-client` di librumble fissato a
`ac75709`. Processo e formato: skill `beautiful-rust:rust-review`, con `rust-best-practices` come riferimento e le regole
di progetto (`CLAUDE.md` di questo repository e di near, `near/docs/process/LESSONS.md`, skill `near-rust-conventions`,
sezione code-style di `rumble/CLAUDE.md`). Revisione in sola lettura: nessun file di codice è stato modificato.

## Sintesi

`mumble-bot` è una **libreria** (consumatore: `near-mumble`) ed è giudicata con le regole di progettazione delle API
nella forma stretta. `mumble-bot-fake` è un'infrastruttura di test (`publish = false`) ed è giudicata con le regole di
semplicità. Edizione 2024, MSRV 1.97, toolchain locale 1.97.0.

Il codice è di qualità alta e coerente. L'attore unico per bot con un solo `select!`, la correlazione dei comandi con un
ping di barriera e il limitatore con prova di correttezza scritta nel modulo sono progettati con cura. I segreti e i
contenuti degli utenti non arrivano ai log. Nel codice di produzione non ci sono `unwrap`, `expect` o `panic` e non c'è
`unsafe`. I lint del workspace includono `pedantic` e passano con `-D warnings`. Non ho trovato problemi **critici** né
**alti**.

Il punto più importante da sistemare riguarda il confine tra i due repository: la rappresentazione dello stato (roster
di canali e utenti, blob) e parte della logica di connessione sono duplicate o reimplementate rispetto a librumble e
rumble, con differenze di comportamento. Il caso concreto più rilevante è `try_addresses`, che dopo un errore TLS prova
l'indirizzo successivo e consuma il budget anti-ban, al contrario della regola di librumble (finding M2). Tra i difetti
locali, quello che tocca near in modo visibile è l'id di canale pendente su `UserState` (m-5 di WP-B01, mai registrato
in `FOLLOW-UPS.md`, finding M1): near lo traduce in un utente che sparisce dalla lista dei canali.

## Esiti di fmt, clippy e test

Eseguiti con `CARGO_BUILD_JOBS=2`, uno alla volta, dalla radice del workspace.

| Comando | Esito |
| --- | --- |
| `cargo fmt --check` | exit 0, nessuna differenza |
| `cargo clippy -p mumble-bot --all-targets -- -D warnings` | exit 0, nessun avviso (il workspace ha `clippy::pedantic` a `warn`) |
| `cargo clippy -p mumble-bot-fake --all-targets -- -D warnings` | exit 0, nessun avviso |
| `cargo test -p mumble-bot` | exit 0: 427 test unitari; integrazione 18 + 4 + 2 + 60 + 27 + 31 + 32 + 17 + 5 (`channel_commands`, `connect_loopback`, `identity_tls`, `lifecycle`, `text_and_blobs`, `transcripts`, `user_commands`, `voice`, `voice_udp`); 4 doc test del README; `conformance` 0 eseguiti e 39 ignorati. In totale 627 passati, 0 falliti |
| `cargo test -p mumble-bot-fake` | exit 0: 186 passati, 0 falliti, 0 doc test |

Non eseguiti, come richiesto: i test di conformità contro Murmur (`--ignored`) e l'esempio `live_check`. Nessun comando ha
contattato server reali.

---

## Finding per priorità

Severità: **critico** (difetto di correttezza o sicurezza raggiungibile), **alto** (bug probabile o errore di API che
diventa rottura una volta pubblicato), **medio** (funziona ma viola una regola con un costo reale), **basso** (stile,
rifinitura, rischio teorico).

### Critico

Nessuno.

### Alto

Nessuno.

### Medio

#### M1. Id di canale pendente su `UserState` e su `links_add` (`crates/mumble-bot/src/state/apply.rs:595-597`, `:690`)

**Regola:** "Removing an entity from a map that other entities reference by id … never leave a dangling id" (rumble
`CLAUDE.md`, code-style; ripresa nelle regole di `librumble-bot/CLAUDE.md`). Il doc del modulo (`apply.rs:4-6`)
promette che nessun id punta a un'entità assente.

**Problema:** `merge_user` copia `channel_id` del server in `User::channel` senza controllare che il canale esista.
`merge_channel` aggiunge a `links` gli id di `links_add` senza controllo. La rimozione di un canale ricollega figli e
utenti (`apply.rs:401-470`), ma un `UserState` successivo può reintrodurre l'id pendente. Conseguenze:
`Requested::TextToCurrentChannel` si risolve verso un canale assente e risponde `ChannelNotPresent`; in near,
`channels_info` (`near-mumble/src/convert.rs:125-132`) raggruppa gli utenti per canale e scarta il gruppo che non trova
un canale, quindi l'utente scompare dalla lista dei canali pur restando tra le sessioni. Murmur conforme non lo invia
(final review di WP-B01, m-5), ma il server è dichiarato non fidato.

**Fix:** applicare a utenti e link la regola già usata per i canali nuovi (`parent_of_new_channel`).

```rust
if let Some(channel) = message.channel_id.map(ChannelId) {
    // `channels` passato a merge_user, o controllo in apply_user_state
    let channel = if channels.contains_key(&channel) { channel } else {
        warn!(session = user.session.0, channel = channel.0, "user placed in an unknown channel; root used");
        ROOT
    };
    changes.insert_if(set(&mut user.channel, channel), UserField::Channel);
}
// links: links.extend(message.links_add.iter().copied().map(ChannelId).filter(|id| channels.contains_key(id)));
```

La decisione "radice o scarto" spetta al proprietario (WP-B01 la rinviava per questo). L'elemento va comunque registrato
in `FOLLOW-UPS.md` (vedi l'incrocio).

#### M2. `try_addresses` duplica la regola di librumble e prova l'indirizzo successivo anche dopo un errore TLS (`crates/mumble-bot/src/connect.rs:303-332`)

**Regola:** responsabilità al livello più basso comune (`librumble/CLAUDE.md`); LESSONS L19 ("cerca lo standard prima di
progettare un meccanismo"). Vincolo anti-ban: Murmur banna dopo più di 10 connessioni in 120 s.

**Problema:** il connettore reimplementa risoluzione e ciclo sugli indirizzi di `mumble_client::connect::connect_host`
(`librumble/crates/mumble-client/src/connect/dial.rs:78-90`) per poter prenotare uno slot del budget per indirizzo. La
copia diverge nel comportamento: librumble si ferma dopo un errore TLS ("another address of the same host will not fix
it"), il bot passa all'indirizzo successivo per qualunque errore (`connect.rs:321-324`). Con un host dual-stack e un
certificato o una configurazione TLS rifiutati, ogni tentativo consuma due slot del budget e apre due connessioni che
Murmur conta per il ban. Con molti bot sullo stesso server il budget si esaurisce il doppio più in fretta.

**Fix immediato nel bot:**

```rust
Ok(Err(error @ ConnectError::Tls(_))) => return Err(error), // TLS: un altro indirizzo non cambia l'esito
Ok(Err(error)) => { debug!(%address, %error, "connection attempt failed"); last = error; }
```

**Fix strutturale (librumble):** una variante di `connect_host` con un hook per indirizzo (prenotazione prima del dial,
`on_tcp_connected` già esistente), così il bot usa la regola della libreria invece di copiarla. Vedi la sezione
"Divisione delle responsabilità".

#### M3. `Display` di `Denial` costruito sul `Debug` di `DenialKind` (`crates/mumble-bot/src/command.rs:203-211`)

**Regola:** gli errori e i tipi mostrati implementano un `Display` pensato per le persone (C-GOOD-ERR, Rust API
Guidelines); il formato `Debug` non è stabile.

**Problema:** `write!(f, "{:?}", self.kind)` produce testi come
`Permission { permission: Permissions(..), channel: ChannelId(3), subject: Some(SessionId(2)) } (reason)`. near lo usa
come testo destinato fuori dal processo: `near-mumble/src/convert.rs:295` (`Delivery::Denied(denial.to_string())`),
`session.rs:120`, e `near-mps/src/server/lookup.rs:174` lo inserisce nello stato gRPC restituito ai plugin. Un rename
interno o un cambio di `derive(Debug)` cambia quindi un testo del protocollo MPS. Lo stesso schema è in
`NotApplied::NoEffect` (`command.rs:61`, `{0:?}`) e in `ConnectError::Rejected` (`connect.rs:146`, `{kind:?}`).

**Fix:** un `Display` esplicito per `DenialKind`, `NoEffectReason` e `RejectKind`.

```rust
impl fmt::Display for DenialKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Permission { channel, .. } => write!(f, "missing permission in channel {}", channel.0),
            Self::ChannelName { .. } => f.write_str("invalid or taken channel name"),
            Self::TextTooLong => f.write_str("text too long"),
            // ...
            Self::Unknown(raw) => write!(f, "denial of unknown type {raw}"),
        }
    }
}
// impl Display for Denial: write!(f, "{}", self.kind)?, poi la reason.
```

#### M4. Tipi di `mumble-client` nell'API pubblica (`command.rs:274`, `state/mod.rs:9`, `state/mod.rs:220`, `config.rs:15`)

**Regola:** "third-party types leaking into the API" (C-STABLE, Rust API Guidelines; skill `rust-review`, API design);
"Convert an external crate's types to this crate's own domain types at the module boundary" (rumble `CLAUDE.md`).

**Problema:** `CommandError::Rejected(LimitExceeded)`, `ConnectionInfo::text_limits: ServerTextLimits` e le
riesportazioni `pub use mumble_client::limits::{LimitExceeded, ServerTextLimits}` e `pub use
mumble_client::tcp::FrameLimit` rendono la semver di `mumble-client` parte di quella di `mumble-bot`. near ne dipende
direttamente: `convert.rs:154-160` chiama `allow_html()`, `message_length()` e `image_message_length()` di
`ServerTextLimits`, e `convert.rs:306` usa il `Display` di `LimitExceeded`. Ogni cambio di questi tipi in librumble
attraversa il bot e arriva a near. In più `ServerTextLimits` espone l'internale `apply_server_config`, che la cache usa
come logica di dominio.

**Fix:** tipi propri al confine (`TextLimits { allow_html, message_length, image_message_length }` e un
`LimitRejection` con le stesse varianti), convertiti in `state/apply.rs` e `correlate.rs`; `FrameLimit` può restare,
ma va dichiarato come parte voluta dell'API. È una rottura dell'API pubblica: è un `feat!` e near va allineato.

#### M5. Snapshot completo a ogni batch (`crates/mumble-bot/src/state/apply.rs:276-279`, `actor/mod.rs:225`)

**Regola:** "reuse … in a real-time hot path" (rumble `CLAUDE.md`); il costo deve restare proporzionale alla modifica.

**Problema:** `StateMut::snapshot` clona la `HashMap` degli utenti e la `BTreeMap` dei canali, cioè O(utenti + canali)
allocazioni per ogni batch che produce eventi. Ogni pong di un comando chiude un batch, e i default ammettono 65 536
utenti e 65 536 canali. Con molti bot sullo stesso server affollato, ogni movimento di un utente costa una copia
integrale per bot. Il doc lo dichiara ("Copies two maps of `Arc`s, not the entries"), quindi è una scelta, ma il costo
non è limitato dalla configurazione.

**Fix:** pubblicare la snapshot una volta per giro del ciclo (dopo `dispatch`, se `seq` è cambiato) invece che a ogni
batch; oppure, dopo approvazione di una dipendenza, una mappa persistente (`im`/`rpds`, clone O(1)). Una misura con
1 000 utenti e 50 bot direbbe se serve.

#### M6. Il fake legge tramite canali non limitati (`crates/mumble-bot-fake/src/conn.rs:103`, `world.rs:744`)

**Regola:** "Channels are bounded; an unbounded channel needs a written justification" (`near-rust-conventions`, Async).

**Problema:** è l'm-9 di WP-B01. Il fake assorbe tutto ciò che il bot scrive, quindi nessun test (né di questo
repository né di `near-mumble`, che riusa il fake) può mostrare la contropressione in scrittura del bot. La final review
lo accetta, ma l'elemento non è in `FOLLOW-UPS.md` e manca il commento di giustificazione nel punto di creazione.

**Fix:** registrarlo come `accepted` in `FOLLOW-UPS.md` e aggiungere un commento sui due `unbounded_channel()`; in
seguito, un canale limitato attivabile per i soli test di contropressione.

### Basso

#### B1. `set_bandwidth` risponde `Ok(())` anche quando il task voce non riceve il comando (`actor/live.rs:325-329`, `voice/mod.rs:338-346`)

**Regola:** nessun comando fire-and-forget (`librumble-bot/CLAUDE.md`, ADR-0014).
**Problema:** `VoiceLink::notify` scarta il comando quando la coda è piena fino alla riserva e scrive solo un `warn!`;
l'attore risponde comunque `Ok(())`. Il valore resta salvato per le connessioni successive, ma il doc promette che
"the Opus bitrate follows at once". Il caso è raro: la coda piena indica un task voce bloccato.
**Fix:** inviare `Bandwidth` con `notify_control` (può usare la riserva), oppure restituire un esito che dica "salvato,
non applicato".

#### B2. `select!` non `biased` nel ciclo dell'attore (`actor/live.rs:254-267`, `actor/mod.rs:243`, `:257`)

**Regola:** "One `select!` loop, `biased`, `stop` first" (`near-rust-conventions`, Actors and ports).
**Problema:** già registrato come F-B03-2. La deviazione dalla convenzione di near non è scritta nel modulo.
**Fix:** come da F-B03-2. Nel frattempo una riga nel doc di `step_connected` che dichiari la deviazione e il suo
motivo.

#### B3. Il task di connessione resta orfano se l'attore va in panico (`actor/mod.rs:319`, `:61-64`)

**Regola:** "a task that outlives its owner is a bug, so wrap spawned handles in drop guards" (`near-rust-conventions`).
**Problema:** `Phase::Connecting` tiene un `JoinHandle`, e il drop di un `JoinHandle` non interrompe il task. Se
l'attore va in panico durante la connessione, l'handshake prosegue, consuma uno slot del budget e apre una connessione
che nessuno usa. `StopGuard` pubblica `Stopped`, ma non ferma il task.
**Fix:** un `AbortOnDrop` (lo stesso tipo esiste già in `voice/source.rs:63`) attorno al `JoinHandle`.

#### B4. Errori a stringa che perdono la causa (`connect.rs:155`, `event.rs:228`, `actor/mod.rs:481-483`, `io/reader.rs:25`, `io/writer.rs:45`)

**Regola:** "Errors that lose information" (skill `rust-review`, Error handling; C-GOOD-ERR).
**Problema:** `ConnectError::Handshake(String)` e `DisconnectReason::Protocol(String)` riducono a testo errori tipizzati
(`StateError`, `MessageError`, `EstablishError`). Il chiamante non può distinguere "troppi utenti" da "frame illeggibile"
e near inoltra la stringa (`convert.rs:184`).
**Fix:** varianti tipizzate `#[non_exhaustive]` (`Protocol(ProtocolError)`, con `TooManyUsers`, `TooManyChannels`,
`Decode(Arc<MessageError>)`, `TaskPanicked`), con `#[source]` dove c'è una causa.

#### B5. Cache blob su disco senza limite e mappa del budget mai potata (`blob_store.rs:1-16`, `budget.rs:162-163`)

**Regola:** risorse limitate per un servizio di lunga durata.
**Problema:** la directory dei blob cresce con ogni blob distinto (scelta documentata nel piano WP-B01, §901, come in
Python, ma assente dal registro). `ConnectionBudget::attempts` aggiunge una chiave per ogni IP e host incontrato e non
la rimuove mai, anche a coda vuota. Nel budget di processo (`process_default`, statico) la mappa vive quanto il processo.
**Fix:** nel budget, rimuovere la voce quando `dated` e `pending` sono vuoti (in `date`). Per il disco, registrare la
scelta in `FOLLOW-UPS.md` come `accepted`, oppure una pulizia per età all'avvio come per i file `.tmp-`.

#### B6. `ALL` come array a lunghezza fissa su enum `#[non_exhaustive]` (`event.rs:52`, `event.rs:131`)

**Regola:** evoluzione dell'API, C-STRUCT-PRIVATE / `#[non_exhaustive]` (Rust API Guidelines).
**Problema:** `UserField::ALL: [Self; 13]` e `ChannelField::ALL: [Self; 9]` rendono la lunghezza parte del tipo: una
variante nuova, che `#[non_exhaustive]` dichiara compatibile, rompe chi annota il tipo. near usa `UserField::ALL` in
`near-mumble/src/convert/tests.rs:199`.
**Fix:** `pub const ALL: &'static [Self] = &[...]`.

#### B7. `Outcome`, `TextOutcome` e `Denial` non sono `#[non_exhaustive]` (`command.rs:28-37`, `:94-104`, `:106-113`)

**Regola:** C-STRUCT-PRIVATE / evoluzione (Rust API Guidelines).
**Problema:** per i due enum è probabilmente una scelta: il contratto dichiara tre esiti e near fa match esaustivi
(`convert.rs:294-296`). `Denial` però ha campi pubblici senza `#[non_exhaustive]`, quindi aggiungere un campo (ad esempio
il canale o la sessione già letti da `from_proto`) è una rottura.
**Fix:** `#[non_exhaustive]` su `Denial`. Per gli enum, documentare nel doc che la chiusura è voluta.

#### B8. Parametri `bool` e `Option<String>` posizionali nell'API pubblica (`bot.rs:322-327`, `:302-309`, `:274-291`)

**Regola:** "a `bool` parameter in a public signature" (skill `rust-review`, API design; C-CUSTOM-TYPE).
**Problema:** `create_channel(parent, name, true)` non dice cosa significa `true`; lo stesso vale per `set_mute(user,
true)`. È un rilievo di stile.
**Fix:** `enum ChannelLifetime { Permanent, Temporary }`, oppure lasciare com'è e documentare l'argomento nel testo del
metodo. Cambiarlo rompe near (`session.rs:243`).

#### B9. Copie evitabili di texture e testi (`command.rs:587`, `command.rs:828-831`, `command.rs:685-747`)

**Regola:** "Clones that exist only to satisfy the borrow checker"; buffer riusati (rumble `CLAUDE.md`).
**Problema:** una texture (fino al limite immagini del server) viene copiata dalla cache `Arc<[u8]>` in `Bytes` a ogni risposta, e un'altra
volta nel matcher (`bytes.clone()`); near la copia di nuovo (`session.rs:411`, `to_vec()`). `CommandKind` tiene il testo
e `Wire` ne tiene una copia fino al pong. Non è un percorso caldo, ma la cache potrebbe già contenere `Bytes`.
**Fix:** una cache di `Bytes` (`Bytes::from(Vec)` non copia), restituita con `clone()` a costo O(1).

#### B10. Le statistiche degli esiti sono contate nel handle (`bot.rs:394-400`, `:503-511`)

**Problema:** se il chiamante abbandona il future dopo l'invio, il comando si completa sul server ma `BotStats` non
lo conta. Il contatore sottostima proprio i casi di cancellazione.
**Fix:** contare in `Closed::finish` e in `PingFifo::teardown`, dove l'esito nasce.

#### B11. Doc obsoleti sulla posizione del piano e dell'ADR (`src/lib.rs:7-8`, `README.md:12-14`)

**Regola:** doc corretti; `CLAUDE.md` dice che piani e ADR sono stati spostati qui il 2026-12-05.
**Problema:** il crate e il README dicono ancora che il piano e l'ADR-0014 sono "of the near repository" e citano solo
`docs/WP-B01.md` come log di lavoro.
**Fix:** puntare a `docs/plans/WP-B01-librumble-bot.md`, `docs/decisions/ADR-0014-librumble-bot.md` e ai log
`docs/WP-B01.md` … `docs/WP-B04.md`.

#### B12. Commenti senza tempo

Il controllo di "now/currently/today/old/new" nei commenti trova 68 occorrenze. Tutte usano "new"/"old" come termini di
dominio ("new channel", "old connection of a ghost") o "now" come istante dell'orologio, non per descrivere lo stato del
codice. Non serve alcuna azione. Unico caso al limite, in un test: `actor/commands.rs:693` ("The content is in memory
now.").

---

## Divisione delle responsabilità

Confronto tra `librumble-bot` e `rumble/crates/rumble/src` (`state/roster.rs`, `net/bridge.rs`, `net/voice.rs`) e
l'API di `mumble-client` a `ac75709`.

### (a) Logica comune finita in librumble-bot che andrebbe spostata in librumble

| # | Logica | Dove nel bot | Equivalente in rumble | Proposta |
| --- | --- | --- | --- | --- |
| A1 | **Modello dello stato del server**: applicazione di `ChannelState`, `UserState`, `ChannelRemove` e `UserRemove`, link incrementali, limite di profondità, controllo dei cicli, nessun id pendente dopo una rimozione | `state/apply.rs` (1 635 righe) | `state/roster.rs:163-300`: stessa logica scritta di nuovo, con semantiche diverse (rumble elimina a cascata i figli e rifiuta di rimuovere un canale occupato, il bot ricollega figli e utenti al genitore; rumble ignora un utente nuovo senza nome) | Un modulo `roster` in `mumble-client` con tipi propri e una lista di modifiche tipizzata (`Change`); bot e rumble ne leggono le modifiche e decidono eventi e suoni. È la sorgente principale di divergenze future. Da pianificare come WP-L in librumble |
| A2 | **Modello dei blob**: `BlobField` (vuoto, inline o hash), regola dei 128 caratteri UTF-16 di Murmur, riconoscimento della risposta a `RequestBlob` (senza attore, campo hash), cache per hash | `state/apply.rs:27-29`, `:698-733`, `blob.rs`, `blob_store.rs` | Assente: `roster.rs:60-62` dichiara che le texture solo-hash non sono gestite ("no `RequestBlob` plumbing") | Il modello e il riconoscimento delle risposte in librumble; le cache (memoria e disco) possono restare per livello |
| A3 | **Limite di frame adattivo** dopo `ServerConfig` (`3 × image_message_length + 64 KiB`) | `io/reader.rs:39-56`, `connect.rs:459-465` | Nessuna gestione: rumble usa il limite predefinito | `Connection` e `ConnectionReader` di librumble potrebbero alzare da sole il limite alla lettura di `ServerConfig` (hanno già `server_limits()`) |
| A4 | **Tipizzazione di `Reject` e `PermissionDenied`**: `RejectKind` con `is_configuration`, `DenialKind` | `connect.rs:63-122`, `command.rs:106-201` | `bridge.rs:856` interpreta `RejectType` per i testi; `bridge.rs:250` passa il `PermissionDenied` del protocollo alla UI (violando la regola "convert at the boundary" di rumble) | Enum tipizzati in `mumble-client::handshake` e `mumble-client::message` |
| A5 | **Collante voce attorno a `TransportPolicy` e `ResyncRule`**: risposta al decrypt-IV, richiesta di resync tramite TCP, numerazione dei ping UDP e RTT | `voice/task.rs:400-411`, `voice/udp.rs` (`PingClock`, "what the library leaves to its caller") | `bridge.rs:1559-1561` ("left to the caller"), `net/voice.rs:971-990` | Un piccolo driver in librumble (ad esempio `UdpPinger` con RTT, `CryptSetup` di risposta prodotto da `VoiceSession`), per non avere due copie della parte "lasciata al chiamante" |

Restano invece giustamente nel bot, perché specifici di un bot: correlazione con ping di barriera e `Matcher`
(`correlate.rs`, `command.rs`), limitatore lato client (`ratelimit.rs`), corsie e attore, cache con snapshot ed eventi,
budget di connessione e backoff (rumble non si riconnette da solo; se in futuro lo farà, budget e backoff vanno spostati
in librumble), playback con pacer.

### (b) Workaround per carenze di `mumble-client`

| # | Workaround | Dove | Carenza in librumble | Proposta |
| --- | --- | --- | --- | --- |
| W1 | `CredentialsGuard` copia password e token da `Secret` in `String` semplici e li azzera al drop | `connect.rs:334-377` | `handshake::Credentials` (`handshake.rs:101-105`) ha campi `String` pubblici senza zeroize; solo il messaggio `Authenticate` costruito viene azzerato | `Credentials` con `Zeroizing<String>` o `ZeroizeOnDrop`. Serve anche a rumble (`ConnectParams` con password) |
| W2 | `try_addresses` e la risoluzione DNS copiati per prenotare il budget per indirizzo, con la divergenza di M2 | `connect.rs:207-221`, `:303-332` | `connect_host` non ha un hook per indirizzo | `connect_host_with(…, reserve: impl FnMut(SocketAddr) -> Fut)`, oppure esporre il `try_addresses` interno |
| W3 | `peek_sender_session`: parser protobuf scritto a mano (varint) per leggere il mittente senza decodificare | `voice/receive.rs:198-245` | `mumble_client::udp` non offre una lettura dell'intestazione senza allocare | `udp::peek_audio_sender(&[u8]) -> Option<u32>` in librumble, con i propri test di fuzzing |
| W4 | `weight()`: ricalcola `encoded_len` di ogni messaggio decodificato per il budget in byte | `io/inbound.rs:83-115` | Il reader conosce la lunghezza del frame ma non la restituisce con `Event::Message` | `Event::Message { message, frame_len }` o `ConnectionReader::last_frame_len()` |
| W5 | Messaggi raccolti fino al primo `ServerConfig` dopo `ServerSync` (al massimo 1 024 messaggi, budget in byte) | `connect.rs:438-458` | `Connection::establish` termina a `ServerSync` | Opzione di `establish` che attende il `ServerConfig` (rumble ne beneficerebbe per i limiti di testo dal primo messaggio) |

## Impatto su near

near (`crates/near-mumble`) è fissato a `4175b21`; `main` è a `52a1616`, tre commit dopo, solo documentazione. I finding
che toccano l'API pubblica o un comportamento da cui near dipende:

| Finding | Cosa cambia per near | Dove in near |
| --- | --- | --- |
| M1 id di canale pendente | Comportamento: oggi un utente con canale ignoto sparisce da `channels_info`; dopo il fix comparirebbe nella radice (o secondo la decisione del proprietario) | `convert.rs:118-132` |
| M2 errore TLS e indirizzo successivo | Comportamento: meno tentativi e slot di budget consumati per un host dual-stack con TLS rifiutato; la riconnessione dopo un errore TLS diventa più rapida da diagnosticare | nessun codice da cambiare |
| M3 `Display` di `Denial` | Il testo di negazione inviato ai plugin via MPS e restituito dalla piattaforma cambia (da `Debug` a testo leggibile). È un cambio del contenuto del protocollo verso i plugin: va annunciato | `convert.rs:295`, `session.rs:120`, `near-mps/src/server/lookup.rs:174` |
| M4 tipi di `mumble-client` nell'API | Rottura di API: `text_limits()` deve leggere il nuovo tipo `TextLimits`, e `CommandError::Rejected` porta un tipo proprio del bot | `convert.rs:22`, `:147`, `:154-160`, `:306`, `session.rs:140` |
| B4 errori tipizzati | Rottura di API: `DisconnectReason::Protocol(String)` diventa un enum; near oggi clona il testo | `convert.rs:184` |
| B6 `ALL` come slice | Rottura di API (piccola), solo in un test | `convert/tests.rs:199` |
| B7 `Denial` `#[non_exhaustive]` | Nessun impatto: near non costruisce `Denial` | — |
| B8 tipo dedicato per `temporary` | Rottura di API se adottato | `session.rs:243` |
| B9 texture come `Bytes` | Nessuna rottura (il tipo resta `Bytes`); near potrebbe evitare `to_vec()` | `session.rs:411` |
| B1 `set_bandwidth` | Nessun impatto: near non chiama `set_bandwidth` | — |
| M6 fake non limitato | I test di near basati sul fake (`tests/fake.rs`, `tests/stack.rs`) non possono verificare la contropressione in scrittura | `near-mumble/tests` |

Una nota di processo: M3, M4, B4, B6 e B8 sono cambi di API pubblica. Vanno fatti come commit `feat!` (LESSONS L5) con
l'intera suite di `mumble-bot` prima della modifica (LESSONS L6), poi il pin in near va spostato con i test di
`near-mumble` e `near-mps` (LESSONS L15).

## Incrocio con `docs/FOLLOW-UPS.md`

| Elemento | Stato nel registro | Questa revisione |
| --- | --- | --- |
| F-B03-2 `select!` non biased | open | Confermato (B2); aggiunta la deviazione dalla convenzione di near |
| F-B03-4 gruppi di key exchange TLS configurabili | upstream | Non toccato |
| F-B03-7 `Bytes` per pacchetto raw | owner | Confermato: `receive.rs:193` copia una volta per pacchetto consegnato; nessuna azione nuova |
| F-B04-1 stato del trasporto non esposto | watch | Non toccato |
| F-B04-2 ricezione raw con perdita UDP monodirezionale | watch | Non toccato |
| **m-5** id di canale pendente su `UserState` (WP-B01, final review) | **assente** | **Nuovo nel registro** (M1): rinviato in WP-B01 ma mai registrato |
| **m-9** fake con canali non limitati (WP-B01, final review) | **assente** | **Nuovo nel registro** (M6) |
| Cache blob su disco senza limite (piano WP-B01 §901) | **assente** | **Nuovo nel registro** (B5), da segnare `accepted` se la scelta resta |
| Fatti Murmur non verificati in CR2 (filtro HTML, canali ricordati, whisper e shout, corsa del primo pacchetto raw) | **assente** | Da registrare come `watch` |
| M2, M3, M4, M5, B1, B3, B4, B6-B11 | assenti | Nuovi |
| A1-A5, W1-W5 (divisione delle responsabilità) | assenti (solo F-B03-4 è `upstream`) | Nuovi: da registrare come `upstream` dopo il via del proprietario, con una riga in librumble |

Già risolti rispetto ai rinvii di WP-B01 (nessuna azione): m-4 (`JoinChannel` e `CurrentChannel` risolti dall'attore,
`command.rs:333-390`), m-6 (riserva di slot per la corsia limitata, `actor/commands.rs:265-279`), file temporanei vecchi
rimossi all'avvio (`blob_store.rs:144-174`).

## Punti di forza

- **Correlazione deterministica.** Un solo contatore di ping e una sola FIFO per barriere e keep-alive. I report
  `Written` e `Rejected` passano sullo stesso canale del pong, quindi l'ordine è garantito per costruzione
  (`io/inbound.rs:1-4`). Il batch si chiude a ogni pong, quindi una risposta legge lo stato esattamente dopo la propria
  finestra (`actor/live.rs:359-426`). Se il server risponde fuori ordine, il bot dà `CorrelationLost` e chiude la
  connessione: mai un esito sbagliato.
- **Limitatore con prova.** `ratelimit.rs` dimostra nel doc del modulo che il secchio di Murmur non trabocca, senza
  stimare il livello del server dagli istanti di invio. Il budget di connessione data lo slot alla fine del TCP connect,
  con le righe di `Meta.cpp` citate.
- **Igiene dei segreti e dei contenuti.** `Secret` azzera la memoria, ha `Debug` redatto e niente `Display` né `Eq`.
  `CredentialsGuard` azzera le credenziali anche quando il task viene interrotto. Ogni tipo con contenuto degli utenti
  (testi, commenti, nomi, motivi di kick, blob) ha un `Debug` scritto a mano che stampa solo le lunghezze. `BotConfig`
  non stampa né password, né token, né identità.
- **Disciplina async e risorse.** Canali limitati con costanti nominate. L'attore usa solo `try_send` verso writer e
  voce e non attende mai una porta. I lock (`std::sync::Mutex`) non attraversano un `.await` e un lock avvelenato viene
  recuperato con `into_inner`. Il percorso voce non alloca, e lo dimostra un allocatore che conta le allocazioni nei test
  (`test_alloc.rs`, con `#[expect(unsafe_code, reason)]` e `// SAFETY:`, unico `unsafe` del workspace e solo nei test).
  Le visite dell'albero sono iterative e hanno un limite di profondità.
- **Test.** 627 test in `mumble-bot` e 186 nel fake, su orologio in pausa, con un fake che cita le righe di Murmur che
  imita e trascrizioni dei comportamenti reali.

## Nota sui lint

Il workspace ha già una tabella `[workspace.lints]` più severa della configurazione BeautifulRust (`pedantic`,
`missing_docs`, `unwrap_used`/`expect_used`/`panic` negati, `allow_attributes_without_reason`). Non serve suggerirne una.
Nessuno dei finding di questa revisione sarebbe stato trovato da un lint: riguardano semantica, API e confini tra
repository.
