//! A client that goes away while its transcoded segment is being produced.
//!
//! hls.js drops a slow request and asks again. The test server cancels the
//! request's context as moss does. The engine must then give up the wait at
//! once, write no request line, and keep the ffmpeg run for the next request.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SEGMENT: &str = "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts";
const MASTER: &str = "/hls/avc_aac.mp4/master.m3u8";

/// Half of the engine's 30 s segment timeout: a wait that ends sooner was
/// cancelled.
const RELEASED: Duration = Duration::from_secs(15);

/// Answers the engine's probes, then encodes nothing.
const FAKE_FFMPEG: &str = r#"#!/bin/sh
for a in "$@"; do
  case "$a" in
    -version) echo "ffmpeg version 0.0-fake"; exit 0 ;;
    -encoders) printf ' ------\n V....D libx264 H.264\n A....D aac AAC\n'; exit 0 ;;
    -decoders) printf ' ------\n V....D h264 x\n V....D hevc x\n V....D av1 x\n V....D vp8 x\n V....D vp9 x\n A....D aac x\n'; exit 0 ;;
    -filters) printf ' ... scale V->V x\n ... overlay V->V x\n ... format V->V x\n'; exit 0 ;;
  esac
done
exec sleep 60
"#;

struct Server {
    child: Child,
    port: u16,
    log: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start(root: &Path, ffmpeg: &Path) -> Server {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut child = Command::new(env!("CARGO_BIN_EXE_vod-test-server"))
            .arg("-root")
            .arg(root)
            .args(["-listen", &format!("127.0.0.1:{port}")])
            .args(["-transcode-storage", "memory", "-ffmpeg"])
            .arg(ffmpeg)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let lines = log.clone();
        std::thread::spawn(move || {
            for line in stderr.lines().map_while(Result::ok) {
                lines.lock().unwrap().push(line);
            }
        });
        let server = Server { child, port, log };
        server.wait_for("listening on", 1);
        server
    }

    fn count(&self, needle: &str) -> usize {
        let log = self.log.lock().unwrap();
        log.iter().filter(|line| line.contains(needle)).count()
    }

    fn wait_for(&self, needle: &str, count: usize) {
        vod::test_support::wait_until(needle, RELEASED, || self.count(needle) >= count);
    }

    fn send(&self, path: &str) -> TcpStream {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(RELEASED)).unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        stream
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // SIGTERM would be enough, but a failed test must not leave a server.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("VOD_TEST_CORPUS").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/files"),
        PathBuf::from,
    );
    dir.join("avc_aac.mp4").is_file().then_some(dir)
}

#[test]
fn a_client_that_goes_away_releases_the_transcode_wait() {
    let _slot = vod::test_support::child_slot();
    let Some(corpus) = corpus_dir() else {
        eprintln!("skipping: corpus not built");
        return;
    };
    let work = tempfile::tempdir().unwrap();
    let ffmpeg = work.path().join("ffmpeg");
    std::fs::write(&ffmpeg, FAKE_FFMPEG).unwrap();
    std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).unwrap();
    let server = Server::start(&corpus, &ffmpeg);

    // A client that closes only its sending side gets no answer either.
    let mut half = server.send(SEGMENT);
    server.wait_for("transcode: ffmpeg started", 1);
    half.shutdown(Shutdown::Write).unwrap();
    let mut answer = Vec::new();
    half.read_to_end(&mut answer).unwrap();
    assert!(answer.is_empty(), "{}", String::from_utf8_lossy(&answer));
    server.wait_for("cancelled segment", 1);

    let full = server.send(SEGMENT);
    // Long enough for the request to reach the engine's wait.
    std::thread::sleep(Duration::from_millis(400));
    drop(full);
    server.wait_for("cancelled segment", 2);

    let mut answer = String::new();
    server.send(MASTER).read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
    server.wait_for("kind=master", 1);
    assert_eq!(
        server.count("kind=segment"),
        0,
        "a cancelled request was logged"
    );
    assert_eq!(
        server.count("transcode: ffmpeg started"),
        1,
        "the run was restarted"
    );
}
