//! Record and replay against the test server: an exchange recorded is
//! answered on replay with the server never asked again; one not
//! recorded fails, listed, and is never fetched.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::replay::{
    Archive, CRYPTO, MATH_RANDOM, META, Mode, UNDATED_START_MS, derive, seeded, splitmix64,
};
use super::*;
use crate::test_server::{Reply, TestServer};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mirel-replay-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn archived(mode: Mode, dir: &Path) -> (Transport, Arc<Archive>) {
    let archive = Arc::new(Archive::new(mode, dir));
    let transport = Transport::new(Config::default()).with_archive(archive.clone());
    (transport, archive)
}

fn send(
    transport: &Transport,
    method: &str,
    url: &Url,
    body: Option<&[u8]>,
    stream: Option<&mut dyn ResponseStream>,
) -> Result<Received, NetworkError> {
    let headers = HeaderList::new();
    let abort = AbortHandle::new();
    let exchange = Exchange {
        partition: None,
        method,
        url,
        headers: &headers,
        body,
        initiator: None,
        ask: None,
        target: None,
        abort: &abort,
        body_limit: None,
        priority: None,
        lasting: false,
    };
    match stream {
        Some(stream) => transport.exchange_streaming(&exchange, stream),
        None => transport.exchange(&exchange),
    }
}

/// A stream that keeps what it is told, taking the body as it comes
/// when `streams`.
#[derive(Default)]
struct Kept {
    streams: bool,
    status: u16,
    body: Vec<u8>,
    pieces: usize,
}

impl ResponseStream for Kept {
    fn head(&mut self, status: u16, _: &[u8], _: &HeaderList, _: AddressSpace) -> bool {
        self.status = status;
        self.streams
    }
    fn body(&mut self, bytes: &[u8]) {
        self.body.extend_from_slice(bytes);
        self.pieces += 1;
    }
}

#[test]
fn an_exchange_recorded_is_answered_on_replay_without_the_server() {
    let dir = folder("answered");
    let server = TestServer::plain(|_| {
        Reply::Send(
            b"HTTP/1.1 201 Made\r\nContent-Type: text/plain\r\nX-Kept: yes\r\nContent-Length: 5\r\n\r\nhello"
                .to_vec(),
        )
    });
    let url = server.url("/page?q=1");
    let (recording, _) = archived(Mode::Record, &dir);
    let live = send(&recording, "GET", &url, None, None).unwrap();
    assert_eq!(server.requests().len(), 1);
    let index = std::fs::read_to_string(dir.join("index.tsv")).unwrap();
    assert_eq!(index.lines().count(), 1, "{index}");
    assert!(index.contains(url.as_str()), "{index}");

    let (replaying, archive) = archived(Mode::Replay, &dir);
    let replayed = send(&replaying, "GET", &url, None, None).unwrap();
    assert_eq!(server.requests().len(), 1, "the server was asked again");
    assert_eq!(replayed.response.status, 201);
    assert_eq!(replayed.response.reason, b"Made");
    assert_eq!(replayed.response.body, b"hello");
    assert_eq!(
        replayed.response.headers.get(b"x-kept"),
        Some(b"yes".to_vec())
    );
    assert_eq!(replayed.response.headers, live.response.headers);
    assert_eq!(replayed.address_space, live.address_space);
    assert!(archive.misses().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The replay clock (2026-12-07): a recording says when it began, in
/// Unix milliseconds, which its replays read; an archive from before
/// that starts at its earliest response's `date`, or else at a fixed
/// time.
#[test]
fn an_archive_says_when_its_recording_began() {
    let dir = folder("start");
    let server = TestServer::plain(|_| {
        Reply::Send(
            b"HTTP/1.1 200 OK\r\nDate: Sun, 06 Dec 2026 18:49:07 GMT\r\nContent-Length: 2\r\n\r\nok"
                .to_vec(),
        )
    });
    let began = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as f64;
    let (recording, _) = archived(Mode::Record, &dir);
    send(&recording, "GET", &server.url("/a"), None, None).unwrap();
    let (_, replaying) = archived(Mode::Replay, &dir);
    let start = replaying.start_ms();
    assert!((start - began).abs() < 5_000.0, "{start} against {began}");
    // A second recording into it keeps the first's start.
    let (again, _) = archived(Mode::Record, &dir);
    send(&again, "GET", &server.url("/b"), None, None).unwrap();
    assert_eq!(archived(Mode::Replay, &dir).1.start_ms(), start);
    // Without it, the earliest date; without one, the fixed time.
    std::fs::remove_file(dir.join(META)).unwrap();
    assert_eq!(
        archived(Mode::Replay, &dir).1.start_ms(),
        1_796_582_947_000.0
    );
    let empty = folder("start-empty");
    assert_eq!(
        archived(Mode::Replay, &empty).1.start_ms(),
        UNDATED_START_MS
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The replay's seeded randomness is the `js` crate's scheme, word for
/// word: its vectors.
#[test]
fn a_replays_randomness_is_derived_as_the_js_crate_derives_it() {
    assert_eq!(splitmix64(0), 0xe220_a839_7b1d_cdaf);
    assert_eq!(derive(42, MATH_RANDOM, 0), 0xd800_5cdd_08a0_d146);
    assert_eq!(derive(42, CRYPTO, 0), 0x0ac9_8e55_dbe3_3168);
    // Bytes are the words little-endian, a short tail cut from the next.
    let mut bytes = [0u8; 11];
    assert_eq!(seeded(42, CRYPTO, 0, &mut bytes), 2);
    assert_eq!(bytes[..8], 0x0ac9_8e55_dbe3_3168u64.to_le_bytes());
    assert_eq!(bytes[8..], derive(42, CRYPTO, 1).to_le_bytes()[..3]);
    // The same seed and place give the same bytes; another seed, others.
    let mut again = [0u8; 11];
    seeded(42, CRYPTO, 0, &mut again);
    assert_eq!(bytes, again);
    seeded(43, CRYPTO, 0, &mut again);
    assert_ne!(bytes, again);
}

#[test]
fn an_exchange_not_recorded_fails_listed_and_is_never_fetched() {
    let dir = folder("missed");
    let server = TestServer::plain(|_| Reply::ok("text/plain", b"live"));
    let (recording, _) = archived(Mode::Record, &dir);
    send(&recording, "GET", &server.url("/kept"), None, None).unwrap();

    let (replaying, archive) = archived(Mode::Replay, &dir);
    let other = server.url("/other");
    assert!(send(&replaying, "GET", &other, None, None).is_err());
    // The same URL by another method, or with another body, is another
    // exchange.
    assert!(send(&replaying, "POST", &server.url("/kept"), Some(b"x"), None).is_err());
    assert_eq!(server.requests().len(), 1, "a miss was fetched live");
    let kept = format!("POST {}", server.url("/kept").as_str());
    assert_eq!(archive.misses(), [format!("GET {}", other.as_str()), kept]);
    let listed = std::fs::read_to_string(dir.join("misses.tsv")).unwrap();
    assert_eq!(listed.lines().count(), 2, "{listed}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_key_asked_more_often_than_recorded_gets_its_last_recording() {
    let dir = folder("polled");
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    let server = TestServer::plain(move |_| {
        let n = counted.fetch_add(1, Ordering::SeqCst) + 1;
        Reply::ok("text/plain", n.to_string().as_bytes())
    });
    let url = server.url("/poll");
    let (recording, _) = archived(Mode::Record, &dir);
    for _ in 0..2 {
        send(&recording, "GET", &url, None, None).unwrap();
    }
    let (replaying, _) = archived(Mode::Replay, &dir);
    let bodies: Vec<Vec<u8>> = (0..3)
        .map(|_| {
            send(&replaying, "GET", &url, None, None)
                .unwrap()
                .response
                .body
        })
        .collect();
    assert_eq!(bodies, [b"1".to_vec(), b"2".to_vec(), b"2".to_vec()]);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_body_streamed_is_recorded_whole_and_replayed_to_a_stream_or_not() {
    let dir = folder("streamed");
    let big: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
    let body = big.clone();
    let server = TestServer::plain(move |_| Reply::ok("application/octet-stream", &body));
    let url = server.url("/big");
    let (recording, _) = archived(Mode::Record, &dir);
    let mut live = Kept {
        streams: true,
        ..Kept::default()
    };
    let received = send(&recording, "GET", &url, None, Some(&mut live)).unwrap();
    assert!(received.response.body.is_empty());
    assert_eq!(live.body, big);

    let (replaying, _) = archived(Mode::Replay, &dir);
    let mut streamed = Kept {
        streams: true,
        ..Kept::default()
    };
    let received = send(&replaying, "GET", &url, None, Some(&mut streamed)).unwrap();
    assert!(received.response.body.is_empty());
    assert_eq!(streamed.status, 200);
    assert_eq!(streamed.body, big);
    assert!(streamed.pieces > 1, "handed on a piece at a time");
    // A stream that takes only the head gets the body in the response.
    let mut headed = Kept::default();
    let received = send(&replaying, "GET", &url, None, Some(&mut headed)).unwrap();
    assert_eq!(received.response.body, big);
    assert!(headed.body.is_empty());
    assert_eq!(server.requests().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_archive_is_named_record_or_replay_and_a_folder() {
    assert_eq!(
        Archive::parse("record:D:/a").map(|a| a.mode()),
        Some(Mode::Record)
    );
    assert_eq!(
        Archive::parse("replay:D:/a").map(|a| a.mode()),
        Some(Mode::Replay)
    );
    assert!(Archive::parse("replay:").is_none());
    // A folder rooted with no drive, as Git Bash writes one, is refused on
    // Windows: it would be the current drive's `\d\x` (2026-12-05).
    if cfg!(windows) {
        assert!(Archive::parse("replay:/d/x").is_none());
        assert!(Archive::parse(r"record:\x").is_none());
        assert!(Archive::parse("replay://server/x").is_some());
        assert!(Archive::parse(r"replay:\\server\x").is_some());
    }
    assert!(Archive::parse("live:D:/a").is_none());
    assert!(Archive::parse("D:/a").is_none());
}

#[test]
fn requests_to_one_url_with_other_bodies_are_kept_apart() {
    let dir = folder("bodies");
    let server = TestServer::plain(|request| {
        let mut answer = b"got ".to_vec();
        answer.extend_from_slice(&request.body);
        Reply::ok("text/plain", &answer)
    });
    let url = server.url("/form");
    let (recording, _) = archived(Mode::Record, &dir);
    for body in [&b"a"[..], b"b"] {
        send(&recording, "POST", &url, Some(body), None).unwrap();
    }
    let (replaying, _) = archived(Mode::Replay, &dir);
    // Asked the other way round, each body gets its own answer.
    for (body, answer) in [(&b"b"[..], &b"got b"[..]), (b"a", b"got a")] {
        let received = send(&replaying, "POST", &url, Some(body), None).unwrap();
        assert_eq!(received.response.body, answer);
    }
    assert_eq!(server.requests().len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Hosts blocked by name (`MIREL_NET_BLOCK`, the lead 2026-12-05): a
/// blocked domain and its subdomains fail at once with the refusal,
/// live, recording or replaying, the server never asked and nothing
/// recorded or listed as missed; a WebSocket's handshake too. A name
/// that only ends alike is reached.
#[test]
fn a_blocked_host_fails_before_the_archive_and_the_network() {
    let dir = folder("blocked");
    let server = TestServer::plain(|_| Reply::ok("text/plain", b"live"));
    let port = server.url("/").port().unwrap();
    let here = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    let config = |blocked: &str| {
        let mut config = Config::default()
            .resolve("www.blocked.test", here)
            .resolve("blocked.test", here)
            .resolve("notblocked.test", here);
        config.blocked = replay::blocked_list(blocked);
        config
    };
    let url = |host: &str| Url::parse(&format!("http://{host}:{port}/x")).unwrap();
    let refused = |result: Result<Received, NetworkError>, host: &str| match result {
        Err(NetworkError::Resolve(why)) => {
            assert!(why.starts_with(replay::BLOCKED), "{why}");
            assert!(why.ends_with(host), "{why}");
        }
        other => panic!("{host}: {other:?}"),
    };

    // Recorded unblocked, to be replayed blocked.
    let recording =
        Transport::new(config("")).with_archive(Arc::new(Archive::new(Mode::Record, &dir)));
    send(&recording, "GET", &url("www.blocked.test"), None, None).unwrap();
    assert_eq!(server.requests().len(), 1);

    let live = Transport::new(config(" *.Blocked.Test. ,other.test"));
    for host in ["www.blocked.test", "blocked.test"] {
        refused(send(&live, "GET", &url(host), None, None), host);
    }
    let reached = send(&live, "GET", &url("notblocked.test"), None, None).unwrap();
    assert_eq!(reached.response.body, b"live");
    assert_eq!(server.requests().len(), 2);

    let headers = HeaderList::new();
    let abort = AbortHandle::new();
    let handshake = url("www.blocked.test");
    let exchange = Exchange {
        partition: None,
        method: "GET",
        url: &handshake,
        headers: &headers,
        body: None,
        initiator: None,
        ask: None,
        target: None,
        abort: &abort,
        body_limit: None,
        priority: None,
        lasting: false,
    };
    refused(
        live.upgrade(&exchange).map(|(received, _)| received),
        "www.blocked.test",
    );
    assert_eq!(server.requests().len(), 2, "a blocked handshake was sent");

    let kept = folder("blocked-kept");
    let archive = Arc::new(Archive::new(Mode::Record, &kept));
    let blocked_recording = Transport::new(config("blocked.test")).with_archive(archive);
    refused(
        send(&blocked_recording, "GET", &url("blocked.test"), None, None),
        "blocked.test",
    );
    assert!(!kept.exists(), "a blocked exchange was recorded");

    let archive = Arc::new(Archive::new(Mode::Replay, &dir));
    let replaying = Transport::new(config("blocked.test")).with_archive(archive.clone());
    refused(
        send(&replaying, "GET", &url("www.blocked.test"), None, None),
        "www.blocked.test",
    );
    assert!(archive.misses().is_empty(), "a blocked exchange was a miss");
    assert_eq!(server.requests().len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&kept);
}

/// Exchanges recorded at once write whole lines to the index: one line
/// each, none run into another.
#[test]
fn exchanges_recorded_at_once_each_write_a_whole_index_line() {
    let dir = folder("index-lines");
    let server = TestServer::plain(|_| Reply::ok("text/plain", b"live"));
    let archive = Arc::new(Archive::new(Mode::Record, &dir));
    let transport = Arc::new(Transport::new(Config::default()).with_archive(archive));
    let urls: Vec<Url> = (0..64).map(|n| server.url(&format!("/page-{n}"))).collect();
    std::thread::scope(|scope| {
        for chunk in urls.chunks(8) {
            let transport = transport.clone();
            scope.spawn(move || {
                for url in chunk {
                    send(&transport, "GET", url, None, None).unwrap();
                }
            });
        }
    });
    let index = std::fs::read_to_string(dir.join("index.tsv")).unwrap();
    assert_eq!(index.lines().count(), 64, "{index}");
    for line in index.lines() {
        assert_eq!(line.split('\t').count(), 5, "{line}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
