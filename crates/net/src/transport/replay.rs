//! Record and replay (the lead's ruling, 2026-12-05): every exchange a
//! journey's browser makes is kept in an archive, a folder, and a later
//! run is answered from it instead of the network, so a live site's bug
//! can be worked on offline, at no cost to its traffic.
//!
//! Built only with the `replay` feature, which no release or dogfood
//! build has. The archive is named by [`ARCHIVE_VAR`], which the
//! browser's processes inherit: `record:<folder>` keeps each exchange
//! made live; `replay:<folder>` answers each from the folder, and one
//! it has no recording of fails and is listed in the folder's
//! `misses.tsv`, never fetched live. A WebSocket is not recorded, and
//! fails on replay.
//!
//! Each exchange is two files named by its key (method, URL, body) and
//! the how-many-th time it was asked: `<key>-<n>.head`, a few lines of
//! ASCII, and `<key>-<n>.body`, the body with its content codings
//! removed, as the transport hands it on. A key asked more often on
//! replay than when recorded gets its last recording again (a page that
//! polls). `index.tsv` lists the recordings.
//!
//! The same build blocks hosts by name ([`BLOCK_VAR`]): a journey's
//! live runs and its Chrome runs keep off the same hosts, and a replay
//! fails them as the live run did, archive or not.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::{Exchange, Received, ResponseStream};
use crate::http::{self, Response, Version};
use crate::{AddressSpace, HeaderList, NetworkError};

/// The environment variable naming the archive, `record:<folder>` or
/// `replay:<folder>`.
pub const ARCHIVE_VAR: &str = "MIREL_NET_ARCHIVE";

/// The environment variable naming the hosts no exchange may reach: a
/// comma list of domains, each with its subdomains (`google.com` is
/// `www.google.com` too). The journey wrapper sets it while the IP flag
/// stands (the lead, 2026-12-05), as Chrome's resolver rules are set.
pub const BLOCK_VAR: &str = "MIREL_NET_BLOCK";

/// How a blocked host's refusal begins.
pub const BLOCKED: &str = "MIREL_NET_BLOCK: blocked host";

/// The domains [`BLOCK_VAR`] lists, none when it is not set.
pub fn blocked_from_env() -> Vec<String> {
    std::env::var(BLOCK_VAR)
        .map(|list| blocked_list(&list))
        .unwrap_or_default()
}

/// The domains of a comma list, lowercase, a leading `*.` or a trailing
/// dot left off.
pub fn blocked_list(list: &str) -> Vec<String> {
    list.split(',')
        .map(|name| {
            let name = name.trim();
            let name = name.strip_prefix("*.").unwrap_or(name);
            name.trim_end_matches('.').to_ascii_lowercase()
        })
        .filter(|name| !name.is_empty())
        .collect()
}

/// The refusal of `host`, if one of `blocked` is it or a domain above
/// it; said on stderr, by host alone (a URL may carry a token).
pub(crate) fn refusal(blocked: &[String], host: &str) -> Option<NetworkError> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let hit = blocked.iter().any(|domain| {
        host == *domain
            || host
                .strip_suffix(domain.as_str())
                .is_some_and(|above| above.ends_with('.'))
    });
    hit.then(|| {
        let refusal = format!("{BLOCKED}: {host}");
        eprintln!("{refusal}");
        NetworkError::Resolve(refusal)
    })
}

/// The most of a body a recording keeps: past it, the exchange is not
/// recorded (a stream that lasts).
const MOST: usize = 256 << 20;

/// How a replayed body streamed is handed on: a piece at a time.
const PIECE: usize = 64 << 10;

/// Whether an archive is being written or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Record,
    Replay,
}

/// A folder of recorded exchanges.
#[derive(Debug)]
pub struct Archive {
    mode: Mode,
    dir: PathBuf,
    /// How many times each key has been asked in this process.
    asked: Mutex<HashMap<String, usize>>,
    /// The exchanges replay had no recording of, in this process.
    misses: Mutex<Vec<String>>,
    /// When this process opened it: a recording's start, kept in
    /// [`META`] by the first process to record.
    opened: SystemTime,
}

/// The archive's own facts, a `name<TAB>value` a line: `start_ms`, when
/// its recording began, in milliseconds since the Unix epoch, which a
/// replay's clock starts from (the replay clock, 2026-12-07).
pub const META: &str = "meta.tsv";

/// The start of an archive that says none and holds no response with a
/// date: a fixed time, so that its replays agree.
pub const UNDATED_START_MS: f64 = 1_796_400_000_000.0;

/// Whether `path`, on Windows, is rooted with no drive: `/d/x`, as Git
/// Bash writes one, or `\x`, both of which Windows reads as a folder at
/// the root of the current drive (2026-12-05: an archive named
/// `replay:/d/...` was written to `D:\d\...`). A UNC path (`\\server`,
/// `//server`) has its root. Elsewhere no path is.
pub fn rooted_without_drive(path: &str) -> bool {
    cfg!(windows)
        && ((path.starts_with('/') && !path.starts_with("//"))
            || (path.starts_with('\\') && !path.starts_with("\\\\")))
}

/// A replay's clock and seed (2026-12-07): its pages' wall clock starts
/// at its recording's start ([`Archive::start_ms`]) and runs in real
/// time, so that timers still fire; its scripts' randomness comes from
/// `seed`, the start's whole milliseconds, by [`derive`]. The `js`
/// crate's `replay` module takes the same two for `Date` and
/// `Math.random` (stream [`MATH_RANDOM`]); `crypto`'s bytes are stream
/// [`CRYPTO`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Replaying {
    pub start_ms: f64,
    pub seed: u64,
}

/// `Math.random`'s stream of a replay's seed (the `js` crate's).
pub const MATH_RANDOM: u64 = 1;
/// `crypto.getRandomValues` and `randomUUID`'s stream.
pub const CRYPTO: u64 = 2;

/// The replay [`ARCHIVE_VAR`] names, its start and seed, fixed when first
/// asked, which a process does as it starts; `None` when not replaying.
pub fn replaying() -> Option<Replaying> {
    clock().map(|(replaying, _)| replaying)
}

/// The start a replay's browser gave this process, a renderer, which
/// its sandbox keeps from the archive's folder ([`start_from`]).
static GIVEN: OnceLock<f64> = OnceLock::new();

/// Takes `start_ms` as the replay's start, as a renderer does from its
/// browser's command line, before anything asks [`replaying`]: whether it
/// was the first given.
pub fn start_from(start_ms: f64) -> bool {
    GIVEN.set(start_ms).is_ok()
}

fn clock() -> Option<(Replaying, Instant)> {
    static CLOCK: OnceLock<Option<(Replaying, Instant)>> = OnceLock::new();
    *CLOCK.get_or_init(|| {
        let archive = from_env()?;
        (archive.mode() == Mode::Replay).then(|| {
            let start_ms = GIVEN.get().copied().unwrap_or_else(|| archive.start_ms());
            (
                Replaying {
                    start_ms,
                    seed: start_ms as u64,
                },
                Instant::now(),
            )
        })
    })
}

/// The wall clock of a replay, in milliseconds since the Unix epoch: its
/// start, and the real time since [`replaying`] was first asked.
pub fn wall_ms() -> Option<f64> {
    let (replaying, at) = clock()?;
    Some(replaying.start_ms + at.elapsed().as_secs_f64() * 1000.0)
}

/// SplitMix64's step: `splitmix64(0) == 0xe220a8397b1dcdaf`.
pub fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The `index`th word of `stream` of `seed`: the `js` crate's scheme,
/// which its replay module documents.
pub fn derive(seed: u64, stream: u64, index: u64) -> u64 {
    splitmix64(splitmix64(seed ^ stream) ^ index)
}

/// `bytes` filled from the words of `stream` of `seed` from `first`
/// on, each word's bytes little-endian; the words it took.
pub fn seeded(seed: u64, stream: u64, first: u64, bytes: &mut [u8]) -> u64 {
    let mut index = first;
    for chunk in bytes.chunks_mut(8) {
        let word = derive(seed, stream, index).to_le_bytes();
        chunk.copy_from_slice(&word[..chunk.len()]);
        index += 1;
    }
    index - first
}

/// Fills `bytes` with a replay's scripts' next random bytes, stream
/// [`CRYPTO`], when replaying: `false` otherwise, the bytes untouched.
pub fn fill_seeded(bytes: &mut [u8]) -> bool {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let Some(replaying) = replaying() else {
        return false;
    };
    let words = bytes.len().div_ceil(8) as u64;
    let first = NEXT.fetch_add(words, Ordering::Relaxed);
    seeded(replaying.seed, CRYPTO, first, bytes);
    true
}

/// The archive [`ARCHIVE_VAR`] names, if any; read once.
pub fn from_env() -> Option<Arc<Archive>> {
    static NAMED: OnceLock<Option<Arc<Archive>>> = OnceLock::new();
    NAMED
        .get_or_init(|| {
            let named = std::env::var(ARCHIVE_VAR).ok()?;
            let archive = Archive::parse(&named);
            if archive.is_none() {
                eprintln!(
                    "{ARCHIVE_VAR}: expected record:<folder> or replay:<folder>, the folder \
                     with its drive: {named}"
                );
            }
            archive.map(Arc::new)
        })
        .clone()
}

impl Archive {
    pub fn new(mode: Mode, dir: impl Into<PathBuf>) -> Archive {
        Archive {
            mode,
            dir: dir.into(),
            asked: Mutex::default(),
            misses: Mutex::default(),
            opened: SystemTime::now(),
        }
    }

    /// When its recording began, in milliseconds since the Unix epoch:
    /// [`META`]'s `start_ms`; for an archive recorded before it said, the
    /// earliest `date` a response of it carries; else
    /// [`UNDATED_START_MS`]. What a replay's clocks start from.
    pub fn start_ms(&self) -> f64 {
        if let Ok(meta) = fs::read_to_string(self.dir.join(META))
            && let Some(ms) = meta.lines().find_map(|line| {
                let (name, value) = line.split_once('\t')?;
                if name != "start_ms" {
                    return None;
                }
                value.trim().parse::<f64>().ok()
            })
        {
            return ms;
        }
        fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|e| e == "head"))
            .filter_map(|entry| fs::read_to_string(entry.path()).ok())
            .filter_map(|head| {
                head.lines().find_map(|line| {
                    let (name, value) = line.strip_prefix("header ")?.split_once(' ')?;
                    if !unhex(name)?.eq_ignore_ascii_case(b"date") {
                        return None;
                    }
                    let when = crate::cookies::parse_date(&unhex(value)?)?;
                    Some(when.duration_since(UNIX_EPOCH).ok()?.as_millis() as f64)
                })
            })
            .reduce(f64::min)
            .unwrap_or(UNDATED_START_MS)
    }

    /// `record:<folder>` or `replay:<folder>`; not a folder rooted with
    /// no drive ([`rooted_without_drive`]).
    pub fn parse(named: &str) -> Option<Archive> {
        let (mode, dir) = named.split_once(':')?;
        let mode = match mode {
            "record" => Mode::Record,
            "replay" => Mode::Replay,
            _ => return None,
        };
        (!dir.is_empty() && !rooted_without_drive(dir)).then(|| Archive::new(mode, dir))
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The exchanges this process asked for that replay had no
    /// recording of: `<method> <url>`.
    pub fn misses(&self) -> Vec<String> {
        lock(&self.misses).clone()
    }

    /// `exchange` made by `live` and recorded, or answered from the
    /// archive.
    pub(crate) fn exchange(
        &self,
        exchange: &Exchange,
        stream: Option<&mut dyn ResponseStream>,
        live: impl FnOnce(&Exchange, Option<&mut dyn ResponseStream>) -> Result<Received, NetworkError>,
    ) -> Result<Received, NetworkError> {
        let key = key(exchange);
        let n = {
            let mut asked = lock(&self.asked);
            let n = asked.entry(key.clone()).or_default();
            *n += 1;
            *n - 1
        };
        match self.mode {
            Mode::Record => self.record(exchange, &key, stream, live),
            Mode::Replay => self.replay(exchange, &key, n, stream),
        }
    }

    /// A WebSocket's handshake: not recorded, and a miss on replay.
    pub(crate) fn upgrade(&self, exchange: &Exchange) -> Result<(), NetworkError> {
        match self.mode {
            Mode::Record => Ok(()),
            Mode::Replay => Err(self.missed(exchange)),
        }
    }

    fn missed(&self, exchange: &Exchange) -> NetworkError {
        let what = format!("{} {}", exchange.method, exchange.url.as_str());
        lock(&self.misses).push(what.clone());
        let _ = fs::create_dir_all(&self.dir);
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("misses.tsv"))
        {
            // One write a line: exchanges missed at once never interleave.
            let line = format!("{}\t{}\n", exchange.method, exchange.url.as_str());
            let _ = file.write_all(line.as_bytes());
        }
        NetworkError::Io(format!("replay: no recording of {what}"))
    }

    fn record(
        &self,
        exchange: &Exchange,
        key: &str,
        stream: Option<&mut dyn ResponseStream>,
        live: impl FnOnce(&Exchange, Option<&mut dyn ResponseStream>) -> Result<Received, NetworkError>,
    ) -> Result<Received, NetworkError> {
        let (received, kept) = match stream {
            Some(inner) => {
                let mut tee = Tee {
                    inner,
                    streamed: false,
                    body: Vec::new(),
                    whole: true,
                };
                let received = live(exchange, Some(&mut tee))?;
                let kept = match (tee.streamed, tee.whole) {
                    (true, true) => Some(tee.body),
                    (true, false) => None,
                    (false, _) => Some(received.response.body.clone()),
                };
                (received, kept)
            }
            None => {
                let received = live(exchange, None)?;
                let body = received.response.body.clone();
                (received, Some(body))
            }
        };
        if let Some(body) = kept {
            // A failure to keep it is the archive's, not the fetch's.
            if let Err(error) = self.keep(exchange, key, &received, &body) {
                eprintln!("replay: not recorded, {}: {error}", exchange.url.as_str());
            }
        }
        Ok(received)
    }

    /// Writes a recording, under the first free number for its key: the
    /// head file is made new, so two processes never share one.
    fn keep(
        &self,
        exchange: &Exchange,
        key: &str,
        received: &Received,
        body: &[u8],
    ) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        // The first process to record says when the recording began.
        if let Ok(mut meta) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.dir.join(META))
        {
            let ms = self
                .opened
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis());
            meta.write_all(format!("start_ms\t{ms}\n").as_bytes())?;
        }
        let mut n = 0;
        let (mut head, stem) = loop {
            let stem = format!("{key}-{n}");
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.dir.join(format!("{stem}.head")))
            {
                Ok(file) => break (file, stem),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                Err(error) => return Err(error),
            }
        };
        fs::write(self.dir.join(format!("{stem}.body")), body)?;
        let response = &received.response;
        let mut text = String::new();
        text.push_str("mirel-archive 1\n");
        text.push_str(&format!("method {}\n", exchange.method));
        text.push_str(&format!("url {}\n", exchange.url.as_str()));
        text.push_str(&format!("status {}\n", response.status));
        text.push_str(&format!("reason {}\n", hex(&response.reason)));
        text.push_str(&format!("version {}\n", version_name(response.version)));
        text.push_str(&format!("space {}\n", space_name(received.address_space)));
        for (name, value) in response.headers.iter() {
            text.push_str(&format!("header {} {}\n", hex(name), hex(value)));
        }
        head.write_all(text.as_bytes())?;
        let mut index = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("index.tsv"))?;
        // One write a line: exchanges recorded at once never
        // interleave (the first archives' did, 2026-12-05).
        let line = format!(
            "{stem}\t{}\t{}\t{}\t{}\n",
            exchange.method,
            exchange.url.as_str(),
            response.status,
            body.len()
        );
        index.write_all(line.as_bytes())
    }

    fn replay(
        &self,
        exchange: &Exchange,
        key: &str,
        n: usize,
        stream: Option<&mut dyn ResponseStream>,
    ) -> Result<Received, NetworkError> {
        let Some(recorded) = self.recorded(exchange, key, n) else {
            return Err(self.missed(exchange));
        };
        let Recorded {
            version,
            status,
            reason,
            headers,
            space,
            body,
        } = recorded;
        let mut response = Response {
            version,
            status,
            reason,
            headers,
            body: Vec::new(),
            persistent: false,
        };
        match stream {
            Some(stream) => {
                stream.protocol(version);
                if stream.head(status, &response.reason, &response.headers, space) {
                    for piece in body.chunks(PIECE) {
                        stream.body(piece);
                    }
                } else {
                    response.body = body;
                }
            }
            None => response.body = body,
        }
        Ok(Received {
            response,
            address_space: space,
        })
    }

    /// The `n`th recording of `key`, or its last when there are fewer;
    /// none when there is none of the exchange's method and URL.
    fn recorded(&self, exchange: &Exchange, key: &str, n: usize) -> Option<Recorded> {
        let mut at = n;
        let head = loop {
            match fs::read_to_string(self.dir.join(format!("{key}-{at}.head"))) {
                Ok(head) => break head,
                Err(_) if at > 0 => at -= 1,
                Err(_) => return None,
            }
        };
        let body = fs::read(self.dir.join(format!("{key}-{at}.body"))).ok()?;
        let recorded = parse_head(&head, body)?;
        (recorded.0 == exchange.method && recorded.1 == exchange.url.as_str()).then_some(recorded.2)
    }
}

/// A recording read back.
struct Recorded {
    version: Version,
    status: u16,
    reason: Vec<u8>,
    headers: HeaderList,
    space: AddressSpace,
    body: Vec<u8>,
}

/// A head file's method, URL and response.
fn parse_head(text: &str, body: Vec<u8>) -> Option<(String, String, Recorded)> {
    let mut lines = text.lines();
    if lines.next()? != "mirel-archive 1" {
        return None;
    }
    let (mut method, mut url) = (None, None);
    let mut recorded = Recorded {
        version: Version::Http11,
        status: 0,
        reason: Vec::new(),
        headers: HeaderList::new(),
        space: AddressSpace::Public,
        body,
    };
    for line in lines {
        let (field, value) = line.split_once(' ').unwrap_or((line, ""));
        match field {
            "method" => method = Some(value.to_owned()),
            "url" => url = Some(value.to_owned()),
            "status" => recorded.status = value.parse().ok()?,
            "reason" => recorded.reason = unhex(value)?,
            "version" => recorded.version = version_named(value)?,
            "space" => recorded.space = space_named(value)?,
            "header" => {
                let (name, value) = value.split_once(' ')?;
                recorded.headers.append(&unhex(name)?, &unhex(value)?);
            }
            _ => return None,
        }
    }
    (recorded.status != 0).then_some((method?, url?, recorded))
}

/// A stream told of a response as it comes, its body kept as well.
struct Tee<'a> {
    inner: &'a mut dyn ResponseStream,
    /// Whether the body came here, a piece at a time.
    streamed: bool,
    body: Vec<u8>,
    /// Whether all of it is kept: not past [`MOST`].
    whole: bool,
}

impl ResponseStream for Tee<'_> {
    fn head(
        &mut self,
        status: u16,
        reason: &[u8],
        headers: &HeaderList,
        space: AddressSpace,
    ) -> bool {
        self.streamed = self.inner.head(status, reason, headers, space);
        self.streamed
    }

    fn body(&mut self, bytes: &[u8]) {
        if self.whole && self.body.len() + bytes.len() <= MOST {
            self.body.extend_from_slice(bytes);
        } else {
            self.whole = false;
            self.body = Vec::new();
        }
        self.inner.body(bytes);
    }

    fn protocol(&mut self, version: http::Version) {
        self.inner.protocol(version);
    }
}

/// An exchange's key: its method, URL and body, hashed (FNV-1a, 64
/// bits); the head file names the method and URL, checked on replay.
fn key(exchange: &Exchange) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    eat(exchange.method.as_bytes());
    eat(exchange.url.as_str().as_bytes());
    eat(exchange.body.unwrap_or_default());
    format!("{hash:016x}")
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

fn version_name(version: Version) -> &'static str {
    match version {
        Version::Http10 => "1.0",
        Version::Http11 => "1.1",
        Version::Http2 => "2",
    }
}

fn version_named(name: &str) -> Option<Version> {
    Some(match name {
        "1.0" => Version::Http10,
        "1.1" => Version::Http11,
        "2" => Version::Http2,
        _ => return None,
    })
}

fn space_name(space: AddressSpace) -> &'static str {
    match space {
        AddressSpace::Loopback => "loopback",
        AddressSpace::Local => "local",
        AddressSpace::Public => "public",
    }
}

fn space_named(name: &str) -> Option<AddressSpace> {
    Some(match name {
        "loopback" => AddressSpace::Loopback,
        "local" => AddressSpace::Local,
        "public" => AddressSpace::Public,
        _ => return None,
    })
}
