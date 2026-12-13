//! Tests for `src/library/download.rs`, included there as child module `tests`, so private items are reachable
//!
//! The worker pool runs against a small local HTTP server that serves real tar.gz chunks and fails on purpose
//! (server errors, connections dropped mid-body, stalls), so retries, live settings and pausing are tested end to end

use super::*;
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;


/// Retry delays are 1 5 10 30 60 seconds
#[test]
fn retry_delays_are_1_5_10_30_60_seconds() {
    assert_eq!(RETRY_DELAYS_SECS, [1, 5, 10, 30, 60]);
}

/// Live settings are clamped
#[test]
fn live_settings_are_clamped() {
    assert_eq!(LiveSettings::new(None, None), LiveSettings { workers: DEFAULT_WORKERS, speed_limit: 0 });
    assert_eq!(LiveSettings::new(Some(0), Some(5)).workers, 1);
    assert_eq!(LiveSettings::new(Some(1000), None).workers, WORKER_LIMIT);
}

/// Retryable statuses
#[test]
fn retryable_statuses() {
    use reqwest::StatusCode;
    for status in [StatusCode::INTERNAL_SERVER_ERROR, StatusCode::BAD_GATEWAY, StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::GATEWAY_TIMEOUT, StatusCode::REQUEST_TIMEOUT, StatusCode::TOO_MANY_REQUESTS] {
        assert!(is_retryable_status(status), "{}", status);
    }
    for status in [StatusCode::NOT_FOUND, StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN, StatusCode::BAD_REQUEST] {
        assert!(!is_retryable_status(status), "{}", status);
    }
}

/// Manifest is grouped by archive
#[test]
fn manifest_is_grouped_by_archive() {
    let manifest = "10 a.tar.gz.part001\n10 a.tar.gz.part002\n5 b.tar.gz.part001\n\n7 c.tar.gz\n";
    let groups = group_chunks(manifest).ok().unwrap();
    assert_eq!(
        groups,
        vec![
            vec!["a.tar.gz.part001".to_string(), "a.tar.gz.part002".to_string()],
            vec!["b.tar.gz.part001".to_string()],
            vec!["c.tar.gz".to_string()],
        ]
    );
    assert!(matches!(group_chunks("\n\n"), Err(JobError::Failed(_))));
}

/// Helper Method: Control channel in run state
///
/// # Returns
/// Sender and receiver
fn control_channel() -> (watch::Sender<Control>, watch::Receiver<Control>) {
    watch::channel(Control::Run)
}

/// Retries until success with the given delays
#[tokio::test]
async fn retries_until_success_with_the_given_delays() {
    let (_tx, control) = control_channel();
    let progress = ProgressState::new(0, 0);
    let attempts = AtomicUsize::new(0);
    let started = Instant::now();
    let result = with_retries("test", &[10, 20, 30], Duration::from_millis(1), &control, Some(&progress), || {
        let n = attempts.fetch_add(1, Ordering::SeqCst);
        async move { if n < 3 { Err(JobError::Retryable(format!("fail {}", n))) } else { Ok(n) } }
    })
    .await;
    assert_eq!(result.ok(), Some(3));
    assert_eq!(attempts.load(Ordering::SeqCst), 4);
    assert!(started.elapsed() >= Duration::from_millis(60), "waited {:?}", started.elapsed());
    assert_eq!(progress.retry_attempt.load(Ordering::SeqCst), 3);
}

/// Gives up after the last delay
#[tokio::test]
async fn gives_up_after_the_last_delay() {
    let (_tx, control) = control_channel();
    let attempts = AtomicUsize::new(0);
    let result: Result<(), JobError> =
        with_retries("Chunk x", &[1, 1, 1, 1, 1], Duration::from_millis(1), &control, None, || {
            attempts.fetch_add(1, Ordering::SeqCst);
            async { Err(JobError::Retryable("connection refused".into())) }
        })
        .await;
    assert_eq!(attempts.load(Ordering::SeqCst), 6, "first attempt + 5 retries");
    match result {
        Err(JobError::Failed(message)) => {
            assert!(message.contains("Chunk x") && message.contains("connection refused"), "{}", message);
            assert!(message.contains("gave up after 5 retries"), "{}", message);
        }
        other => panic!("expected Failed, got {:?}", other),
    }
}

/// Permanent errors are not retried
#[tokio::test]
async fn permanent_errors_are_not_retried() {
    let (_tx, control) = control_channel();
    let attempts = AtomicUsize::new(0);
    let result: Result<(), JobError> = with_retries("x", &[1, 1], Duration::from_millis(1), &control, None, || {
        attempts.fetch_add(1, Ordering::SeqCst);
        async { Err(JobError::Failed("disk full".into())) }
    })
    .await;
    assert!(matches!(result, Err(JobError::Failed(m)) if m == "disk full"));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

/// Pausing ends a retry pause at once
#[tokio::test]
async fn pausing_ends_a_retry_pause_at_once() {
    let (tx, control) = control_channel();
    let started = Instant::now();
    let pauser = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        tx.send(Control::Pause).unwrap();
        tx
    });
    let result: Result<(), JobError> = with_retries("x", &[60], Duration::from_secs(1), &control, None, || async {
        Err(JobError::Retryable("down".into()))
    })
    .await;
    assert!(matches!(result, Err(JobError::Interrupted)));
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    drop(pauser.await);
}

/// Interruptible stops a stalled future
#[tokio::test]
async fn interruptible_stops_a_stalled_future() {
    let (tx, control) = control_channel();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = tx.send(Control::Cancel);
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let result = interruptible(&control, std::future::pending::<()>()).await;
    assert!(matches!(result, Err(JobError::Interrupted)));
}

/// Rate limit follows the live setting
#[tokio::test]
async fn rate_limit_follows_the_live_setting() {
    let (settings_tx, settings) = watch::channel(LiveSettings { workers: 1, speed_limit: 0 });
    let (_tx, control) = control_channel();
    let limiter = RateLimiter::new(settings);

    // Unlimited: never waits
    let started = Instant::now();
    limiter.throttle(50 * 1024 * 1024, &control).await.ok().unwrap();
    assert!(started.elapsed() < Duration::from_millis(50));

    // 1 MB/s and 2 MB taken: about 2 s of debt
    settings_tx.send_replace(LiveSettings { workers: 1, speed_limit: 1024 * 1024 });
    limiter.consume(2 * 1024 * 1024).await;
    let debt = limiter.wait_time().await;
    assert!(debt > Duration::from_millis(1800) && debt <= Duration::from_secs(2), "{:?}", debt);

    // Raising the limit shortens the wait, lifting it ends it
    settings_tx.send_replace(LiveSettings { workers: 1, speed_limit: 4 * 1024 * 1024 });
    let debt = limiter.wait_time().await;
    assert!(debt < Duration::from_millis(600), "{:?}", debt);
    settings_tx.send_replace(LiveSettings { workers: 1, speed_limit: 0 });
    assert_eq!(limiter.wait_time().await, Duration::ZERO);

    // A waiting throttle notices the lift within one slice
    settings_tx.send_replace(LiveSettings { workers: 1, speed_limit: 100 * 1024 });
    let lift = {
        let tx = settings_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            tx.send_replace(LiveSettings { workers: 1, speed_limit: 0 });
        })
    };
    let started = Instant::now();
    // ~10 s at 100 KB/s
    limiter.throttle(1024 * 1024, &control).await.ok().unwrap();
    assert!(started.elapsed() < Duration::from_millis(800), "{:?}", started.elapsed());
    lift.await.unwrap();
}


/// What the test server does for a request
#[derive(Clone, Copy, Debug)]
enum Action {
    /// Answers with this status and no body
    Status(u16),
    /// Sends the headers and half the body, then closes the connection
    Drop,
    /// Sends the headers and half the body, then stays silent
    Stall,
}

/// Planned actions and request counts of the test server
#[derive(Default)]
struct ServerState {
    chunks: HashMap<String, Vec<u8>>,
    plans: Mutex<HashMap<String, VecDeque<Action>>>,
    requests: Mutex<HashMap<String, usize>>,
    active: AtomicUsize,
    max_active: AtomicUsize,
    /// Delay before each successful body, to keep workers busy
    delay_ms: AtomicU64,
}

impl ServerState {
    /// Helper Method: Requests of a chunk
    ///
    /// # Arguments
    /// * `chunk` - chunk name
    ///
    /// # Returns
    /// Number of requests
    fn requests(&self, chunk: &str) -> usize {
        *self.requests.lock().unwrap().get(chunk).unwrap_or(&0)
    }
}

/// Helper Method: Starts a test server for chunks
///
/// # Arguments
/// * `chunks` - chunk name to bytes
///
/// # Returns
/// Base URL and server state
async fn serve(chunks: HashMap<String, Vec<u8>>) -> (String, Arc<ServerState>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(ServerState { chunks, ..Default::default() });
    let server = state.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let state = server.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&request).lines().next().unwrap_or("").to_string();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let name = path.rsplit('/').next().unwrap_or("").to_string();
                *state.requests.lock().unwrap().entry(name.clone()).or_default() += 1;

                let action = state.plans.lock().unwrap().get_mut(&name).and_then(|plan| plan.pop_front());
                let Some(body) = state.chunks.get(&name).cloned() else {
                    let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
                    return;
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\ncontent-type: application/octet-stream\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let now = state.active.fetch_add(1, Ordering::SeqCst) + 1;
                state.max_active.fetch_max(now, Ordering::SeqCst);
                match action {
                    Some(Action::Status(code)) => {
                        let _ = socket
                            .write_all(format!("HTTP/1.1 {} Oops\r\ncontent-length: 0\r\nconnection: close\r\n\r\n", code).as_bytes())
                            .await;
                    }
                    Some(Action::Drop) => {
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(&body[..body.len() / 2]).await;
                        let _ = socket.shutdown().await;
                    }
                    Some(Action::Stall) => {
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(&body[..body.len() / 2]).await;
                        tokio::time::sleep(Duration::from_secs(20)).await;
                    }
                    None => {
                        let delay = state.delay_ms.load(Ordering::SeqCst);
                        if delay > 0 {
                            tokio::time::sleep(Duration::from_millis(delay)).await;
                        }
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(&body).await;
                    }
                }
                state.active.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    (url, state)
}

/// Helper Method: A tar.gz with the given files, pseudo random content, so gzip can't shrink it much
///
/// # Arguments
/// * `files` - &[(&str, usize)]
///
/// # Returns
/// Vec<u8>
fn archive(files: &[(&str, usize)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let mut seed = 0x2545F491u32;
    for (name, size) in files {
        let data: Vec<u8> = (0..*size)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, data.as_slice()).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

/// Helper Method: Splits an archive into `parts` chunks named `<base>.partNNN`.
///
/// # Arguments
/// * `base` - &str
/// * `data` - &[u8]
/// * `parts` - usize
///
/// # Returns
/// Vec<(String, Vec<u8>)>
fn split(base: &str, data: &[u8], parts: usize) -> Vec<(String, Vec<u8>)> {
    let size = data.len().div_ceil(parts);
    data.chunks(size).enumerate().map(|(i, part)| (format!("{}.part{:03}", base, i + 1), part.to_vec())).collect()
}

/// Temp folders and server of a download test
struct Fixture {
    _dir: tempdir::TempDir,
    tmp: PathBuf,
    target: PathBuf,
    url: String,
    server: Arc<ServerState>,
    groups: Vec<Vec<String>>,
    total_bytes: u64,
    settings: watch::Sender<LiveSettings>,
    control: watch::Sender<Control>,
}

mod tempdir {
    use std::path::PathBuf;
    /// Temp folder, deleted when dropped
    pub struct TempDir(pub PathBuf);
    impl TempDir {
        pub fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "fream-download-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        /// Deletes the temp folder
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// Helper Method: `archives`: (base name, files, parts). Every archive is one group
///
/// # Arguments
/// * `archives` - &[(&str, &[(&str, usize)], usize)]
/// * `workers` - usize
///
/// # Returns
/// Fixture
async fn fixture(archives: &[(&str, &[(&str, usize)], usize)], workers: usize) -> Fixture {
    let mut chunks = HashMap::new();
    let mut groups = Vec::new();
    let mut total_bytes = 0;
    for (base, files, parts) in archives {
        let data = archive(files);
        let mut group = Vec::new();
        for (name, part) in split(base, &data, *parts) {
            total_bytes += part.len() as u64;
            group.push(name.clone());
            chunks.insert(name, part);
        }
        groups.push(group);
    }
    let (url, server) = serve(chunks).await;
    let dir = tempdir::TempDir::new();
    let tmp = dir.0.join("tmp");
    let target = dir.0.join("game");
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    Fixture {
        _dir: dir,
        tmp,
        target,
        url,
        server,
        groups,
        total_bytes,
        settings: watch::Sender::new(LiveSettings { workers, speed_limit: 0 }),
        control: watch::Sender::new(Control::Run),
    }
}

impl Fixture {
    /// Helper Method: Shared download state for the test
    ///
    /// # Arguments
    /// * `client` - HTTP client
    /// * `delays` - retry delays in ms
    ///
    /// # Returns
    /// Shared state
    async fn shared(&self, client: reqwest::Client, delays: &[u64]) -> Arc<Shared> {
        let cursor = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.tmp.join("resume_cursor.txt"))
            .await
            .unwrap();
        Arc::new(Shared {
            client,
            server_url: self.url.clone(),
            game_id: "g1".into(),
            token: "t".into(),
            tmp_dir: self.tmp.clone(),
            target_dir: self.target.clone(),
            limiter: RateLimiter::new(self.settings.subscribe()),
            settings: self.settings.subscribe(),
            queue: Arc::new(tokio::sync::Mutex::new(self.groups.iter().cloned().collect())),
            cursor: Arc::new(tokio::sync::Mutex::new(cursor)),
            fetched: Mutex::new(HashSet::new()),
            progress: ProgressState::new(0, 0),
            control: self.control.subscribe(),
            retry_delays: delays.to_vec(),
            retry_unit: Duration::from_millis(1),
            source: ChunkSource::Server,
            hashes: HashMap::new(),
        })
    }

    /// Helper Method: Runs the worker pool
    ///
    /// # Arguments
    /// * `shared` - shared state
    ///
    /// # Returns
    /// Ok when done
    ///
    /// # Errors
    /// JobError of the pool
    async fn run(&self, shared: Arc<Shared>) -> Result<(), JobError> {
        run_worker_pool(shared, self.settings.subscribe(), self.control.subscribe()).await
    }

    /// Helper Method: Plans actions for a chunk
    ///
    /// # Arguments
    /// * `chunk` - chunk name
    /// * `actions` - actions in order
    fn plan(&self, chunk: &str, actions: &[Action]) {
        self.server.plans.lock().unwrap().insert(chunk.to_string(), actions.iter().copied().collect());
    }

    /// Helper Method: Every file of the archives is extracted with its full size and nothing is left in the temp directory
    ///
    /// # Arguments
    /// * `files` - &[(&str, usize)]
    /// * `shared` - &Shared
    fn assert_complete(&self, files: &[(&str, usize)], shared: &Shared) {
        for (name, size) in files {
            let meta = std::fs::metadata(self.target.join(name)).unwrap_or_else(|_| panic!("{} missing", name));
            assert_eq!(meta.len(), *size as u64, "{}", name);
        }
        let cursor = std::fs::read_to_string(self.tmp.join("resume_cursor.txt")).unwrap();
        let chunks: usize = self.groups.iter().map(|g| g.len()).sum();
        assert_eq!(cursor.lines().count(), chunks, "every chunk is in the resume cursor once");
        let cursor_bytes: u64 = storage::parse_resume_cursor(&cursor).iter().map(|(_, bytes)| bytes).sum();
        assert_eq!(cursor_bytes, self.total_bytes, "the cursor has the download size of every chunk");
        let left: Vec<_> = std::fs::read_dir(&self.tmp)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n != "resume_cursor.txt")
            .collect();
        assert!(left.is_empty(), "left in tmp: {:?}", left);
        assert_eq!(shared.progress.units_completed.load(Ordering::SeqCst), chunks);
        assert_eq!(shared.progress.total_downloaded.load(Ordering::SeqCst), self.total_bytes);
    }
}

/// Helper Method: Client with a short read timeout
///
/// # Arguments
/// * `read_timeout` - read timeout
///
/// # Returns
/// reqwest::Client
fn quick_client(read_timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder().connect_timeout(Duration::from_secs(2)).read_timeout(read_timeout).build().unwrap()
}

const FIVE: [u64; 5] = [1, 5, 10, 30, 60];

/// Transient failures are retried and the download completes
#[tokio::test]
async fn transient_failures_are_retried_and_the_download_completes() {
    let files_a: &[(&str, usize)] = &[("a/one.bin", 300_000), ("a/two.bin", 120_000)];
    let files_b: &[(&str, usize)] = &[("b.bin", 90_000)];
    let fx = fixture(&[("a.tar.gz", files_a, 3), ("b.tar.gz", files_b, 1)], 2).await;
    fx.plan("a.tar.gz.part001", &[Action::Status(503), Action::Status(503)]);
    fx.plan("a.tar.gz.part002", &[Action::Drop]);
    fx.plan("a.tar.gz.part003", &[Action::Status(502), Action::Drop, Action::Status(500)]);
    fx.plan("b.tar.gz.part001", &[Action::Drop]);

    let shared = fx.shared(quick_client(Duration::from_secs(5)), &FIVE).await;
    let result = fx.run(shared.clone()).await;
    assert!(result.is_ok(), "{:?}", result);

    assert_eq!(fx.server.requests("a.tar.gz.part001"), 3);
    assert_eq!(fx.server.requests("a.tar.gz.part002"), 2);
    assert_eq!(fx.server.requests("a.tar.gz.part003"), 4);
    assert_eq!(fx.server.requests("b.tar.gz.part001"), 2);
    // The bytes of the dropped attempts are not counted twice
    fx.assert_complete(&[files_a, files_b].concat(), &shared);
}

/// A stalled connection is retried after the read timeout
#[tokio::test]
async fn a_stalled_connection_is_retried_after_the_read_timeout() {
    let files: &[(&str, usize)] = &[("big.bin", 400_000)];
    let fx = fixture(&[("s.tar.gz", files, 2)], 1).await;
    fx.plan("s.tar.gz.part002", &[Action::Stall]);

    let shared = fx.shared(quick_client(Duration::from_millis(300)), &FIVE).await;
    let started = Instant::now();
    let result = fx.run(shared.clone()).await;
    assert!(result.is_ok(), "{:?}", result);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert_eq!(fx.server.requests("s.tar.gz.part002"), 2);
    fx.assert_complete(files, &shared);
}

/// The download fails after five retries of one chunk
#[tokio::test]
async fn the_download_fails_after_five_retries_of_one_chunk() {
    let files: &[(&str, usize)] = &[("x.bin", 50_000)];
    let fx = fixture(&[("x.tar.gz", files, 1)], 3).await;
    fx.plan("x.tar.gz.part001", &[Action::Status(503); 10]);

    let shared = fx.shared(quick_client(Duration::from_secs(5)), &FIVE).await;
    match fx.run(shared).await {
        Err(JobError::Failed(message)) => {
            assert!(message.contains("x.tar.gz.part001"), "{}", message);
            assert!(message.contains("503"), "{}", message);
            assert!(message.contains("gave up after 5 retries"), "{}", message);
        }
        other => panic!("expected Failed, got {:?}", other),
    }
    assert_eq!(fx.server.requests("x.tar.gz.part001"), 6);
}

/// A missing chunk fails at once and stops the other workers
#[tokio::test]
async fn a_missing_chunk_fails_at_once_and_stops_the_other_workers() {
    let files: &[(&str, usize)] = &[("f.bin", 50_000)];
    let fx = fixture(&[("f.tar.gz", files, 1), ("g.tar.gz", files, 1), ("h.tar.gz", files, 1)], 1).await;
    fx.plan("f.tar.gz.part001", &[Action::Status(404)]);

    let shared = fx.shared(quick_client(Duration::from_secs(5)), &FIVE).await;
    let result = fx.run(shared).await;
    assert!(matches!(&result, Err(JobError::Failed(m)) if m.contains("404")), "{:?}", result);
    assert_eq!(fx.server.requests("f.tar.gz.part001"), 1, "no retries for 404");
    assert_eq!(fx.server.requests("g.tar.gz.part001"), 0, "queue cleared after a permanent failure");
}

/// Pausing during a retry pause stops the download promptly
#[tokio::test]
async fn pausing_during_a_retry_pause_stops_the_download_promptly() {
    let files: &[(&str, usize)] = &[("p.bin", 50_000)];
    let fx = fixture(&[("p.tar.gz", files, 1)], 1).await;
    fx.plan("p.tar.gz.part001", &[Action::Status(503)]);

    // 10 s retry pause
    let shared = fx.shared(quick_client(Duration::from_secs(5)), &[10_000]).await;
    let control = fx.control.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        control.send_replace(Control::Pause);
    });
    let started = Instant::now();
    let result = fx.run(shared.clone()).await;
    assert!(matches!(result, Err(JobError::Interrupted)), "{:?}", result);
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    assert!(shared.progress.retry_in_seconds() > 0, "the retry pause was reported");
}

/// More threads start workers while running and fewer retire them
#[tokio::test]
async fn more_threads_start_workers_while_running_and_fewer_retire_them() {
    // Every archive holds its own file, as in a real game, the same path in two archives would be extracted twice
    let names: Vec<String> = (0..16).map(|i| format!("w{:02}.tar.gz", i)).collect();
    let file_names: Vec<String> = (0..16).map(|i| format!("w{:02}.bin", i)).collect();
    let file_lists: Vec<Vec<(&str, usize)>> = file_names.iter().map(|n| vec![(n.as_str(), 20_000)]).collect();
    let archives: Vec<(&str, &[(&str, usize)], usize)> =
        names.iter().zip(&file_lists).map(|(n, f)| (n.as_str(), f.as_slice(), 1)).collect();
    let files: Vec<(&str, usize)> = file_lists.concat();
    let fx = fixture(&archives, 1).await;
    fx.server.delay_ms.store(300, Ordering::SeqCst);

    let shared = fx.shared(quick_client(Duration::from_secs(5)), &FIVE).await;
    let run = {
        let shared = shared.clone();
        let settings = fx.settings.subscribe();
        let control = fx.control.subscribe();
        tokio::spawn(async move { run_worker_pool(shared, settings, control).await })
    };

    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(fx.server.max_active.load(Ordering::SeqCst), 1, "starts with one thread");

    fx.settings.send_replace(LiveSettings { workers: 4, speed_limit: 0 });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(fx.server.max_active.load(Ordering::SeqCst), 4, "four threads after the change");

    fx.settings.send_replace(LiveSettings { workers: 1, speed_limit: 0 });
    // Running chunks finish, <= 300 ms, then the surplus workers retire
    tokio::time::sleep(Duration::from_millis(450)).await;
    for _ in 0..10 {
        assert!(fx.server.active.load(Ordering::SeqCst) <= 1, "only one thread left");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let result = run.await.unwrap();
    assert!(result.is_ok(), "{:?}", result);
    fx.assert_complete(&files, &shared);
}

/// A retiring worker hands its group back without loading chunks twice
#[tokio::test]
async fn a_retiring_worker_hands_its_group_back_without_loading_chunks_twice() {
    let small: &[(&str, usize)] = &[("first.bin", 20_000)];
    let multi: &[(&str, usize)] = &[("multi/a.bin", 200_000), ("multi/b.bin", 100_000)];
    // Worker 0 takes `first`, worker 1 takes the three-part `multi`.
    let fx = fixture(&[("first.tar.gz", small, 1), ("multi.tar.gz", multi, 3)], 2).await;
    fx.server.delay_ms.store(400, Ordering::SeqCst);

    let shared = fx.shared(quick_client(Duration::from_secs(5)), &FIVE).await;
    let run = {
        let shared = shared.clone();
        let settings = fx.settings.subscribe();
        let control = fx.control.subscribe();
        tokio::spawn(async move { run_worker_pool(shared, settings, control).await })
    };
    // During multi's first chunk: back to one thread
    tokio::time::sleep(Duration::from_millis(200)).await;
    fx.settings.send_replace(LiveSettings { workers: 1, speed_limit: 0 });

    let result = run.await.unwrap();
    assert!(result.is_ok(), "{:?}", result);
    // First the data: under CPU load the pool used to end "successfully" with the handed-back group unloaded
    fx.assert_complete(&[small, multi].concat(), &shared);
    for part in ["multi.tar.gz.part001", "multi.tar.gz.part002", "multi.tar.gz.part003"] {
        assert_eq!(fx.server.requests(part), 1, "{} loaded once", part);
    }
    assert_eq!(fx.server.max_active.load(Ordering::SeqCst), 2);
}

/// The speed limit applies to a running download
#[tokio::test]
async fn the_speed_limit_applies_to_a_running_download() {
    let files: &[(&str, usize)] = &[("slow.bin", 600_000)];
    let fx = fixture(&[("slow.tar.gz", files, 1)], 1).await;
    fx.settings.send_replace(LiveSettings { workers: 1, speed_limit: 100 * 1024 });

    let shared = fx.shared(quick_client(Duration::from_secs(5)), &FIVE).await;
    let run = {
        let shared = shared.clone();
        let settings = fx.settings.subscribe();
        let control = fx.control.subscribe();
        tokio::spawn(async move { run_worker_pool(shared, settings, control).await })
    };

    tokio::time::sleep(Duration::from_millis(1000)).await;
    let after_one_second = shared.progress.total_downloaded.load(Ordering::SeqCst);
    assert!(after_one_second < 250 * 1024, "throttled to ~100 KB/s, got {} bytes", after_one_second);

    // Lifted while running: the rest arrives at once, no restart
    let lifted = Instant::now();
    fx.settings.send_replace(LiveSettings { workers: 1, speed_limit: 0 });
    let result = run.await.unwrap();
    assert!(result.is_ok(), "{:?}", result);
    assert!(lifted.elapsed() < Duration::from_millis(800), "{:?}", lifted.elapsed());
    fx.assert_complete(files, &shared);
}

/// Lowering the speed limit slows a running download
#[tokio::test]
async fn lowering_the_speed_limit_slows_a_running_download() {
    let files: &[(&str, usize)] = &[("x.bin", 800_000)];
    let fx = fixture(&[("x.tar.gz", files, 1)], 1).await;
    fx.server.delay_ms.store(100, Ordering::SeqCst);

    let shared = fx.shared(quick_client(Duration::from_secs(5)), &FIVE).await;
    // Limited before the body arrives
    fx.settings.send_replace(LiveSettings { workers: 1, speed_limit: 200 * 1024 });
    let run = {
        let shared = shared.clone();
        let settings = fx.settings.subscribe();
        let control = fx.control.subscribe();
        tokio::spawn(async move { run_worker_pool(shared, settings, control).await })
    };
    tokio::time::sleep(Duration::from_millis(600)).await;
    fx.settings.send_replace(LiveSettings { workers: 1, speed_limit: 50 * 1024 });
    let before = shared.progress.total_downloaded.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(2000)).await;
    let gained = shared.progress.total_downloaded.load(Ordering::SeqCst) - before;
    // 2 s at 50 KB/s + at most 1 s of burst + one network read over the limit, at 200 KB/s it would be > 400 KB
    assert!(gained < 230 * 1024, "~50 KB/s after lowering, got {} bytes in 2 s", gained);
    assert!(gained > 60 * 1024, "still loading, got {} bytes in 2 s", gained);

    fx.control.send_replace(Control::Cancel);
    assert!(matches!(run.await.unwrap(), Err(JobError::Interrupted)));
}


/// Helper Method: SHA-256 as hex
///
/// # Arguments
/// * `data` - bytes
///
/// # Returns
/// Hex text
fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data).iter().map(|b| format!("{:02x}", b)).collect()
}

/// Packed game folder for import tests
struct ImportFixture {
    _dir: tempdir::TempDir,
    source: PathBuf,
    tmp: PathBuf,
    target: PathBuf,
    groups: Vec<Vec<String>>,
    hashes: HashMap<String, String>,
    total_bytes: u64,
    settings: watch::Sender<LiveSettings>,
    control: watch::Sender<Control>,
}

/// Helper Method: A folder as the server stores a game: chunks + `manifest.sha256`, `<hash>  <name>` per line
///
/// # Arguments
/// * `archives` - &[(&str, &[(&str, usize)], usize)]
///
/// # Returns
/// ImportFixture
fn import_fixture(archives: &[(&str, &[(&str, usize)], usize)]) -> ImportFixture {
    let dir = tempdir::TempDir::new();
    let source = dir.0.join("stick");
    let tmp = dir.0.join("tmp");
    let target = dir.0.join("game");
    for d in [&source, &tmp, &target] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut manifest = String::new();
    let mut groups = Vec::new();
    let mut total_bytes = 0;
    for (base, files, parts) in archives {
        let data = archive(files);
        let mut group = Vec::new();
        for (name, part) in split(base, &data, *parts) {
            manifest.push_str(&format!("{}  {}\n", sha256_hex(&part), name));
            total_bytes += part.len() as u64;
            std::fs::write(source.join(&name), &part).unwrap();
            group.push(name);
        }
        groups.push(group);
    }
    std::fs::write(source.join(MANIFEST_FILE), &manifest).unwrap();
    let hashes = manifest_hashes(&manifest);
    ImportFixture {
        _dir: dir,
        source,
        tmp,
        target,
        groups,
        hashes,
        total_bytes,
        settings: watch::Sender::new(LiveSettings { workers: 2, speed_limit: 0 }),
        control: watch::Sender::new(Control::Run),
    }
}

impl ImportFixture {
    /// Helper Method: Runs an import
    ///
    /// # Arguments
    /// * `delete_after` - delete the source afterwards
    ///
    /// # Returns
    /// Result and shared state
    async fn run(&self, delete_after: bool) -> (Result<(), JobError>, Arc<Shared>) {
        let cursor = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.tmp.join("resume_cursor.txt"))
            .await
            .unwrap();
        let shared = Arc::new(Shared {
            client: quick_client(Duration::from_secs(1)),
            // Nothing may go to a server during an import
            server_url: "http://127.0.0.1:9".into(),
            game_id: "g1".into(),
            token: "t".into(),
            tmp_dir: self.tmp.clone(),
            target_dir: self.target.clone(),
            limiter: RateLimiter::new(self.settings.subscribe()),
            settings: self.settings.subscribe(),
            queue: Arc::new(tokio::sync::Mutex::new(self.groups.iter().cloned().collect())),
            cursor: Arc::new(tokio::sync::Mutex::new(cursor)),
            fetched: Mutex::new(HashSet::new()),
            progress: ProgressState::new(0, 0),
            control: self.control.subscribe(),
            retry_delays: vec![1],
            retry_unit: Duration::from_millis(1),
            source: ChunkSource::Folder { dir: self.source.clone(), delete_after },
            hashes: self.hashes.clone(),
        });
        let result = run_worker_pool(shared.clone(), self.settings.subscribe(), self.control.subscribe()).await;
        (result, shared)
    }

    /// Helper Method: Chunk files left in the source
    ///
    /// # Returns
    /// Number of files
    fn chunk_files(&self) -> usize {
        std::fs::read_dir(&self.source).unwrap().flatten().filter(|e| e.file_name() != MANIFEST_FILE).count()
    }
}

/// An import extracts and verifies the chunks and keeps them
#[tokio::test]
async fn an_import_extracts_and_verifies_the_chunks_and_keeps_them() {
    let a: &[(&str, usize)] = &[("bin/game.exe", 400_000), ("data/level.pak", 250_000)];
    let b: &[(&str, usize)] = &[("readme.txt", 3_000)];
    let fx = import_fixture(&[("chunk_0001.tar.gz", b, 1), ("chunk_0002.tar.gz", a, 4)]);
    let (result, shared) = fx.run(false).await;
    assert!(result.is_ok(), "{:?}", result);
    for (name, size) in [a, b].concat() {
        assert_eq!(std::fs::metadata(fx.target.join(name)).unwrap().len(), size as u64, "{}", name);
    }
    assert_eq!(fx.chunk_files(), 5, "chunks stay without the delete option");
    assert_eq!(shared.progress.units_completed.load(Ordering::SeqCst), 5);
    assert_eq!(shared.progress.total_downloaded.load(Ordering::SeqCst), fx.total_bytes, "read bytes are the progress");
    let cursor = std::fs::read_to_string(fx.tmp.join("resume_cursor.txt")).unwrap();
    assert_eq!(cursor.lines().count(), 5);
    let cursor_bytes: u64 = storage::parse_resume_cursor(&cursor).iter().map(|(_, bytes)| bytes).sum();
    assert_eq!(cursor_bytes, fx.total_bytes);
}

/// An import with the delete option removes each extracted chunk
#[tokio::test]
async fn an_import_with_the_delete_option_removes_each_extracted_chunk() {
    let a: &[(&str, usize)] = &[("x.bin", 300_000)];
    let b: &[(&str, usize)] = &[("y.bin", 200_000)];
    let fx = import_fixture(&[("chunk_0001.tar.gz", a, 3), ("chunk_0002.tar.gz", b, 2)]);
    let (result, _) = fx.run(true).await;
    assert!(result.is_ok(), "{:?}", result);
    assert_eq!(fx.chunk_files(), 0, "all chunks deleted");
    assert!(fx.source.join(MANIFEST_FILE).is_file(), "the manifest stays");
    assert_eq!(std::fs::metadata(fx.target.join("x.bin")).unwrap().len(), 300_000);
    assert_eq!(std::fs::metadata(fx.target.join("y.bin")).unwrap().len(), 200_000);
}

/// A damaged chunk stops the import and is not deleted
#[tokio::test]
async fn a_damaged_chunk_stops_the_import_and_is_not_deleted() {
    let a: &[(&str, usize)] = &[("x.bin", 300_000)];
    let fx = import_fixture(&[("chunk_0001.tar.gz", a, 3)]);
    // Same size, one byte changed in the last part, inside the gzip stream's data or its trailer
    let damaged = fx.source.join("chunk_0001.tar.gz.part003");
    let mut data = std::fs::read(&damaged).unwrap();
    let middle = data.len() / 2;
    data[middle] ^= 0x55;
    std::fs::write(&damaged, &data).unwrap();

    let (result, shared) = fx.run(true).await;
    match result {
        Err(JobError::Failed(message)) => assert!(
            message.contains("damaged") || message.contains("Extraction failed"),
            "{}",
            message
        ),
        other => panic!("expected Failed, got {:?}", other),
    }
    assert_eq!(fx.chunk_files(), 3, "nothing of the damaged archive is deleted");
    assert_eq!(shared.progress.units_completed.load(Ordering::SeqCst), 0);
}

/// A chunk that differs only from the manifest is reported
#[tokio::test]
async fn a_chunk_that_differs_only_from_the_manifest_is_reported() {
    // The archive itself is fine, but the manifest says otherwise, e.g. chunks of another version
    let a: &[(&str, usize)] = &[("x.bin", 50_000)];
    let mut fx = import_fixture(&[("chunk_0001.tar.gz", a, 1)]);
    fx.hashes.insert("chunk_0001.tar.gz.part001".into(), "0".repeat(64));
    let (result, _) = fx.run(true).await;
    assert!(matches!(&result, Err(JobError::Failed(m)) if m.contains("chunk_0001.tar.gz.part001") && m.contains("damaged")), "{:?}", result);
    assert_eq!(fx.chunk_files(), 1);
}

/// Missing chunks are found before an import starts
#[test]
fn missing_chunks_are_found_before_an_import_starts() {
    let a: &[(&str, usize)] = &[("x.bin", 50_000)];
    let fx = import_fixture(&[("chunk_0001.tar.gz", a, 3)]);
    std::fs::remove_file(fx.source.join("chunk_0001.tar.gz.part002")).unwrap();

    let pending: VecDeque<Vec<String>> = fx.groups.iter().cloned().collect();
    let result = check_import_folder(&fx.source, &pending, &fx.hashes);
    assert!(matches!(&result, Err(JobError::Failed(m)) if m.contains("1 chunk(s) missing") && m.contains("part002")), "{:?}", result);

    let check = check_import_source(fx.source.to_string_lossy().into_owned()).ok().unwrap();
    assert_eq!((check.chunks, check.missing), (3, 1));
    assert_eq!(check.first_missing.as_deref(), Some("chunk_0001.tar.gz.part002"));
    assert!(check_import_source(fx.target.to_string_lossy().into_owned()).is_err(), "no manifest");
}

/// Manifest hashes are read
#[test]
fn manifest_hashes_are_read() {
    let hash = "a".repeat(64);
    let manifest = format!("{}  chunk_0001.tar.gz\nno-hash-line\n{}  chunk_0002.tar.gz.part000\n", hash, hash.to_uppercase());
    let hashes = manifest_hashes(&manifest);
    assert_eq!(hashes.len(), 2);
    assert_eq!(hashes["chunk_0002.tar.gz.part000"], hash);
}

/// The resume cursor has name and download size per chunk
#[test]
fn the_resume_cursor_has_name_and_download_size_per_chunk() {
    let parsed = storage::parse_resume_cursor("chunk_0001.tar.gz 15165595\n\nchunk_0002.tar.gz.part000 10351977\n");
    assert_eq!(
        parsed,
        vec![
            ("chunk_0001.tar.gz".to_string(), 15_165_595),
            ("chunk_0002.tar.gz.part000".to_string(), 10_351_977)
        ]
    );
}


/// What `fream-packer.sh`, also run by the server writes, the client extracts as a manual import: small files in one
/// chunk, a big file split into `.partNNN`, an empty folder, every chunk checked against the manifest. Fails when
/// script and client drift apart. The script lives in the repository fream-backend: `FREAM_PACKER` or fream-backend
/// cloned next to fream-client, skipped without it
#[tokio::test]
async fn packages_of_the_packer_script_are_extracted_by_the_client() {
    let script = std::env::var_os("FREAM_PACKER").map(std::path::PathBuf::from).unwrap_or_else(|| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fream-backend/fream-packer.sh")
    });
    if !script.is_file() {
        eprintln!("skipped: {} not found (set FREAM_PACKER)", script.display());
        return;
    }
    let dir = tempdir::TempDir::new();
    let game = dir.0.join("src/My Game");
    std::fs::create_dir_all(game.join("sub")).unwrap();
    std::fs::create_dir_all(game.join("saves")).unwrap();
    let mut seed = 0x1234_5678u32;
    let big: Vec<u8> = (0..300_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    std::fs::write(game.join("big.bin"), &big).unwrap();
    std::fs::write(game.join("a.txt"), "hello").unwrap();
    std::fs::write(game.join("sub/b.bin"), vec![7u8; 20_000]).unwrap();

    let packed = dir.0.join("packed");
    let status = std::process::Command::new("bash")
        .arg(&script)
        .args(["pack", dir.0.join("src").to_str().unwrap(), packed.to_str().unwrap(), "100000"])
        .env("FREAM_TMPDIR", dir.0.join("tmp-script"))
        .stdout(std::process::Stdio::null())
        .status()
        .expect("bash runs fream-packer.sh");
    assert!(status.success(), "packing failed");

    let manifest = std::fs::read_to_string(packed.join(MANIFEST_FILE)).unwrap();
    let groups = group_chunks(&manifest).unwrap();
    assert!(groups.iter().any(|g| g.len() > 1), "the big file is split into parts: {:?}", groups);

    let tmp = dir.0.join("tmp");
    let target = dir.0.join("game");
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    let settings = watch::Sender::new(LiveSettings { workers: 2, speed_limit: 0 });
    let control = watch::Sender::new(Control::Run);
    let cursor = tokio::fs::OpenOptions::new().create(true).append(true).open(tmp.join("resume_cursor.txt")).await.unwrap();
    let shared = Arc::new(Shared {
        client: quick_client(Duration::from_secs(5)),
        server_url: String::new(),
        game_id: "g1".into(),
        token: "t".into(),
        tmp_dir: tmp.clone(),
        target_dir: target.clone(),
        limiter: RateLimiter::new(settings.subscribe()),
        settings: settings.subscribe(),
        queue: Arc::new(tokio::sync::Mutex::new(groups.iter().cloned().collect())),
        cursor: Arc::new(tokio::sync::Mutex::new(cursor)),
        fetched: Mutex::new(HashSet::new()),
        progress: ProgressState::new(0, 0),
        control: control.subscribe(),
        retry_delays: vec![1],
        retry_unit: Duration::from_millis(1),
        source: ChunkSource::Folder { dir: packed.clone(), delete_after: false },
        hashes: manifest_hashes(&manifest),
    });
    run_worker_pool(shared, settings.subscribe(), control.subscribe()).await.expect("the client extracts the package");

    assert_eq!(std::fs::read(target.join("big.bin")).unwrap(), big, "the top folder is left out, files sit at the root");
    assert_eq!(std::fs::read_to_string(target.join("a.txt")).unwrap(), "hello");
    assert_eq!(std::fs::read(target.join("sub/b.bin")).unwrap(), vec![7u8; 20_000]);
    assert!(target.join("saves").is_dir(), "empty folders are kept");
}
