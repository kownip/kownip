//! Go-derived tests for the session manager. The fakes mirror
//! internal/transcode/session/fake_test.go: a virtual clock, an in-memory
//! loopback, a starter whose processes the test drives, and an init store.
use super::session::*;
use crate::context::Context;
use crate::error::{Error, Result as VodResult};
use crate::gotime::Time;
use crate::source;
use crate::transcode::loopback::UploadFunc;
use crate::transcode::spec::Spec;
use crate::transcode::{ffargs, initcache, loopback, policy, proc, spec, store};
use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

struct FakeClock {
    now: Mutex<SystemTime>,
}
impl FakeClock {
    fn new() -> Arc<FakeClock> {
        Arc::new(FakeClock {
            now: Mutex::new(SystemTime::UNIX_EPOCH + Duration::from_secs(1_793_006_400)),
        })
    }
    fn now(&self) -> SystemTime {
        *self.now.lock().unwrap()
    }
    fn add(&self, d: Duration) {
        *self.now.lock().unwrap() += d;
    }
}

struct MemFile(Vec<u8>);
impl source::File for MemFile {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        if off < 0 || off as usize >= self.0.len() {
            return (0, Some(crate::error::EOF.clone()));
        }
        let n = buf.len().min(self.0.len() - off as usize);
        buf[..n].copy_from_slice(&self.0[off as usize..off as usize + n]);
        (
            n,
            if n < buf.len() {
                Some(crate::error::EOF.clone())
            } else {
                None
            },
        )
    }
    fn close(&self) -> VodResult<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        self.0.len() as i64
    }
    fn mod_time(&self) -> Time {
        Time::zero()
    }
    fn version(&self) -> String {
        "1".into()
    }
}

struct FakeProc {
    done: Mutex<bool>,
    cv: Condvar,
    err: Mutex<Option<Error>>,
    stderr: Mutex<String>,
    paused: Mutex<bool>,
    pauses: AtomicI64,
    resumes: AtomicI64,
    stops: AtomicI64,
    pause_unsupported: bool,
    /// A wedged encoder: SIGTERM is accepted but the process does not exit, so
    /// only a context can release `Manager::close` from its supervisor wait.
    stop_ignores: AtomicBool,
}
impl FakeProc {
    fn new() -> Arc<FakeProc> {
        Self::with_pause_support(false)
    }
    fn with_pause_support(pause_unsupported: bool) -> Arc<FakeProc> {
        Arc::new(FakeProc {
            done: Mutex::new(false),
            cv: Condvar::new(),
            err: Mutex::new(None),
            stderr: Mutex::new(String::new()),
            paused: Mutex::new(false),
            pauses: AtomicI64::new(0),
            resumes: AtomicI64::new(0),
            stops: AtomicI64::new(0),
            pause_unsupported,
            stop_ignores: AtomicBool::new(false),
        })
    }
    fn is_paused(&self) -> bool {
        *self.paused.lock().unwrap()
    }
    fn pause_count(&self) -> i64 {
        self.pauses.load(Ordering::SeqCst)
    }
    fn resume_count(&self) -> i64 {
        self.resumes.load(Ordering::SeqCst)
    }
    fn set_stop_ignores(&self, v: bool) {
        self.stop_ignores.store(v, Ordering::SeqCst);
    }
    fn finish(&self, err: Option<Error>, stderr: &str) {
        let mut done = self.done.lock().unwrap();
        if *done {
            return;
        }
        *self.err.lock().unwrap() = err;
        *self.stderr.lock().unwrap() = stderr.into();
        *done = true;
        self.cv.notify_all();
    }
    fn exited(&self) -> bool {
        *self.done.lock().unwrap()
    }
}
impl proc::Process for FakeProc {
    fn wait(&self) -> Option<Error> {
        let mut done = self.done.lock().unwrap();
        while !*done {
            done = self.cv.wait(done).unwrap();
        }
        self.err.lock().unwrap().clone()
    }
    fn stop(&self, _grace: Duration) -> VodResult<()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        *self.paused.lock().unwrap() = false;
        if !self.stop_ignores.load(Ordering::SeqCst) {
            self.finish(Some(Error::new("signal: terminated")), "");
        }
        Ok(())
    }
    fn pause(&self) -> VodResult<()> {
        if self.pause_unsupported {
            return Err(proc::ERR_PAUSE_UNSUPPORTED.clone());
        }
        let mut p = self.paused.lock().unwrap();
        if *p || self.exited() {
            return Ok(());
        }
        *p = true;
        self.pauses.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn resume(&self) -> VodResult<()> {
        let mut p = self.paused.lock().unwrap();
        if *p {
            *p = false;
            self.resumes.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }
    fn stderr_tail(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }
    fn pid(&self) -> i32 {
        1
    }
}

struct FakeRun {
    id: i64,
    on_upload: Option<UploadFunc>,
    run: loopback::Run,
    gone: Mutex<bool>,
    unregisters: AtomicI64,
    proc: Mutex<Option<Arc<FakeProc>>>,
}
impl FakeRun {
    fn upload(&self, name: &str, body: &mut dyn Read) -> i32 {
        if *self.gone.lock().unwrap() {
            return 404;
        }
        match &self.on_upload {
            Some(f) => f(name, body),
            None => 404,
        }
    }
    fn emit(&self, k: i64) -> i32 {
        let mut body = std::io::Cursor::new(format!("run{}:{}", self.id, k).into_bytes());
        self.upload(&format!("seg-{}.ts", k), &mut body)
    }
    fn emit_m4s(&self, k: i64) -> i32 {
        let mut body = std::io::Cursor::new(format!("run{}:{}", self.id, k).into_bytes());
        self.upload(&format!("seg-{}.m4s", k), &mut body)
    }
    fn upload_init(&self, init: &str) -> i32 {
        let mut body = std::io::Cursor::new(init.as_bytes().to_vec());
        self.upload("init.mp4", &mut body)
    }
    /// token is the last path element of the run's input URL; the Manager
    /// records the same string on the run.
    fn token(&self) -> String {
        format!("tok{}", self.id)
    }
    fn unregister_count(&self) -> i64 {
        self.unregisters.load(Ordering::SeqCst)
    }
}

struct FakeRegistrar {
    runs: Mutex<Vec<Arc<FakeRun>>>,
}
impl FakeRegistrar {
    fn count(&self) -> usize {
        self.runs.lock().unwrap().len()
    }
    fn get(&self, i: usize) -> Arc<FakeRun> {
        self.runs.lock().unwrap()[i].clone()
    }
    fn by_argv(&self, argv: &[String]) -> Option<Arc<FakeRun>> {
        let last = argv.last()?;
        self.runs
            .lock()
            .unwrap()
            .iter()
            .find(|r| last.starts_with(&format!("{}/ffmpeg.m3u8", r.run.output_base)))
            .cloned()
    }
}
impl Registrar for FakeRegistrar {
    fn register(
        &self,
        _file: Arc<dyn source::File>,
        _mod_time: Time,
        on_upload: Option<UploadFunc>,
    ) -> (loopback::Run, Box<dyn Fn() + Send + Sync>) {
        let mut runs = self.runs.lock().unwrap();
        let id = runs.len() as i64 + 1;
        let run = loopback::Run {
            input_url: format!("http://127.0.0.1:9/in/tok{}", id),
            output_base: format!("http://127.0.0.1:9/out/tok{}", id),
        };
        let fr = Arc::new(FakeRun {
            id,
            on_upload,
            run: run.clone(),
            gone: Mutex::new(false),
            unregisters: AtomicI64::new(0),
            proc: Mutex::new(None),
        });
        runs.push(fr.clone());
        let unregister = move || {
            *fr.gone.lock().unwrap() = true;
            fr.unregisters.fetch_add(1, Ordering::SeqCst);
        };
        (run, Box::new(unregister))
    }
}

struct FakeStarter {
    reg: Arc<FakeRegistrar>,
    starts: AtomicUsize,
    err: Mutex<Option<Error>>,
    pause_unsupported: AtomicI64,
    auto_segs: AtomicI64,
    pace: Mutex<Duration>,
}
impl FakeStarter {
    fn start_count(&self) -> usize {
        self.starts.load(Ordering::SeqCst)
    }
    fn set_pause_unsupported(&self, v: bool) {
        self.pause_unsupported.store(v as i64, Ordering::SeqCst);
    }
    fn set_auto_segs(&self, n: i64, pace: Duration) {
        self.auto_segs.store(n, Ordering::SeqCst);
        *self.pace.lock().unwrap() = pace;
    }
    /// encode plays ffmpeg: it uploads segments from its start to the end of
    /// the stream, skipping its turn while paused, then exits 0.
    fn encode(fr: Arc<FakeRun>, p: Arc<FakeProc>, argv: &[String], auto_segs: i64, pace: Duration) {
        let mut start = 0i64;
        for i in 0..argv.len() {
            if argv[i] == "-start_number" && i + 1 < argv.len() {
                start = argv[i + 1].parse().unwrap_or(0);
            }
        }
        for n in start..auto_segs {
            while p.is_paused() && !p.exited() {
                std::thread::sleep(Duration::from_millis(1));
            }
            if p.exited() {
                return;
            }
            std::thread::sleep(pace);
            fr.emit(n);
        }
        p.finish(None, "");
    }
}
impl proc::Starter for FakeStarter {
    fn start(
        &self,
        _ctx: &Context,
        argv: &[String],
        _dir: &str,
    ) -> VodResult<Arc<dyn proc::Process>> {
        if let Some(err) = self.err.lock().unwrap().clone() {
            return Err(err);
        }
        let fr = self
            .reg
            .by_argv(argv)
            .ok_or_else(|| Error::new("fake: argv names no registration"))?;
        let p = FakeProc::with_pause_support(self.pause_unsupported.load(Ordering::SeqCst) != 0);
        *fr.proc.lock().unwrap() = Some(p.clone());
        self.starts.fetch_add(1, Ordering::SeqCst);
        let auto_segs = self.auto_segs.load(Ordering::SeqCst);
        if auto_segs > 0 {
            let fr2 = fr.clone();
            let p2 = p.clone();
            let argv = argv.to_vec();
            let pace = *self.pace.lock().unwrap();
            std::thread::spawn(move || FakeStarter::encode(fr2, p2, &argv, auto_segs, pace));
        }
        Ok(p)
    }
}

struct FakeInits {
    rows: Mutex<HashMap<String, Vec<u8>>>,
    order: Mutex<Vec<String>>,
    pin_err: Mutex<Option<Error>>,
}
impl FakeInits {
    fn new() -> Arc<FakeInits> {
        Arc::new(FakeInits {
            rows: Mutex::new(HashMap::new()),
            order: Mutex::new(Vec::new()),
            pin_err: Mutex::new(None),
        })
    }
}
impl initcache::Store for FakeInits {
    fn get(&self, k: &initcache::Key) -> VodResult<Option<Vec<u8>>> {
        Ok(self.rows.lock().unwrap().get(&k.hash()).cloned())
    }
    fn pin(&self, k: &initcache::Key, init: &[u8]) -> VodResult<(Vec<u8>, bool)> {
        if let Some(err) = self.pin_err.lock().unwrap().clone() {
            return Err(err);
        }
        let mut rows = self.rows.lock().unwrap();
        if let Some(b) = rows.get(&k.hash()) {
            return Ok((b.clone(), false));
        }
        rows.insert(k.hash(), init.to_vec());
        self.order.lock().unwrap().push(k.hash());
        Ok((init.to_vec(), true))
    }
}

struct Harness {
    m: Arc<Manager>,
    reg: Arc<FakeRegistrar>,
    starter: Arc<FakeStarter>,
    clock: Arc<FakeClock>,
    cache: Arc<store::Cache>,
    key: StreamKey,
    opens: Arc<Mutex<i64>>,
    releases: Arc<Mutex<i64>>,
    open_err: Arc<Mutex<Option<Error>>>,
    events: Arc<Mutex<Vec<Event>>>,
}
impl Harness {
    fn new(storage: &str, seed: Option<Arc<FakeInits>>) -> Harness {
        Self::with(storage, seed, |_, _| {})
    }
    fn with(
        storage: &str,
        seed: Option<Arc<FakeInits>>,
        configure: impl FnOnce(&mut Config, &FakeStarter),
    ) -> Harness {
        Self::with_full(storage, 0, seed, "", test_key("item-1"), configure)
    }
    fn with_cap(
        storage: &str,
        cap_bytes: i64,
        seed: Option<Arc<FakeInits>>,
        configure: impl FnOnce(&mut Config, &FakeStarter),
    ) -> Harness {
        Self::with_full(storage, cap_bytes, seed, "", test_key("item-1"), configure)
    }
    fn with_full(
        storage: &str,
        cap_bytes: i64,
        seed: Option<Arc<FakeInits>>,
        version: &str,
        key: StreamKey,
        configure: impl FnOnce(&mut Config, &FakeStarter),
    ) -> Harness {
        let dir = tempfile::tempdir().unwrap();
        let cfg = store::Config {
            storage: storage.into(),
            work_dir: dir.path().join("work"),
            cache_bytes: cap_bytes,
            ..Default::default()
        };
        let cache = Arc::new(store::Cache::new(cfg).unwrap());
        let reg = Arc::new(FakeRegistrar {
            runs: Mutex::new(Vec::new()),
        });
        let starter = Arc::new(FakeStarter {
            reg: reg.clone(),
            starts: AtomicUsize::new(0),
            err: Mutex::new(None),
            pause_unsupported: AtomicI64::new(0),
            auto_segs: AtomicI64::new(0),
            pace: Mutex::new(Duration::ZERO),
        });
        let clock = FakeClock::new();
        let events: Arc<Mutex<Vec<Event>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let mut config = Config {
            ffmpeg: "/fake/ffmpeg".into(),
            cache: Some(cache.clone()),
            inits: seed.clone().map(|s| s as Arc<dyn initcache::Store>),
            ffmpeg_version: version.into(),
            starter: Some(starter.clone()),
            loopback: Some(reg.clone()),
            logger: Some(Logger::new(Arc::new(|_, _| {}))),
            now: Some({
                let c = clock.clone();
                Arc::new(move || c.now())
            }),
            on_event: Some(Arc::new(move |event: &Event| {
                sink.lock().unwrap().push(event.clone());
            })),
            reap_interval: Duration::from_secs(3600),
            exit_grace: Duration::from_millis(50),
            preset: "veryfast".into(),
            ..Default::default()
        };
        configure(&mut config, &starter);
        let h = Harness {
            m: Manager::new(config).unwrap(),
            reg,
            starter,
            clock,
            cache,
            key,
            opens: Arc::new(Mutex::new(0)),
            releases: Arc::new(Mutex::new(0)),
            open_err: Arc::new(Mutex::new(None)),
            events,
        };
        std::mem::forget(dir);
        h
    }
    fn wait_runs(&self, n: usize) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while self.reg.count() < n {
            assert!(
                std::time::Instant::now() < deadline,
                "run {n} never started"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn run(&self, i: usize) -> Arc<FakeRun> {
        self.wait_runs(i + 1);
        self.reg.get(i)
    }
    fn request_ctx(
        &self,
        ctx: Context,
        key: StreamKey,
        k: i64,
    ) -> std::sync::mpsc::Receiver<VodResult<store::Segment>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let m = self.m.clone();
        let opener = self.simple_opener();
        std::thread::spawn(move || {
            let _ = tx.send(m.segment(&ctx, key, opener, k));
        });
        rx
    }
    fn want_err(&self, rx: std::sync::mpsc::Receiver<VodResult<store::Segment>>, err: &Error) {
        let got = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .err()
            .unwrap();
        assert!(got.is(err), "got {got}, want {err}");
    }
    fn count_events(&self, kind: &str) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.kind == kind)
            .count()
    }
    fn start_events(&self) -> Vec<Event> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.kind == "start")
            .cloned()
            .collect()
    }
    fn start_of(&self, id: u64) -> Option<Event> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .find(|e| e.kind == "start" && e.run_id == id)
            .cloned()
    }
    fn end_of(&self, id: u64) -> Option<Event> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .find(|e| e.kind == "end" && e.run_id == id)
            .cloned()
    }
    fn wait_end(&self, item: &str) -> Event {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(e) = self
                .events
                .lock()
                .unwrap()
                .iter()
                .find(|e| e.kind == "end" && e.id == item)
                .cloned()
            {
                return e;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no end event for {item}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn wait_end_id(&self, id: u64) -> Event {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(e) = self.end_of(id) {
                return e;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no end event for run {id}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn stop_count(&self, i: usize) -> i64 {
        self.reg
            .get(i)
            .proc
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, |p| p.stops.load(Ordering::SeqCst))
    }
    fn waiters_of(&self, fr: &FakeRun) -> i64 {
        let token = fr.token();
        self.m
            .test_run_states()
            .iter()
            .find(|r| r.token == token)
            .map_or(0, |r| r.waiters)
    }
    fn init_waiters_of(&self, fr: &FakeRun) -> i64 {
        let token = fr.token();
        self.m
            .test_run_states()
            .iter()
            .find(|r| r.token == token)
            .map_or(0, |r| r.init_waiters)
    }
    fn proc_of(&self, fr: &FakeRun) -> Arc<FakeProc> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(p) = fr.proc.lock().unwrap().clone() {
                return p;
            }
            assert!(std::time::Instant::now() < deadline, "run has no process");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn wait_for(&self, what: &str, cond: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn serve(&self, fr: &FakeRun, from: i64, to: i64) {
        let mut k = from;
        while k < to {
            self.wait_for(
                &format!("a request on run {} for segment {}", fr.id, k),
                || self.waiters_of(fr) >= 1,
            );
            fr.emit(k);
            k += 1;
        }
    }
    fn request(&self, k: i64) -> std::sync::mpsc::Receiver<VodResult<store::Segment>> {
        self.request_key(self.key.clone(), k)
    }
    fn request_key(
        &self,
        key: StreamKey,
        k: i64,
    ) -> std::sync::mpsc::Receiver<VodResult<store::Segment>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let m = self.m.clone();
        let opener = self.simple_opener();
        std::thread::spawn(move || {
            let _ = tx.send(m.segment(&Context::background(), key, opener, k));
        });
        rx
    }
    fn simple_opener(&self) -> Opener {
        let opens = self.opens.clone();
        let releases = self.releases.clone();
        let open_err = self.open_err.clone();
        Arc::new(move |_ctx| {
            if let Some(err) = open_err.lock().unwrap().clone() {
                return Err(err);
            }
            *opens.lock().unwrap() += 1;
            let releases = releases.clone();
            Ok((
                Arc::new(MemFile(b"source".to_vec())) as Arc<dyn source::File>,
                Time::zero(),
                Box::new(move || *releases.lock().unwrap() += 1) as Box<dyn FnOnce() + Send>,
            ))
        })
    }
    fn seg(&self, rx: &std::sync::mpsc::Receiver<VodResult<store::Segment>>) -> store::Segment {
        rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap()
    }
    fn body(&self, rx: std::sync::mpsc::Receiver<VodResult<store::Segment>>) -> String {
        let mut seg = self.seg(&rx);
        let mut body = String::new();
        seg.read_to_string(&mut body).unwrap();
        seg.close();
        body
    }
    fn start_run(&self) -> Arc<FakeRun> {
        let rx = self.request(0);
        let fr = loop {
            if self.reg.count() > 0 {
                break self.reg.get(0);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        fr.emit(0);
        let _ = self.body(rx);
        fr
    }
    /// finish closes the Manager and checks the invariants every Go test ends
    /// with: each start has exactly one end, every registration was
    /// unregistered, and every opened source was released.
    fn finish(&self) {
        let (ctx, _cancel) = Context::background().with_timeout(Duration::from_secs(10));
        self.m.close(&ctx).unwrap();
        let events = self.events.lock().unwrap().clone();
        let mut starts: HashMap<u64, i64> = HashMap::new();
        let mut ends: HashMap<u64, i64> = HashMap::new();
        for e in &events {
            match e.kind.as_str() {
                "start" => *starts.entry(e.run_id).or_default() += 1,
                "end" => *ends.entry(e.run_id).or_default() += 1,
                _ => {}
            }
        }
        for (id, n) in &starts {
            assert_eq!(
                (*n, ends.get(id).copied().unwrap_or(0)),
                (1, 1),
                "run {id}: starts/ends"
            );
        }
        for id in ends.keys() {
            assert!(starts.contains_key(id), "run {id}: end without start");
        }
        assert_eq!(self.m.running(), 0, "runs alive after Close");
        for i in 0..self.reg.count() {
            assert_eq!(
                self.reg.get(i).unregister_count(),
                1,
                "registration {} unregistered {} times",
                i + 1,
                self.reg.get(i).unregister_count()
            );
        }
        assert_eq!(
            *self.opens.lock().unwrap(),
            *self.releases.lock().unwrap(),
            "opened/released mismatch"
        );
        let _ = self.cache.close();
    }
}

fn test_key(id: &str) -> StreamKey {
    StreamKey {
        id: id.into(),
        version: "v1".into(),
        spec: Spec {
            video_codec: "h264".into(),
            max_height: 720,
            max_bitrate_bps: 3_000_000,
            ..Default::default()
        },
        video_pos: 0,
        audio_pos: 1,
        burn_pos: -1,
        src_width: 1280,
        src_height: 720,
        segment_ms: 4000,
        duration_ms: 400_000,
        ..Default::default()
    }
}

fn body_of(seg: &mut store::Segment) -> String {
    let mut s = String::new();
    seg.read_to_string(&mut s).unwrap();
    s
}

fn for_each_storage(f: impl Fn(&str)) {
    for storage in ["memory", "disk"] {
        f(storage);
    }
}

fn fmp4_key(id: &str) -> StreamKey {
    let mut k = test_key(id);
    k.fmp4 = true;
    k
}

struct FailingBody(bool);
impl Read for FailingBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unexpected EOF",
            ));
        }
        self.0 = true;
        let b = b"partial";
        let n = buf.len().min(b.len());
        buf[..n].copy_from_slice(&b[..n]);
        Ok(n)
    }
}

/// BlockingReader is the read side of an io.Pipe: reads block until the test
/// writes bytes, and return EOF once the write side is closed.
struct BlockingReader {
    data: Arc<(Mutex<Vec<u8>>, Condvar)>,
    closed: Arc<Mutex<bool>>,
}
impl Read for BlockingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let (m, cv) = &*self.data;
        let mut d = m.lock().unwrap();
        while d.is_empty() && !*self.closed.lock().unwrap() {
            d = cv.wait(d).unwrap();
        }
        if d.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(d.len());
        buf[..n].copy_from_slice(&d[..n]);
        d.drain(..n);
        Ok(n)
    }
}

impl FakeRun {
    fn direct_upload(&self, name: &str, body: &mut dyn Read) -> i32 {
        match &self.on_upload {
            Some(f) => f(name, body),
            None => 404,
        }
    }
}

impl FakeInits {
    fn all(&self) -> Vec<Vec<u8>> {
        let order = self.order.lock().unwrap().clone();
        let rows = self.rows.lock().unwrap();
        order.iter().map(|id| rows[id].clone()).collect()
    }
    fn fail_pins(&self, err: Error) {
        *self.pin_err.lock().unwrap() = Some(err);
    }
}

impl Harness {
    fn init_request(&self) -> std::sync::mpsc::Receiver<VodResult<Vec<u8>>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let m = self.m.clone();
        let key = self.key.clone();
        let opener = self.simple_opener();
        std::thread::spawn(move || {
            let _ = tx.send(m.init(&Context::background(), key, opener));
        });
        rx
    }
    fn want_init(&self, rx: std::sync::mpsc::Receiver<VodResult<Vec<u8>>>, want: &str) {
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(String::from_utf8_lossy(&got), want);
    }
    fn want_init_err(&self, rx: std::sync::mpsc::Receiver<VodResult<Vec<u8>>>, target: &Error) {
        let got = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .err()
            .unwrap();
        assert!(got.is(target), "got {got}, want {target}");
    }
    fn seg_waiter(&self, fr: &FakeRun) {
        self.wait_for("a segment request to wait on the run", || {
            self.waiters_of(fr) == 1
        });
    }
}

fn new_init_harness(
    storage: &str,
    cap_bytes: i64,
    inits: Option<Arc<FakeInits>>,
    version: &str,
    configure: impl FnOnce(&mut Config, &FakeStarter),
) -> Harness {
    Harness::with_full(
        storage,
        cap_bytes,
        inits,
        version,
        fmp4_key("item-1"),
        configure,
    )
}

#[test]
fn test_stream_key_hash() {
    let key = test_key("item-1");
    // The MPEG-TS hash is pinned: cached segments are addressed by it, so a
    // change would orphan every segment of a running server.
    const TS_HASH: &str = "557dfc86124d57601d5c77dfd1d277ee";
    assert_eq!(key.hash(), TS_HASH);
    let mut fmp4 = key.clone();
    fmp4.fmp4 = true;
    assert_ne!(fmp4.hash(), TS_HASH);
    let h = key.hash();
    assert_eq!(h.len(), 32);
    assert_eq!(h, key.clone().hash());
    let mut other = key.clone();
    other.version = "v2".into();
    assert_ne!(h, other.hash());
    let mut hw = key.clone();
    hw.encoder = ffargs::Profile {
        backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
        ..Default::default()
    };
    assert_ne!(h, hw.hash());
    assert_eq!(key.segments(), 100);
}

#[test]
fn test_stream_key_audio_hash() {
    let video = StreamKey {
        id: "f".into(),
        version: "v1".into(),
        spec: Spec {
            video_codec: "h264".into(),
            ..Default::default()
        },
        video_pos: 0,
        audio_pos: 1,
        burn_pos: -1,
        src_width: 1280,
        src_height: 720,
        segment_ms: 6000,
        duration_ms: 60000,
        fmp4: true,
        ..Default::default()
    };
    assert!(!video.audio_only());
    let mut audio = video.clone();
    audio.audio = spec::AudioSpec {
        codec: "aac".into(),
        channels: 6,
        bitrate_bps: 384_000,
    };
    assert!(audio.audio_only());
    assert_ne!(audio.hash(), video.hash());
    let mut other = audio.clone();
    other.audio.channels = 2;
    assert_ne!(other.hash(), audio.hash());
    assert_eq!(audio.segments(), 10);
}

#[test]
fn test_basics() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let first = h.request(0);
        let fr = h.run(0);
        assert_eq!(fr.emit(0), 201);
        assert_eq!(h.body(first), "run1:0");

        let second = h.request(1);
        fr.emit(1);
        assert_eq!(h.body(second), "run1:1");
        assert_eq!(h.reg.count(), 1, "sequential requests registered runs");
        h.finish();
    });
}

#[test]
fn test_wait_versus_restart() {
    for_each_storage(|storage| {
        // Fast run is waited for.
        {
            let h = Harness::new(storage, None);
            let first = h.request(0);
            h.run(0).emit(0);
            h.body(first);
            let ch = h.request(2);
            let fr = h.run(0);
            fr.emit(1);
            fr.emit(2);
            assert_eq!(h.body(ch), "run1:2");
            assert_eq!(h.reg.count(), 1, "a fast run must be waited for");
            h.finish();
        }
        // Slow run is not waited for.
        {
            let h = Harness::new(storage, None);
            let first = h.request(0);
            let fr = h.run(0);
            h.clock.add(Duration::from_secs(10));
            fr.emit(0);
            h.body(first);
            let ch = h.request(2);
            h.wait_runs(2);
            h.reg.get(1).emit(2);
            assert_eq!(h.body(ch), "run2:2", "want the new run's output");
            h.finish();
        }
        // A request past the gap starts a run.
        {
            let h = Harness::new(storage, None);
            let first = h.request(0);
            h.run(0).emit(0);
            h.body(first);
            let ch = h.request(8);
            h.wait_runs(2);
            h.reg.get(1).emit(8);
            assert_eq!(h.body(ch), "run2:8");
            h.finish();
        }
    });
}

#[test]
fn test_seek_away() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.idle_timeout = Duration::from_secs(60)
        });
        let first = h.request(0);
        h.run(0).emit(0);
        h.body(first);
        let far = h.request(50);
        h.wait_runs(2);
        h.reg.get(1).emit(50);
        h.body(far);
        assert_eq!(h.stop_count(0), 0, "run 1 stopped by the seek");
        h.clock.add(Duration::from_secs(59));
        let keep = h.request(51);
        h.reg.get(1).emit(51);
        h.body(keep);
        h.m.reap();
        assert_eq!(h.stop_count(0), 0, "run 1 stopped before IdleTimeout");
        h.clock.add(Duration::from_secs(2));
        h.m.reap();
        assert_eq!(h.wait_end_id(1).reason, "idle");
        assert_eq!(h.stop_count(1), 0, "run 2 stopped while its viewer asked");
        h.finish();
    });
}

#[test]
fn test_scrub() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        for i in 0..10i64 {
            let k = 2 + 9 * i;
            let (ctx, cancel) = Context::background().with_cancel();
            let ch = h.request_ctx(ctx, h.key.clone(), k);
            h.wait_runs((i + 1) as usize);
            assert!(h.m.running() <= 2, "runs alive during a scrub");
            cancel.cancel();
            h.want_err(ch, &crate::error::CONTEXT_CANCELED);
        }
        let last = h.request(95);
        let fr = h.run(10);
        assert!(h.m.running() <= 2, "runs alive at the last request");
        fr.emit(95);
        assert_eq!(h.body(last), "run11:95");
        for id in 1..=10 {
            assert_eq!(h.wait_end_id(id).reason, "seek", "run {id}");
        }
        h.finish();
    });
}

#[test]
fn test_stopped_run_is_not_a_failure() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let a = h.request(0);
        h.wait_runs(1);
        let b = h.request(2);
        h.wait_runs(2);
        h.reg.get(1).emit(2);
        h.run(0).emit(0);
        h.body(a);
        let w = h.request(3);
        h.wait_for("the request to wait on run 1", || {
            h.waiters_of(&h.reg.get(0)) == 1
        });
        h.run(0).emit(1);
        assert_eq!(h.wait_end_id(1).reason, "merged");
        h.reg.get(1).emit(3);
        assert_eq!(h.body(w), "run2:3", "want run 2's output");
        assert_eq!(h.body(b), "run2:2");
        assert_eq!(h.m.test_failed_count(&h.key.hash()), 0);
        h.finish();
    });
}

#[test]
fn test_real_failure() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let first = h.request(0);
        h.proc_of(&h.run(0))
            .finish(Some(Error::new("exit status 1")), "boom: bad input");
        h.want_err(first, &ERR_ENCODER);
        let e = h.wait_end_id(1);
        assert_eq!(e.reason, "error");
        assert!(e.err.is_some(), "end event has no cause");
        h.want_err(h.request(0), &ERR_ENCODER);
        assert_eq!(h.starter.start_count(), 1, "retry started a process");
        h.clock.add(FAILURE_MEMO);
        let again = h.request(0);
        h.run(1).emit(0);
        assert_eq!(h.body(again), "run2:0");
        h.finish();
    });
}

#[test]
fn test_exit_zero_before_segment_is_past_end() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let first = h.request(0);
        let fr = h.run(0);
        fr.emit(0);
        h.body(first);
        for k in 1..5 {
            fr.emit(k);
        }
        let ch = h.request(7);
        h.wait_for("the request to wait on the run", || h.waiters_of(&fr) == 1);
        h.proc_of(&fr).finish(None, "");
        h.want_err(ch, &ERR_PAST_END);
        h.finish();
    });
}

#[test]
fn test_last_upload_arriving_after_clean_exit() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.exit_grace = Duration::from_secs(5)
        });
        let last = h.key.segments() - 1;
        let ch = h.request(last);
        h.wait_runs(1);
        let fr = h.run(0);
        h.proc_of(&fr).finish(None, "");
        std::thread::sleep(Duration::from_millis(50));
        fr.emit(last);
        assert!(!h.body(ch).is_empty(), "last segment is empty");
        h.finish();
    });
}

#[test]
fn test_two_viewers_same_position() {
    for_each_storage(|storage| {
        let h = Arc::new(Harness::new(storage, None));
        const SEGS: i64 = 10;
        let mut threads = Vec::new();
        for _ in 0..2 {
            let h = h.clone();
            threads.push(std::thread::spawn(move || {
                for k in 0..SEGS {
                    let seg =
                        h.m.segment(&Context::background(), h.key.clone(), h.simple_opener(), k)
                            .unwrap();
                    let mut seg = seg;
                    let mut b = String::new();
                    seg.read_to_string(&mut b).unwrap();
                    seg.close();
                    assert_eq!(b, format!("run1:{}", k));
                }
            }));
        }
        h.serve(&h.run(0), 0, SEGS);
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(h.reg.count(), 1, "two viewers at one position");
        h.finish();
    });
}

#[test]
fn test_two_viewers_far_apart() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let play = |from: i64, to: i64, run_idx: usize, name: &str| {
            for k in from..to {
                let ch = h.request(k);
                h.run(run_idx).emit(k);
                assert_eq!(h.body(ch), format!("{}:{}", name, k));
            }
        };
        play(0, 10, 0, "run1");
        play(50, 60, 1, "run2");
        assert_eq!(h.reg.count(), 2);
        for id in 1..=2 {
            assert!(h.end_of(id).is_none(), "run {id} ended while watched");
        }
        h.finish();
    });
}

#[test]
fn test_catch_up_merge() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let a = h.request(0);
        h.wait_runs(1);
        let b = h.request(10);
        h.wait_runs(2);
        h.reg.get(1).emit(10);
        assert_eq!(h.body(b), "run2:10");
        let fa = h.run(0);
        fa.emit(0);
        h.body(a);
        for k in 1..=9 {
            fa.emit(k);
        }
        assert_eq!(h.wait_end_id(1).reason, "merged");
        let c10 = h.request(10);
        assert_eq!(h.body(c10), "run2:10");
        let c11 = h.request(11);
        h.reg.get(1).emit(11);
        assert_eq!(h.body(c11), "run2:11");
        assert_eq!(h.reg.count(), 2);
        h.finish();
    });
}

#[test]
fn test_evicted_passed_segment_starts_run() {
    for_each_storage(|storage| {
        // Each segment body is 6 bytes, so the cap holds one of the two below.
        let h = Harness::with_cap(storage, 8, None, |cfg, _| {
            cfg.segment_timeout = Duration::from_secs(2)
        });
        let first = h.request(0);
        let fr = h.run(0);
        fr.emit(0);
        h.body(first);
        fr.emit(1);
        assert!(
            !h.cache.has(&h.key.hash(), 0),
            "segment 0 is still cached; the cap did not evict it"
        );
        let ch = h.request(0);
        h.wait_runs(2);
        h.reg.get(1).emit(0);
        assert_eq!(h.body(ch), "run2:0");
        assert_eq!(h.starter.start_count(), 2);
        h.finish();
    });
}

#[test]
fn test_start_and_open_failures() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        *h.open_err.lock().unwrap() = Some(Error::new("source gone"));
        h.want_err(h.request(0), &ERR_ENCODER);
        assert_eq!(h.reg.count(), 0, "a source that would not open registered");
        *h.open_err.lock().unwrap() = None;
        *h.starter.err.lock().unwrap() = Some(Error::new("no such file"));
        h.want_err(h.request(0), &ERR_ENCODER);
        h.want_err(h.request(0), &ERR_ENCODER);
        assert_eq!(h.reg.count(), 1, "a failed start was retried at once");
        *h.starter.err.lock().unwrap() = None;
        h.clock.add(FAILURE_MEMO);
        let ch = h.request(0);
        h.run(1).emit(0);
        assert_eq!(h.body(ch), "run2:0");
        h.finish();
    });
}

#[test]
fn test_duplicate_segment_keeps_first_copy() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let a = h.request(0);
        h.wait_runs(1);
        let b = h.request(5);
        h.wait_runs(2);
        assert_eq!(h.reg.get(1).emit(5), 201);
        let held = h.seg(&b);
        assert_eq!(h.reg.get(0).emit(5), 201);
        assert_eq!(
            h.cache.bytes(),
            "run2:5".len() as i64,
            "cache holds more than the first copy"
        );
        let mut held = held;
        let mut b5 = String::new();
        held.read_to_string(&mut b5).unwrap();
        assert_eq!(b5, "run2:5");
        held.close();
        h.reg.get(0).emit(0);
        h.body(a);
        h.finish();
    });
}

#[test]
fn test_cut_off_upload_stores_nothing() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let ch = h.request(0);
        let fr = h.run(0);
        let mut body = FailingBody(false);
        assert_eq!(fr.upload("seg-0.ts", &mut body), 400);
        assert!(!h.cache.has(&h.key.hash(), 0));
        assert_eq!(h.cache.bytes(), 0);
        let states = h.m.test_run_states();
        let r = states.iter().find(|r| r.token == fr.token()).unwrap();
        assert_eq!((r.next, r.stopping), (0, false));
        assert_eq!(fr.emit(0), 201);
        assert_eq!(h.body(ch), "run1:0");
        h.finish();
    });
}

#[test]
fn test_bad_names_refused() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let ch = h.request(0);
        let fr = h.run(0);
        for name in [
            "seg-01.ts",
            "seg--1.ts",
            "seg-+1.ts",
            "seg-100.ts",
            "seg-.ts",
            "seg-0.ts.ts",
            "seg-0.TS",
            "seg-0",
            "other.ts",
            "seg-x.ts",
        ] {
            let mut body = std::io::Cursor::new(b"x".to_vec());
            assert_eq!(fr.upload(name, &mut body), 400, "upload {name}");
        }
        assert_eq!(h.cache.bytes(), 0, "refused names stored bytes");
        let mut playlist = std::io::Cursor::new(b"#EXTM3U".to_vec());
        assert_eq!(fr.upload("ffmpeg.m3u8", &mut playlist), 201);
        assert_eq!(fr.emit(99), 201);
        fr.emit(0);
        h.body(ch);
        h.finish();
    });
}

#[test]
fn test_touch_refreshes_idle_clock() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.idle_timeout = Duration::from_secs(60)
        });
        let first = h.request(0);
        h.run(0).emit(0);
        h.body(first);
        h.clock.add(Duration::from_secs(59));
        h.m.touch(h.key.clone());
        h.clock.add(Duration::from_secs(2));
        h.m.reap();
        assert_eq!(h.proc_of(&h.run(0)).stops.load(Ordering::SeqCst), 0);
        h.clock.add(Duration::from_secs(60));
        h.m.reap();
        assert_eq!(h.wait_end_id(1).reason, "idle");
        h.finish();
    });
}

#[test]
fn test_close_ends_runs_and_refuses_work() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let a = h.request(0);
        h.wait_runs(1);
        let (ctx, _cancel) = Context::background().with_timeout(Duration::from_secs(5));
        h.m.close(&ctx).unwrap();
        h.want_err(a, &ERR_CLOSED);
        assert_eq!(h.wait_end_id(1).reason, "closed");
        let err =
            h.m.segment(&Context::background(), h.key.clone(), h.simple_opener(), 0)
                .err()
                .unwrap();
        assert!(err.is(&ERR_CLOSED));
        h.finish();
    });
}

/// `Close` stops and joins the idle reaper, as Go's `close(m.reapStop);
/// <-m.reapDone` does, and it must not wait out the reap interval to do it. The
/// harness reaps once an hour, so a `Close` that only signalled the reaper
/// would hang for an hour here; one that announced the reaper's exit itself
/// (what this used to do) would return at once but leave the thread running.
#[test]
fn test_close_stops_and_joins_the_reaper() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.reap_interval = Duration::from_secs(600)
        });
        assert!(
            !h.m.test_reaper_stopped(),
            "the reaper stopped before Close"
        );
        assert!(
            !h.m.test_reaper_joined(),
            "the reaper was joined before Close"
        );
        let start = std::time::Instant::now();
        h.m.close(&Context::background()).unwrap();
        let took = start.elapsed();
        assert!(
            took < Duration::from_secs(2),
            "Close waited out the reap interval: {took:?}"
        );
        assert!(h.m.test_reaper_stopped(), "Close did not stop the reaper");
        assert!(
            h.m.test_reaper_joined(),
            "Close returned before the reaper exited"
        );
        h.finish();
    });
}

/// A cancelled or expired context releases `Close` from the supervisor wait, as
/// Go's `select { case <-drained: case <-ctx.Done() }` does. The run is still
/// stopped and its supervisor still finishes later, delivering the queued
/// "end": only the caller stops blocking. With a wedged encoder (`p.wait()`
/// never returns, as a real ffmpeg that ignores SIGTERM) the old port blocked
/// for an hour here and Go returns at once.
#[test]
fn test_close_honours_the_context_while_supervisors_run() {
    for_each_storage(|storage| {
        // The context's deadline ends the wait with DeadlineExceeded.
        {
            let h = Harness::with(storage, None, |_, _| {});
            let waiting = h.request(0);
            h.wait_runs(1);
            let fr = h.run(0);
            let p = h.proc_of(&fr);
            p.set_stop_ignores(true);
            let (ctx, _cancel) = Context::background().with_timeout(Duration::from_millis(60));
            let start = std::time::Instant::now();
            let err = h.m.close(&ctx).expect_err("Close must report the context");
            let took = start.elapsed();
            assert!(err.is(&crate::error::DEADLINE_EXCEEDED), "got {err}");
            assert!(
                took >= Duration::from_millis(50),
                "Close returned before the context ended: {took:?}"
            );
            assert!(
                took < Duration::from_secs(2),
                "Close ignored the context deadline: {took:?}"
            );
            assert_eq!(h.m.running(), 1, "the wedged run ended on its own");
            assert_eq!(h.m.test_supervisors(), 1, "Close waited out the supervisor");
            assert_eq!(h.stop_count(0), 1, "the run was not stopped");
            assert!(h.end_of(1).is_none(), "the run ended before Close returned");
            // The supervisor is still there: once the process exits it ends the
            // run, releases the source and delivers the event Close queued.
            p.finish(None, "");
            assert_eq!(h.wait_end_id(1).reason, "closed");
            h.want_err(waiting, &ERR_CLOSED);
            h.wait_for("the supervisor to end", || h.m.running() == 0);
            h.finish();
        }
        // A cancel handle releases it the same way, with Canceled.
        {
            let h = Harness::with(storage, None, |_, _| {});
            let waiting = h.request(0);
            h.wait_runs(1);
            let fr = h.run(0);
            let p = h.proc_of(&fr);
            p.set_stop_ignores(true);
            let (ctx, cancel) = Context::background().with_cancel();
            cancel.cancel();
            let start = std::time::Instant::now();
            let err = h.m.close(&ctx).expect_err("Close must report the context");
            let took = start.elapsed();
            assert!(err.is(&crate::error::CONTEXT_CANCELED), "got {err}");
            assert!(
                took < Duration::from_secs(2),
                "Close ignored the cancelled context: {took:?}"
            );
            assert_eq!(h.m.test_supervisors(), 1);
            p.finish(None, "");
            assert_eq!(h.wait_end_id(1).reason, "closed");
            h.want_err(waiting, &ERR_CLOSED);
            h.finish();
        }
    });
}

#[test]
fn test_capacity() {
    for_each_storage(|storage| {
        // Live runs are never stopped to make room.
        {
            let h = Harness::with(storage, None, |cfg, _| cfg.max_concurrent = 2);
            let a = h.request_key(test_key("A"), 0);
            h.wait_runs(1);
            let b = h.request_key(test_key("B"), 0);
            h.wait_runs(2);
            h.want_err(h.request_key(test_key("C"), 0), &ERR_BUSY);
            assert_eq!(h.count_events("reject"), 1);
            for i in 0..2 {
                assert_eq!(h.stop_count(i), 0, "run {} stopped for a rejection", i + 1);
            }
            h.reg.get(0).emit(0);
            assert_eq!(h.body(a), "run1:0");
            h.reg.get(1).emit(0);
            assert_eq!(h.body(b), "run2:0");
            h.finish();
        }
        // An abandoned run is reclaimed before rejecting.
        {
            let h = Harness::with(storage, None, |cfg, _| cfg.max_concurrent = 2);
            let a = h.request_key(test_key("A"), 0);
            h.wait_runs(1);
            let (ctx, cancel) = Context::background().with_cancel();
            let b = h.request_ctx(ctx, test_key("B"), 0);
            h.wait_runs(2);
            cancel.cancel();
            h.want_err(b, &crate::error::CONTEXT_CANCELED);
            let d = h.request_key(test_key("C"), 0);
            h.wait_runs(3);
            h.reg.get(2).emit(0);
            assert_eq!(h.body(d), "run3:0");
            assert_eq!(h.wait_end_id(2).reason, "seek");
            h.reg.get(0).emit(0);
            h.body(a);
            h.finish();
        }
        // An idle run is reclaimed before rejecting.
        {
            let h = Harness::with(storage, None, |cfg, _| {
                cfg.max_concurrent = 1;
                cfg.idle_timeout = Duration::from_secs(60);
            });
            let a = h.request_key(test_key("A"), 0);
            h.wait_runs(1);
            h.reg.get(0).emit(0);
            h.body(a);
            h.clock.add(Duration::from_secs(31));
            let d = h.request_key(test_key("B"), 0);
            h.wait_runs(2);
            h.reg.get(1).emit(0);
            assert_eq!(h.body(d), "run2:0");
            assert_eq!(h.wait_end_id(1).reason, "evicted");
            h.finish();
        }
    });
}

#[test]
fn test_timeout_and_cancel() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.segment_timeout = Duration::from_millis(50)
        });
        h.want_err(h.request(0), &ERR_TIMEOUT);
        let fr = h.run(0);
        assert_eq!(h.proc_of(&fr).stops.load(Ordering::SeqCst), 0);
        let ch = h.request(0);
        fr.emit(0);
        assert_eq!(h.body(ch), "run1:0");

        let (ctx, cancel) = Context::background().with_cancel();
        let ch = h.request_ctx(ctx, h.key.clone(), 1);
        h.wait_for("the cancelled request to wait", || h.waiters_of(&fr) == 1);
        let start = std::time::Instant::now();
        cancel.cancel();
        h.want_err(ch, &crate::error::CONTEXT_CANCELED);
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(h.proc_of(&fr).stops.load(Ordering::SeqCst), 0);
        h.finish();
    });
}

/// A cancelled request must wake its segment wait at once, not on the poll that
/// used to bound it (`wait_changed`'s 20 ms cap, `Done::wait`'s 50 ms cap).
///
/// Twenty cancels are timed individually. The check is deliberately on the
/// **distribution**, not on every sample: a notification wakes in microseconds
/// (median ~20 µs measured), while a poll-only wait averages half its interval,
/// so its median is ~10 ms for the 20 ms cap and ~25 ms for the 50 ms one. A
/// loaded machine can add a scheduler spike to a few samples — one 17.6 ms
/// maximum was seen under 8× `yes` — so individual outliers are allowed and the
/// median plus a generous count of large outliers carry the detection. Both
/// polling medians fail the median bound by a wide margin.
#[test]
fn test_cancel_wakes_a_segment_wait_without_polling() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.segment_timeout = Duration::from_secs(30)
        });
        let first = h.request(0);
        let fr = h.run(0);
        fr.emit(0);
        h.body(first);

        let mut slow = 0;
        let mut samples = Vec::new();
        for i in 0..20 {
            let (ctx, cancel) = Context::background().with_cancel();
            let ch = h.request_ctx(ctx, h.key.clone(), 1);
            h.wait_for("the request to wait", || h.waiters_of(&fr) == 1);
            let start = std::time::Instant::now();
            cancel.cancel();
            h.want_err(ch, &crate::error::CONTEXT_CANCELED);
            let took = start.elapsed();
            if took > Duration::from_millis(20) {
                slow += 1;
            }
            samples.push(took);
            assert_eq!(h.proc_of(&fr).stops.load(Ordering::SeqCst), 0, "cancel {i}");
        }
        samples.sort();
        let median = samples[samples.len() / 2];
        println!(
            "{storage}: cancel->return min {:?} median {:?} max {:?}",
            samples[0],
            median,
            samples[samples.len() - 1]
        );
        let max = samples[samples.len() - 1];
        assert!(
            median <= Duration::from_millis(6),
            "{storage}: median cancel->return {median:?} (max {max:?}); \
             the waits are polling instead of waking on cancellation"
        );
        assert!(
            slow <= 5,
            "{storage}: {slow} of 20 cancelled waits took more than 20 ms (median {median:?}, \
             max {max:?}); the waits are polling instead of waking on cancellation"
        );
        h.finish();
    });
}

/// A timeout context ends the same waits on time: the wait is bounded by
/// `Context::deadline`, so a 60 ms request context beats the 30 s segment
/// timeout without any timer notification.
#[test]
fn test_context_deadline_ends_a_segment_wait() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.segment_timeout = Duration::from_secs(30)
        });
        let first = h.request(0);
        let fr = h.run(0);
        fr.emit(0);
        h.body(first);

        let (ctx, _cancel) = Context::background().with_timeout(Duration::from_millis(60));
        let ch = h.request_ctx(ctx, h.key.clone(), 1);
        h.wait_for("the request to wait", || h.waiters_of(&fr) == 1);
        let start = std::time::Instant::now();
        h.want_err(ch, &crate::error::DEADLINE_EXCEEDED);
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(50),
            "returned early: {took:?}"
        );
        assert!(took < Duration::from_secs(2), "deadline overshot: {took:?}");
        h.finish();
    });
}

/// Sixteen requests waiting on one run, all cancelled by a single parent
/// cancellation: every waiter wakes (a lost wakeup would sit out the 30 s
/// segment timeout) and each is told it was cancelled, not timed out.
#[test]
fn test_one_cancel_wakes_every_waiter() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.segment_timeout = Duration::from_secs(30)
        });
        let first = h.request(0);
        let fr = h.run(0);
        fr.emit(0);
        h.body(first);

        let (parent, cancel) = Context::background().with_cancel();
        let chans: Vec<_> = (0..16)
            .map(|_| {
                let (ctx, _child) = parent.with_cancel();
                h.request_ctx(ctx, h.key.clone(), 1)
            })
            .collect();
        h.wait_for("all sixteen requests to wait", || h.waiters_of(&fr) == 16);
        let start = std::time::Instant::now();
        cancel.cancel();
        for ch in chans {
            h.want_err(ch, &crate::error::CONTEXT_CANCELED);
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "waiters did not wake together: {:?}",
            start.elapsed()
        );
        h.finish();
    });
}

/// The other side of the race: cancel may land before the request has reached
/// its wait (or before it even starts). The request must return the context's
/// error instead of waiting out the deadline.
#[test]
fn test_cancel_before_the_wait_registers() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.segment_timeout = Duration::from_secs(30)
        });
        let first = h.request(0);
        let fr = h.run(0);
        fr.emit(0);
        h.body(first);

        for i in 0..50 {
            let (ctx, cancel) = Context::background().with_cancel();
            let ch = h.request_ctx(ctx, h.key.clone(), 1);
            // Vary the delay so the cancel lands before, during and after the
            // request's registration.
            std::thread::sleep(Duration::from_micros(i * 20));
            cancel.cancel();
            h.want_err(ch, &crate::error::CONTEXT_CANCELED);
        }
        h.finish();
    });
}

#[test]
fn test_throttle_without_pause() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, st| {
            cfg.max_ahead = 2;
            st.set_pause_unsupported(true);
        });
        let first = h.request(0);
        let fr = h.run(0);
        fr.emit(0);
        h.body(first);
        fr.emit(1);
        fr.emit(2);
        assert_eq!(h.wait_end_id(1).reason, "ahead");
        for k in 0..=2 {
            assert_eq!(h.body(h.request(k)), format!("run1:{}", k));
        }
        assert_eq!(h.starter.start_count(), 1);
        let ch = h.request(3);
        h.wait_runs(2);
        h.reg.get(1).emit(3);
        assert_eq!(h.body(ch), "run2:3");
        assert_eq!(h.starter.start_count(), 2);
        h.finish();
    });
}

#[test]
fn test_throttle_pauses_and_resumes() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| cfg.max_ahead = 2);
        let first = h.request(0);
        let fr = h.run(0);
        fr.emit(0);
        h.body(first);
        fr.emit(1);
        fr.emit(2);
        let p = h.proc_of(&fr);
        h.wait_for("the run to pause", || p.is_paused());
        assert_eq!(h.body(h.request(1)), "run1:1");
        assert!(p.is_paused(), "resumed by a request 2 behind next");
        assert_eq!(h.body(h.request(2)), "run1:2");
        assert!(!p.is_paused(), "not resumed by a request 1 behind next");
        assert_eq!(p.pause_count(), 1);
        fr.emit(3);
        assert!(h.end_of(1).is_none(), "run ended instead of continuing");
        h.finish();
    });
}

#[test]
fn test_throttle_follows_furthest_viewer() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| cfg.max_ahead = 2);
        let first = h.request(0);
        let fr = h.run(0);
        fr.emit(0);
        h.body(first);
        fr.emit(1);
        let far = h.request(2);
        h.wait_for("the furthest viewer to wait", || h.waiters_of(&fr) == 1);
        fr.emit(2);
        h.body(far);
        assert_eq!(h.body(h.request(0)), "run1:0");
        let p = h.proc_of(&fr);
        fr.emit(3);
        assert_eq!(p.pause_count(), 0, "paused within MaxAhead of the viewer");
        fr.emit(4);
        h.wait_for("the run to pause", || p.is_paused());
        h.finish();
    });
}

#[test]
fn test_storm() {
    for_each_storage(|storage| {
        const SEGS: i64 = 30;
        let h = Arc::new(Harness::with(storage, None, |cfg, st| {
            cfg.max_concurrent = 4;
            cfg.idle_timeout = Duration::from_millis(100);
            cfg.reap_interval = Duration::from_millis(10);
            cfg.segment_timeout = Duration::from_secs(2);
            cfg.now = Some(Arc::new(SystemTime::now));
            st.set_auto_segs(SEGS, Duration::from_millis(1));
        }));
        let mut key = test_key("storm");
        key.duration_ms = (SEGS as u64) * key.segment_ms;
        let idle_limit = Duration::from_millis(110);

        let stop_monitor = Arc::new(AtomicBool::new(false));
        let violations: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let monitor = {
            let h = h.clone();
            let stop = stop_monitor.clone();
            let violations = violations.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let states = h.m.test_run_states();
                    let now = SystemTime::now();
                    for r in &states {
                        if !r.stopping
                            && r.waiters == 0
                            && now
                                .duration_since(r.last_used)
                                .is_ok_and(|d| d > idle_limit)
                        {
                            violations.lock().unwrap().push(format!(
                                "run {} idle {:?} with no waiter",
                                r.id,
                                now.duration_since(r.last_used)
                            ));
                        }
                    }
                    if states.len() > 4 {
                        violations
                            .lock()
                            .unwrap()
                            .push(format!("{} runs alive, cap 4", states.len()));
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let errs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let counts: Arc<Mutex<(i64, i64, i64, i64)>> = Arc::new(Mutex::new((0, 0, 0, 0)));
        let mut threads = Vec::new();
        for id in 0..20i64 {
            let h = h.clone();
            let key = key.clone();
            let errs = errs.clone();
            let counts = counts.clone();
            threads.push(std::thread::spawn(move || {
                let mut rng = id as u64 + 1;
                let mut k = (lcg(&mut rng) % SEGS as u64) as i64;
                while std::time::Instant::now() < deadline {
                    let (mut ctx, mut cancel) =
                        Context::background().with_timeout(Duration::from_secs(5));
                    match lcg(&mut rng) % 4 {
                        0 => k = (lcg(&mut rng) % SEGS as u64) as i64,
                        1 | 2 => k = (k + 1) % SEGS,
                        _ => {
                            cancel.cancel();
                            let d = Duration::from_millis((lcg(&mut rng) % 20) + 1);
                            let (c, f) = Context::background().with_timeout(d);
                            ctx = c;
                            cancel = f;
                        }
                    }
                    let res = h.m.segment(&ctx, key.clone(), h.simple_opener(), k);
                    cancel.cancel();
                    match res {
                        Ok(mut seg) => {
                            let mut b = Vec::new();
                            let _ = seg.read_to_end(&mut b);
                            seg.close();
                            counts.lock().unwrap().0 += 1;
                        }
                        Err(e) if e.is(&ERR_BUSY) => counts.lock().unwrap().1 += 1,
                        Err(e) if e.is(&ERR_TIMEOUT) => counts.lock().unwrap().2 += 1,
                        Err(e)
                            if e.is(&crate::error::CONTEXT_CANCELED)
                                || e.is(&crate::error::DEADLINE_EXCEEDED) =>
                        {
                            counts.lock().unwrap().3 += 1
                        }
                        Err(e) => {
                            errs.lock().unwrap().push(format!(
                                "viewer {} segment {}: {}",
                                id,
                                k,
                                e.message()
                            ));
                            return;
                        }
                    }
                }
            }));
        }
        for t in threads {
            t.join().unwrap();
        }
        stop_monitor.store(true, Ordering::SeqCst);
        monitor.join().unwrap();
        assert!(
            errs.lock().unwrap().is_empty(),
            "{:?}",
            errs.lock().unwrap()
        );
        assert!(
            violations.lock().unwrap().is_empty(),
            "{:?}",
            violations.lock().unwrap()
        );
        assert!(h.starter.start_count() > 0, "the storm started no run");
        let (ok, busy, timeout, cancelled) = *counts.lock().unwrap();
        eprintln!(
            "storm: {} starts, {} ok, {} busy, {} timeout, {} cancelled",
            h.starter.start_count(),
            ok,
            busy,
            timeout,
            cancelled
        );
        h.finish();
    });
}

fn lcg(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state >> 33
}

#[test]
fn test_encoder_fixed_per_stream() {
    let on = Arc::new(AtomicBool::new(true));
    let h = Harness::with("memory", None, |cfg, _| {
        let on = on.clone();
        cfg.policy = Some(Arc::new(move |_| {
            if on.load(Ordering::SeqCst) {
                policy::Decision {
                    profile: vt_profile(),
                    reason: policy::REASON_HARDWARE.into(),
                    tone_map: String::new(),
                }
            } else {
                policy::Decision {
                    reason: policy::REASON_OFF.into(),
                    ..Default::default()
                }
            }
        }));
    });
    h.request_key(test_key("A"), 0);
    h.wait_runs(1);
    on.store(false, Ordering::SeqCst);
    h.request_key(test_key("A"), 9);
    h.wait_runs(2);
    h.request_key(test_key("B"), 0);
    h.wait_runs(3);
    let got: Vec<String> = h.start_events().iter().map(|e| e.encoder.clone()).collect();
    assert_eq!(got, vec!["videotoolbox", "videotoolbox", ""]);
    h.finish();
}

fn vt_profile() -> ffargs::Profile {
    ffargs::Profile {
        backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
        ..Default::default()
    }
}

#[test]
fn test_hash_encoder() {
    let a = test_key("A");
    let mut b = a.clone();
    b.encoder = vt_profile();
    assert_ne!(a.hash(), b.hash());
    let mut c = a.clone();
    c.intent = "bulk".into();
    assert_eq!(a.hash(), c.hash());
}

#[test]
fn test_hardware_run_stops_instead_of_pausing() {
    let h = Harness::with("memory", None, |cfg, _| {
        cfg.max_ahead = 2;
        cfg.policy = Some(Arc::new(|_| policy::Decision {
            profile: vt_profile(),
            reason: policy::REASON_HARDWARE.into(),
            tone_map: String::new(),
        }));
    });
    let ch = h.request_key(test_key("A"), 0);
    let fr = h.run(0);
    for k in 0..4 {
        fr.emit(k);
    }
    h.seg(&ch);
    h.wait_for("run to stop", || {
        h.proc_of(&fr).stops.load(Ordering::SeqCst) > 0
    });
    assert_eq!(h.proc_of(&fr).pause_count(), 0, "hardware run was paused");
    h.finish();
}

#[test]
fn test_policy_input() {
    let seen: Arc<Mutex<Vec<policy::Input>>> = Arc::new(Mutex::new(Vec::new()));
    let h = Harness::with("memory", None, |cfg, _| {
        cfg.policy_base = Some(Arc::new(|| policy::Input {
            mode: "smart".into(),
            max_sessions: 1,
            ..Default::default()
        }));
        let seen = seen.clone();
        cfg.policy = Some(Arc::new(move |input: &policy::Input| {
            seen.lock().unwrap().push(input.clone());
            if input.max_sessions > 0 && input.hw_in_use >= input.max_sessions {
                return policy::Decision {
                    reason: policy::REASON_MAX_SESSIONS.into(),
                    ..Default::default()
                };
            }
            policy::Decision {
                profile: vt_profile(),
                reason: policy::REASON_HARDWARE.into(),
                tone_map: String::new(),
            }
        }));
    });
    let mut kb = test_key("B");
    kb.intent = "bulk".into();
    h.request_key(test_key("A"), 0);
    h.wait_runs(1);
    h.request_key(kb, 0);
    h.wait_runs(2);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].hw_in_use, 0);
    assert_eq!(seen[1].hw_in_use, 1);
    assert_eq!(seen[1].intent, "bulk");
    assert_eq!(seen[0].mode, "smart");
    drop(seen);
    let ev = h.start_events();
    assert_eq!(ev[0].encoder_why, policy::REASON_HARDWARE);
    assert_eq!(ev[1].encoder_why, policy::REASON_MAX_SESSIONS);
    assert_eq!(ev[1].encoder, "");
    h.finish();
}

#[test]
fn test_segment_upload_stopping_run_mpegts() {
    for_each_storage(|storage| {
        let h = Harness::new(storage, None);
        let (ctx, cancel) = Context::background().with_cancel();
        let first = h.request_ctx(ctx, h.key.clone(), 0);
        let fr = h.run(0);
        h.wait_for("the request to wait on the run", || h.waiters_of(&fr) == 1);
        cancel.cancel();
        h.want_err(first, &crate::error::CONTEXT_CANCELED);

        let (ctx2, cancel2) = Context::background().with_cancel();
        let far = h.request_ctx(ctx2, h.key.clone(), 50);
        h.wait_for("the abandoned run to stop", || {
            h.proc_of(&fr).stops.load(Ordering::SeqCst) > 0
        });
        let mut body = std::io::Cursor::new(b"run1:0".to_vec());
        assert_ne!(
            fr.direct_upload("seg-0.ts", &mut body),
            201,
            "a stopping run's MPEG-TS upload was accepted"
        );
        assert!(!h.cache.has(&h.key.hash(), 0));
        cancel2.cancel();
        h.want_err(far, &crate::error::CONTEXT_CANCELED);
        h.finish();
    });
}

#[test]
fn test_init_restart() {
    for_each_storage(|storage| {
        let inits = FakeInits::new();
        let a = new_init_harness(storage, 0, Some(inits.clone()), "v1", |_, _| {});
        let init = a.init_request();
        let fr = a.run(0);
        let seg = a.request(0);
        a.seg_waiter(&fr);
        assert_eq!(fr.upload_init("init-A"), 201);
        a.want_init(init, "init-A");
        assert_eq!(fr.emit_m4s(0), 201);
        assert_eq!(a.body(seg), "run1:0");

        let b = new_init_harness(storage, 0, Some(inits.clone()), "v1", |_, _| {});
        b.want_init(b.init_request(), "init-A");
        assert_eq!(b.starter.start_count(), 0);
        assert_eq!(b.reg.count(), 0);
        a.finish();
        b.finish();
    });
}

#[test]
fn test_init_nil_store() {
    for_each_storage(|storage| {
        let h = new_init_harness(storage, 0, None, "", |_, _| {});
        let ch = h.init_request();
        let fr = h.run(0);
        fr.upload_init("init-M");
        h.want_init(ch, "init-M");
        h.want_init(h.init_request(), "init-M");
        assert_eq!(h.starter.start_count(), 1);

        let b = new_init_harness(storage, 0, None, "", |_, _| {});
        let ch = b.init_request();
        b.run(0).upload_init("init-M");
        b.want_init(ch, "init-M");
        assert_eq!(b.starter.start_count(), 1);
        h.finish();
        b.finish();
    });
}

#[test]
fn test_init_mismatch() {
    for_each_storage(|storage| {
        // A different init.
        {
            let inits = FakeInits::new();
            let h = new_init_harness(storage, 0, Some(inits.clone()), "v1", |_, _| {});
            let ch = h.init_request();
            let fr = h.run(0);
            let first = h.request(0);
            h.seg_waiter(&fr);
            fr.upload_init("init-X");
            h.want_init(ch, "init-X");
            assert_eq!(fr.emit_m4s(0), 201);
            h.body(first);

            let seg = h.request(8);
            h.wait_runs(2);
            let seeker = h.reg.get(1);
            assert_eq!(seeker.upload_init("init-Y"), 409);
            let e = h.wait_end_id(2);
            assert_eq!(e.reason, "error");
            assert!(e.err.as_ref().unwrap().is(&initcache::ERR_MISMATCH));
            h.want_err(seg, &ERR_ENCODER);
            assert_eq!(inits.all(), vec![b"init-X".to_vec()]);
            let st = seeker.emit_m4s(8);
            assert!(st == 409 || st == 404, "segment after mismatch: {st}");
            assert!(!h.cache.has(&h.key.hash(), 8));
            h.finish();
        }
        // A segment before the init.
        {
            let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |_, _| {});
            let seg = h.request(0);
            let fr = h.run(0);
            assert_eq!(fr.emit_m4s(0), 409);
            let e = h.wait_end_id(1);
            assert_eq!(e.reason, "error");
            assert!(e.err.as_ref().unwrap().is(&initcache::ERR_MISMATCH));
            h.want_err(seg, &ERR_ENCODER);
            assert!(!h.cache.has(&h.key.hash(), 0));
            h.finish();
        }
        // A segment that arrives while the init is being read.
        {
            let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |_, _| {});
            let seg = h.request(0);
            let fr = h.run(0);
            let data: Arc<(Mutex<Vec<u8>>, Condvar)> =
                Arc::new((Mutex::new(Vec::new()), Condvar::new()));
            let closed = Arc::new(Mutex::new(false));
            let reader = BlockingReader {
                data: data.clone(),
                closed: closed.clone(),
            };
            let (itx, irx) = std::sync::mpsc::channel();
            let ifr = fr.clone();
            std::thread::spawn(move || {
                let mut reader = reader;
                let _ = itx.send(ifr.upload("init.mp4", &mut reader));
            });
            h.wait_for("the init upload to start", || {
                h.m.test_init_fin_active(&fr.token())
            });
            let (stx, srx) = std::sync::mpsc::channel();
            let sfr = fr.clone();
            std::thread::spawn(move || {
                let _ = stx.send(sfr.emit_m4s(0));
            });
            assert!(
                srx.recv_timeout(Duration::from_millis(50)).is_err(),
                "the segment was answered before the init finished"
            );
            {
                let (m, cv) = &*data;
                m.lock().unwrap().extend_from_slice(b"init-bytes");
                cv.notify_all();
            }
            *closed.lock().unwrap() = true;
            let (_, cv) = &*data;
            cv.notify_all();
            assert_eq!(irx.recv_timeout(Duration::from_secs(5)).unwrap(), 201);
            assert_eq!(srx.recv_timeout(Duration::from_secs(5)).unwrap(), 201);
            assert_eq!(h.body(seg), "run1:0");
            h.finish();
        }
    });
}

#[test]
fn test_init_key_invalidation() {
    for_each_storage(|storage| {
        let inits = FakeInits::new();
        let a = new_init_harness(storage, 0, Some(inits.clone()), "v1", |_, _| {});
        let ch = a.init_request();
        a.run(0).upload_init("init-v1");
        a.want_init(ch, "init-v1");

        let same = new_init_harness(storage, 0, Some(inits.clone()), "v1", |_, _| {});
        same.want_init(same.init_request(), "init-v1");
        assert_eq!(same.starter.start_count(), 0);

        let new_version = new_init_harness(storage, 0, Some(inits.clone()), "v2", |_, _| {});
        let ch = new_version.init_request();
        new_version.run(0).upload_init("init-v2");
        new_version.want_init(ch, "init-v2");
        assert_eq!(new_version.starter.start_count(), 1);

        let new_preset = new_init_harness(storage, 0, Some(inits.clone()), "v1", |cfg, _| {
            cfg.preset = "medium".into()
        });
        let ch = new_preset.init_request();
        new_preset.run(0).upload_init("init-medium");
        new_preset.want_init(ch, "init-medium");
        assert_eq!(new_preset.starter.start_count(), 1);

        let no_version = new_init_harness(storage, 0, Some(inits.clone()), "", |_, _| {});
        let ch = no_version.init_request();
        no_version.run(0).upload_init("init-none");
        no_version.want_init(ch, "init-none");
        let same_empty = new_init_harness(storage, 0, Some(inits.clone()), "", |_, _| {});
        same_empty.want_init(same_empty.init_request(), "init-none");
        assert_eq!(same_empty.starter.start_count(), 0);

        assert_eq!(inits.all().len(), 4);
        for h in [a, same, new_version, new_preset, no_version, same_empty] {
            h.finish();
        }
    });
}

#[test]
fn test_init_pinned_outlives_segment_cache() {
    for_each_storage(|storage| {
        let inits = FakeInits::new();
        let h = new_init_harness(storage, 8, Some(inits.clone()), "v1", |_, _| {});
        let ch = h.init_request();
        let fr = h.run(0);
        let seg = h.request(0);
        h.seg_waiter(&fr);
        fr.upload_init("init-E-is-far-longer-than-the-segment-cache");
        h.want_init(ch, "init-E-is-far-longer-than-the-segment-cache");
        fr.emit_m4s(0);
        h.body(seg);
        let next = h.request(1);
        fr.emit_m4s(1);
        h.body(next);
        assert!(!h.cache.has(&h.key.hash(), 0), "segment 0 is still cached");
        assert!(h.cache.bytes() <= 8, "segment cache exceeds its cap");
        h.want_init(
            h.init_request(),
            "init-E-is-far-longer-than-the-segment-cache",
        );
        assert_eq!(h.starter.start_count(), 1);
        h.finish();
    });
}

#[test]
fn test_init_cold_run() {
    for_each_storage(|storage| {
        // Stops with reason init.
        {
            let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |_, _| {});
            let ch = h.init_request();
            let fr = h.run(0);
            fr.upload_init("init-C");
            h.want_init(ch, "init-C");
            assert_eq!(h.wait_end_id(1).reason, "init");
            assert_eq!(h.start_of(1).unwrap().start_segment, 1);
            assert_eq!(h.starter.start_count(), 1);
            h.finish();
        }
        // A stopped run stores nothing more.
        {
            let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |_, _| {});
            let ch = h.init_request();
            let fr = h.run(0);
            fr.upload_init("init-C");
            h.want_init(ch, "init-C");
            assert_eq!(h.wait_end_id(1).reason, "init");
            let mut body = std::io::Cursor::new(b"run1:0".to_vec());
            assert_ne!(fr.direct_upload("seg-0.m4s", &mut body), 201);
            assert!(!h.cache.has(&h.key.hash(), 0));
            h.finish();
        }
        // Two concurrent init requests share one run.
        {
            let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |_, _| {});
            let first = h.init_request();
            let fr = h.run(0);
            let second = h.init_request();
            h.wait_for("both init requests to wait", || h.init_waiters_of(&fr) == 2);
            fr.upload_init("init-C");
            h.want_init(first, "init-C");
            h.want_init(second, "init-C");
            assert_eq!(h.starter.start_count(), 1);
            h.finish();
        }
        // An init and a segment share one run.
        {
            let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |_, _| {});
            let ch = h.init_request();
            let fr = h.run(0);
            let seg = h.request(0);
            h.seg_waiter(&fr);
            fr.upload_init("init-C");
            h.want_init(ch, "init-C");
            assert_eq!(fr.emit_m4s(0), 201);
            assert_eq!(h.body(seg), "run1:0");
            assert!(
                h.end_of(1).is_none(),
                "run ended although a segment request used it"
            );
            assert_eq!(h.starter.start_count(), 1);
            h.finish();
        }
        // Waits on a live run at another segment.
        {
            let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |_, _| {});
            let seg = h.request(5);
            let fr = h.run(0);
            let ch = h.init_request();
            h.wait_for("the init request to wait on the run", || {
                h.init_waiters_of(&fr) == 1
            });
            assert_eq!(h.starter.start_count(), 1);
            fr.upload_init("init-5");
            h.want_init(ch, "init-5");
            fr.emit_m4s(5);
            assert_eq!(h.body(seg), "run1:5");
            assert_eq!(h.reg.count(), 1);
            h.finish();
        }
        // A seek keeps the run an init waits on.
        {
            let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |cfg, _| {
                cfg.max_concurrent = 2
            });
            let ch = h.init_request();
            let init_run = h.run(0);
            let seg = h.request(50);
            h.wait_runs(2);
            let seek_run = h.reg.get(1);
            assert_eq!(
                h.proc_of(&init_run).stops.load(Ordering::SeqCst),
                0,
                "the seek stopped the run an init waits on"
            );
            init_run.upload_init("init-S");
            h.want_init(ch, "init-S");
            assert_eq!(seek_run.upload_init("init-S"), 201);
            seek_run.emit_m4s(50);
            assert_eq!(h.body(seg), "run2:50");
            assert_eq!(h.reg.count(), 2);
            h.finish();
        }
        // The reaper leaves a run an init waits on.
        {
            let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |cfg, _| {
                cfg.idle_timeout = Duration::from_secs(60)
            });
            let ch = h.init_request();
            let fr = h.run(0);
            h.wait_for("the init request to wait", || h.init_waiters_of(&fr) == 1);
            h.clock.add(Duration::from_secs(61));
            h.m.reap();
            assert_eq!(
                h.proc_of(&fr).stops.load(Ordering::SeqCst),
                0,
                "the reaper stopped a run an init waits on"
            );
            fr.upload_init("init-R");
            h.want_init(ch, "init-R");
            h.finish();
        }
    });
}

#[test]
fn test_init_store_failure() {
    for_each_storage(|storage| {
        let inits = FakeInits::new();
        inits.fail_pins(Error::new("database gone"));
        let h = new_init_harness(storage, 0, Some(inits.clone()), "v1", |_, _| {});
        let ch = h.init_request();
        let fr = h.run(0);
        assert_eq!(fr.upload_init("init-P"), 201);
        h.want_init(ch, "init-P");
        assert_eq!(h.wait_end_id(1).reason, "init");
        h.finish();
    });
}

#[test]
fn test_upload_names_fmp4() {
    for_each_storage(|storage| {
        let inits = FakeInits::new();
        let h = new_init_harness(storage, 0, Some(inits.clone()), "v1", |_, _| {});
        let ch = h.init_request();
        let fr = h.run(0);
        let seg = h.request(0);
        h.seg_waiter(&fr);
        assert_eq!(fr.upload_init("init-N"), 201);
        h.want_init(ch, "init-N");
        for name in [
            "seg-0.ts",
            "seg-01.m4s",
            "seg--1.m4s",
            "seg-+1.m4s",
            "seg-100.m4s",
            "seg-.m4s",
            "seg-0.m4s.m4s",
            "seg-0.M4S",
            "seg-0",
            "other.m4s",
            "init.MP4",
            "init.mp4.bak",
            "init-0.mp4",
        ] {
            let mut body = std::io::Cursor::new(b"x".to_vec());
            assert_eq!(fr.upload(name, &mut body), 400, "upload {name}");
        }
        assert_eq!(h.cache.bytes(), 0);
        let big = "x".repeat((1 << 20) + 1);
        let mut body = std::io::Cursor::new(big.clone().into_bytes());
        assert_eq!(fr.upload("init.mp4", &mut body), 413);
        assert_eq!(inits.all(), vec![b"init-N".to_vec()]);
        assert_eq!(fr.emit_m4s(0), 201);
        assert_eq!(h.body(seg), "run1:0");

        let ts = Harness::new(storage, None);
        let ts_ch = ts.request(0);
        let ts_run = ts.run(0);
        let mut body = std::io::Cursor::new(b"init".to_vec());
        assert_eq!(ts_run.upload("init.mp4", &mut body), 400);
        let mut body = std::io::Cursor::new(b"x".to_vec());
        assert_eq!(ts_run.upload("seg-0.m4s", &mut body), 400);
        ts_run.emit(0);
        ts.body(ts_ch);
        h.finish();
        ts.finish();
    });
}

#[test]
fn test_init_refuses_ts() {
    let h = Harness::new("memory", None);
    let err =
        h.m.init(&Context::background(), h.key.clone(), h.simple_opener())
            .err()
            .unwrap();
    assert!(!err.is(&ERR_ENCODER));
    assert!(err.message().contains("fMP4"));
}

#[test]
fn test_init_timeout_and_cancel() {
    for_each_storage(|storage| {
        let h = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |cfg, _| {
            cfg.segment_timeout = Duration::from_millis(50)
        });
        h.want_init_err(h.init_request(), &ERR_TIMEOUT);
        let fr = h.run(0);
        assert_eq!(h.proc_of(&fr).stops.load(Ordering::SeqCst), 0);
        let ch = h.init_request();
        fr.upload_init("init-T");
        h.want_init(ch, "init-T");

        let c = new_init_harness(storage, 0, Some(FakeInits::new()), "v1", |cfg, _| {
            cfg.segment_timeout = Duration::from_secs(10)
        });
        let (ctx, cancel) = Context::background().with_cancel();
        let (tx, rx) = std::sync::mpsc::channel();
        let m = c.m.clone();
        let key = c.key.clone();
        let opener = c.simple_opener();
        std::thread::spawn(move || {
            let _ = tx.send(m.init(&ctx, key, opener));
        });
        c.run(0);
        cancel.cancel();
        c.want_init_err(rx, &crate::error::CONTEXT_CANCELED);
        assert_eq!(c.proc_of(&c.reg.get(0)).stops.load(Ordering::SeqCst), 0);
        h.finish();
        c.finish();
    });
}

#[test]
fn test_init_after_close() {
    let h = new_init_harness("memory", 0, Some(FakeInits::new()), "v1", |_, _| {});
    let (ctx, _cancel) = Context::background().with_timeout(Duration::from_secs(5));
    h.m.close(&ctx).unwrap();
    h.want_init_err(h.init_request(), &ERR_CLOSED);
    let err =
        h.m.init(&Context::background(), h.key.clone(), h.simple_opener())
            .err()
            .unwrap();
    assert!(err.is(&ERR_CLOSED));
    h.finish();
}

#[test]
fn test_hardware_failure_before_first_segment_restarts_in_software() {
    let h = Harness::with("memory", None, |cfg, _| {
        cfg.policy = Some(Arc::new(|_| policy::Decision {
            profile: vt_profile(),
            reason: policy::REASON_HARDWARE.into(),
            tone_map: String::new(),
        }));
    });
    let ch = h.request_key(test_key("A"), 0);
    h.proc_of(&h.run(0)).finish(
        Some(Error::new("exit status 187")),
        "Error encoding frame: -17691",
    );
    h.run(1).emit(0);
    assert_eq!(h.body(ch), "run2:0");
    let starts = h.start_events();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0].encoder, "videotoolbox");
    assert_eq!(starts[1].encoder, "");
    assert_eq!(starts[1].encoder_why, policy::REASON_HARDWARE_FAILED);
    h.finish();
}

#[test]
fn test_hardware_failure_after_served_segment_is_an_error() {
    let h = Harness::with("memory", None, |cfg, _| {
        cfg.policy = Some(Arc::new(|_| policy::Decision {
            profile: vt_profile(),
            reason: policy::REASON_HARDWARE.into(),
            tone_map: String::new(),
        }));
    });
    let first = h.request_key(test_key("A"), 0);
    let fr = h.run(0);
    fr.emit(0);
    h.body(first);
    let next = h.request_key(test_key("A"), 1);
    h.wait_for("request 1 to wait on the run", || h.waiters_of(&fr) == 1);
    h.proc_of(&fr)
        .finish(Some(Error::new("exit status 187")), "Error encoding frame");
    h.want_err(next, &ERR_ENCODER);
    assert_eq!(h.start_events().len(), 1, "a software run was started");
    h.finish();
}

#[test]
fn test_repeated_hardware_failures_degrade_backend() {
    let h = Harness::with("memory", None, |cfg, _| {
        cfg.policy_base = Some(Arc::new(|| policy::Input {
            mode: "videotoolbox".into(),
            ..Default::default()
        }));
        cfg.policy = Some(Arc::new(|input: &policy::Input| {
            if input.degraded.contains("videotoolbox") {
                return policy::Decision {
                    reason: policy::REASON_DEGRADED.into(),
                    ..Default::default()
                };
            }
            policy::Decision {
                profile: vt_profile(),
                reason: policy::REASON_HARDWARE.into(),
                tone_map: String::new(),
            }
        }));
    });
    for (i, id) in ["A", "B", "C"].iter().enumerate() {
        let ch = h.request_key(test_key(id), 0);
        h.proc_of(&h.run(2 * i))
            .finish(Some(Error::new("exit status 187")), "boom");
        h.run(2 * i + 1).emit(0);
        h.body(ch);
    }
    h.request_key(test_key("D"), 0);
    h.wait_runs(7);
    let starts = h.start_events();
    let last = starts.last().unwrap();
    assert_eq!(last.encoder, "");
    assert_eq!(last.encoder_why, policy::REASON_DEGRADED);
    h.finish();
}

#[test]
fn test_hevc_has_no_software_restart() {
    let h = Harness::with("memory", None, |cfg, _| {
        cfg.policy = Some(Arc::new(|_| policy::Decision {
            profile: vt_profile(),
            reason: policy::REASON_HARDWARE.into(),
            tone_map: String::new(),
        }));
    });
    let mut k = test_key("H");
    k.spec.video_codec = "hevc".into();
    k.fmp4 = true;
    let ch = h.request_key(k, 0);
    h.proc_of(&h.run(0))
        .finish(Some(Error::new("exit status 187")), "boom");
    h.want_err(ch, &ERR_ENCODER);
    assert_eq!(h.start_events().len(), 1);
    h.finish();
}

#[test]
fn test_hevc_without_hardware_is_refused() {
    let h = Harness::with("memory", None, |cfg, _| {
        cfg.policy = Some(Arc::new(|_| policy::Decision {
            reason: policy::REASON_CODEC_UNAVAILABLE.into(),
            ..Default::default()
        }));
    });
    let mut k = test_key("H");
    k.spec.video_codec = "hevc".into();
    k.fmp4 = true;
    h.want_err(h.request_key(k.clone(), 0), &ERR_CODEC_UNAVAILABLE);
    let err =
        h.m.init(
            &Context::background(),
            k,
            Arc::new(|_| Err(Error::new("no source"))),
        )
        .err()
        .unwrap();
    assert!(err.is(&ERR_CODEC_UNAVAILABLE), "{}", err.message());
    h.finish();
}

#[test]
fn test_hdr_needs_a_tone_map() {
    let h = Harness::with("memory", None, |cfg, _| {
        cfg.policy = Some(Arc::new(|_| policy::Decision {
            reason: policy::REASON_HDR.into(),
            ..Default::default()
        }));
    });
    let mut k = test_key("HDR");
    k.hdr = true;
    h.want_err(h.request_key(k, 0), &ERR_HDR_UNAVAILABLE);

    let h2 = Harness::with("memory", None, |cfg, _| {
        cfg.policy = Some(Arc::new(|_| policy::Decision {
            reason: policy::REASON_HARDWARE.into(),
            tone_map: ffargs::TONE_MAP_ZSCALE.into(),
            ..Default::default()
        }));
    });
    let mut k2 = test_key("HDR2");
    k2.hdr = true;
    let pinned = h2.m.test_pin(k2.clone()).unwrap();
    assert_eq!(pinned.tone_map, ffargs::TONE_MAP_ZSCALE);
    assert_ne!(k2.hash(), test_key("HDR2").hash());
    h.finish();
    h2.finish();
}

fn real_ffmpeg() -> Option<(String, String)> {
    let ffmpeg = which("ffmpeg")?;
    let ffprobe = which("ffprobe").expect("ffmpeg is installed but ffprobe is not");
    Some((ffmpeg, ffprobe))
}

fn which(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    None
}

fn make_source(ffmpeg: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("src.mp4");
    let out = std::process::Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "12",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "25",
            "-keyint_min",
            "25",
            "-sc_threshold",
            "0",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
        ])
        .arg(&path)
        .output()
        .expect("run ffmpeg");
    assert!(
        out.status.success(),
        "make source: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read(path).unwrap()
}

fn first_video_packet(ffprobe: &str, seg: &[u8]) -> (f64, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("seg.ts");
    std::fs::write(&path, seg).unwrap();
    let out = std::process::Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pts_time,flags",
            "-of",
            "csv=p=0",
        ])
        .arg(&path)
        .output()
        .expect("run ffprobe");
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.trim().lines().next().unwrap_or("");
    let (pts, flags) = line.split_once(',').unwrap_or_else(|| {
        panic!("ffprobe line {:?}", line);
    });
    (
        pts.parse().unwrap_or_else(|_| panic!("pts {:?}", pts)),
        flags.into(),
    )
}

#[test]
fn test_real_ffmpeg_segments_splice() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some((ffmpeg, ffprobe)) = real_ffmpeg() else {
        return;
    };
    let data = make_source(&ffmpeg);
    for_each_storage(|storage| {
        let srv = Arc::new(loopback::Server::new().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(
            store::Cache::new(store::Config {
                storage: storage.into(),
                work_dir: dir.path().join("work"),
                ..Default::default()
            })
            .unwrap(),
        );
        let events: Arc<Mutex<Vec<Event>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let m = Manager::new(Config {
            ffmpeg: ffmpeg.clone(),
            cache: Some(cache),
            preset: "ultrafast".into(),
            loopback: Some(srv.clone()),
            logger: Some(Logger::new(Arc::new(|_, _| {}))),
            on_event: Some(Arc::new(move |e: &Event| {
                sink.lock().unwrap().push(e.clone())
            })),
            ..Default::default()
        })
        .unwrap();
        let data = data.clone();
        let open: Opener = Arc::new(move |_ctx| {
            Ok((
                Arc::new(MemFile(data.clone())) as Arc<dyn source::File>,
                Time::zero(),
                Box::new(|| {}) as Box<dyn FnOnce() + Send>,
            ))
        });
        let key = StreamKey {
            id: "real-1".into(),
            version: "v1".into(),
            spec: Spec {
                video_codec: "h264".into(),
                ..Default::default()
            },
            video_pos: 0,
            audio_pos: 1,
            burn_pos: -1,
            src_width: 320,
            src_height: 180,
            segment_ms: 4000,
            duration_ms: 12_000,
            ..Default::default()
        };
        for k in 0..key.segments() {
            let mut seg = m
                .segment(&Context::background(), key.clone(), open.clone(), k)
                .unwrap();
            let mut b = Vec::new();
            seg.read_to_end(&mut b).unwrap();
            seg.close();
            let (pts, flags) = first_video_packet(&ffprobe, &b);
            let want = 10.0 + 4.0 * k as f64;
            assert!(
                (pts - want).abs() <= 0.001 && flags.starts_with('K'),
                "segment {k} from run at 0: first packet {pts} flags {flags:?}, want keyframe at {want}"
            );
        }
        let mut seek = key.clone();
        seek.id = "real-2".into();
        let mut seg = m
            .segment(&Context::background(), seek, open.clone(), 2)
            .unwrap();
        let mut b = Vec::new();
        seg.read_to_end(&mut b).unwrap();
        seg.close();
        let (pts, flags) = first_video_packet(&ffprobe, &b);
        assert!(
            (pts - 18.0).abs() <= 0.001 && flags.starts_with('K'),
            "seek segment 2: first packet {pts} flags {flags:?}, want keyframe at 18"
        );
        let (ctx, _cancel) = Context::background().with_timeout(Duration::from_secs(10));
        m.close(&ctx).unwrap();
        let events = events.lock().unwrap();
        let starts = events.iter().filter(|e| e.kind == "start").count();
        let ends: Vec<&Event> = events.iter().filter(|e| e.kind == "end").collect();
        assert_eq!(starts, 2, "start events");
        assert_eq!(ends.len(), 2, "end events");
        for e in ends {
            assert!(
                e.reason == "finished" || e.reason == "closed",
                "run {} ended with {:?}",
                e.run_id,
                e.reason
            );
        }
    });
}

// ---- A signal that lands between the state check and the wait registration ----
//
// Go snapshots `r.s.changed` under the manager mutex that the state change also
// holds, so a change and its wakeup cannot be split. This port reads a
// generation instead, and the snapshot has to come *before* the state check: a
// signal in the gap is otherwise already included in the snapshot, nothing
// signals again, and the waiter sleeps out its deadline with the answer
// published.
//
// These tests fire the signal in exactly that window through the test-only hook
// (`WaitPoint`), so the verdict is the return value — the old ordering returns
// the deadline's timeout/`false`, the fixed one returns the published answer —
// and no assertion depends on how the scheduler times the threads.

fn end_every_run(m: &Arc<Manager>, reason: &str, next: i64) {
    for state in m.test_run_states() {
        m.test_end_run(&state.token, reason, next);
    }
}

#[test]
fn await_segment_keeps_a_signal_that_lands_before_its_registration() {
    for_each_storage(|storage| {
        let h = Harness::with(storage, None, |cfg, _| {
            cfg.segment_timeout = Duration::from_secs(2)
        });
        // A request starts a run that never uploads, and parks on it.
        let parked = h.request(0);
        h.run(0);
        // Arm the window, then wait for the same segment from this thread:
        // planning reuses the parked run, so `await_segment` runs here.
        wait_hooks::arm(WaitPoint::Segment, {
            let m = h.m.clone();
            move || end_every_run(&m, REASON_FINISHED, 0)
        });
        let got =
            h.m.segment(&Context::background(), h.key.clone(), h.simple_opener(), 0)
                .err()
                .unwrap();
        assert!(
            got.is(&ERR_PAST_END),
            "the wait parked after the run ended and missed the wakeup: {got}"
        );
        drop(parked);
        h.finish();
    });
}

#[test]
fn await_init_keeps_a_signal_that_lands_before_its_registration() {
    let h = new_init_harness("memory", 0, Some(FakeInits::new()), "v1", |cfg, _| {
        cfg.segment_timeout = Duration::from_secs(2)
    });
    wait_hooks::arm(WaitPoint::Init, {
        let m = h.m.clone();
        move || end_every_run(&m, REASON_CLOSED, 0)
    });
    let err =
        h.m.init(&Context::background(), h.key.clone(), h.simple_opener())
            .err()
            .unwrap();
    assert!(
        err.is(&ERR_CLOSED),
        "the init wait parked after the run ended and missed the wakeup: {err}"
    );
    h.finish();
}

#[test]
fn await_final_upload_keeps_a_signal_that_lands_before_its_registration() {
    let h = Harness::new("memory", None);
    let parked = h.request(0);
    let token = h.run(0).token();
    let segs = h.key.segments();
    // The harness's exit grace is 50 ms, so a lost wakeup reports `false` rather
    // than blocking the test.
    wait_hooks::arm(WaitPoint::FinalUpload, {
        let m = h.m.clone();
        let token = token.clone();
        move || m.test_end_run(&token, REASON_FINISHED, segs)
    });
    let settled = h.m.test_await_final_upload(&token);
    assert!(
        settled,
        "the final-upload wait ran out exit_grace after the last segment was published"
    );
    drop(parked);
    h.finish();
}

#[test]
fn on_event_may_call_running() {
    // Go's Config.OnEvent contract: "It runs with the Manager's lock released,
    // so it may call Running, but it must not call Segment or Close." A handler
    // that reads `running()` from inside the callback must therefore not block.
    //
    // The read happens on a helper thread with a timeout, so a regression (the
    // callback under the state lock) reports a failure after a second instead of
    // hanging the test binary on the thread that holds the lock.
    let slot: Arc<std::sync::OnceLock<std::sync::Weak<Manager>>> =
        Arc::new(std::sync::OnceLock::new());
    let results: Arc<Mutex<Vec<(String, Option<i64>)>>> = Arc::new(Mutex::new(Vec::new()));
    let h = Harness::with("memory", None, |cfg, _| {
        let slot = slot.clone();
        let results = results.clone();
        cfg.on_event = Some(Arc::new(move |event: &Event| {
            let manager = slot.get().and_then(|weak| weak.upgrade());
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(manager.map(|manager| manager.running()));
            });
            let running = rx.recv_timeout(Duration::from_secs(1)).ok().flatten();
            results.lock().unwrap().push((event.kind.clone(), running));
        }));
    });
    slot.set(Arc::downgrade(&h.m)).ok();

    let first = h.request(0);
    h.run(0).emit(0);
    assert_eq!(h.body(first), "run1:0");
    h.finish();

    let results = results.lock().unwrap().clone();
    let start = results
        .iter()
        .find(|(kind, _)| kind == "start")
        .cloned()
        .expect("no start event was delivered");
    assert_eq!(
        start.1,
        Some(1),
        "the callback could not read `running` while delivering: {results:?}"
    );
    assert!(
        results.iter().all(|(_, running)| running.is_some()),
        "a delivery held the state lock: {results:?}"
    );
}

/// V-R2: a launch (source open, ffmpeg start) that panics undoes its
/// reservation. A request that joined it returns at once with an encoder
/// error, the same file can be started again, and another file transcodes.
#[test]
fn a_panic_in_one_launch_leaves_the_manager_working() {
    let h = Harness::new("memory", None);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let entered_tx = Mutex::new(entered_tx);
    let go_rx = Mutex::new(go_rx);
    launch_hooks::arm("vr2-panic", move || {
        entered_tx.lock().unwrap().send(()).unwrap();
        go_rx.lock().unwrap().recv().unwrap();
        panic!("injected launch panic");
    });
    let m = h.m.clone();
    let opener = h.simple_opener();
    let launcher = std::thread::spawn(move || {
        m.segment(&Context::background(), test_key("vr2-panic"), opener, 0)
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    // Joins the reserved run (single flight) instead of launching its own.
    let joined = h.request_key(test_key("vr2-panic"), 0);
    h.wait_for("the second request to join the launching run", || {
        h.m.test_run_states()
            .first()
            .is_some_and(|r| r.waiters == 2)
    });
    go_tx.send(()).unwrap();
    assert!(launcher.join().is_err(), "the launch did not panic");
    launch_hooks::disarm("vr2-panic");
    h.want_err(joined, &ERR_ENCODER);
    assert_eq!(h.m.running(), 0, "the panicked reservation stayed");
    assert_eq!(h.reg.count(), 0, "a panicked launch registered");

    let other = h.request_key(test_key("vr2-other"), 0);
    h.run(0).emit(0);
    assert_eq!(h.body(other), "run1:0");
    let again = h.request_key(test_key("vr2-panic"), 0);
    h.run(1).emit(0);
    assert_eq!(h.body(again), "run2:0");
    h.finish();
}

/// V-R2: while one file's launch is slow (a source on a slow mount), another
/// file starts and serves; a second request for the slow file joins its run
/// instead of starting a second ffmpeg.
#[test]
fn a_slow_launch_does_not_block_another_file() {
    let h = Harness::new("memory", None);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let entered_tx = Mutex::new(entered_tx);
    let go_rx = Mutex::new(go_rx);
    launch_hooks::arm("vr2-slow", move || {
        entered_tx.lock().unwrap().send(()).unwrap();
        go_rx.lock().unwrap().recv().unwrap();
    });
    let slow = h.request_key(test_key("vr2-slow"), 0);
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let slow_joined = h.request_key(test_key("vr2-slow"), 0);

    let fast = h.request_key(test_key("vr2-fast"), 0);
    let fr = h.run(0);
    fr.emit(0);
    assert_eq!(h.body(fast), "run1:0");
    assert_eq!(h.starter.start_count(), 1, "the slow launch started early");

    go_tx.send(()).unwrap();
    launch_hooks::disarm("vr2-slow");
    let fr = h.run(1);
    h.wait_for("both slow requests to wait on one run", || {
        h.m.test_run_states()
            .iter()
            .any(|r| r.token == fr.token() && r.waiters == 2)
    });
    fr.emit(0);
    assert_eq!(h.body(slow), "run2:0");
    assert_eq!(h.body(slow_joined), "run2:0");
    assert_eq!(
        h.starter.start_count(),
        2,
        "the joined request started its own run"
    );
    h.finish();
}
