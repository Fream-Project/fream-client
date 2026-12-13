use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use crate::library::config::{ConfigStore, Scope};
use crate::library::execution::{ExecutionContext, ExecutionPlan, ExecutionRunner, StepPhase};
use crate::library::storage::{self, DownloadState, TaskKind};

const REPORT_INTERVAL_MS: u64 = 500;
const CHUNK_SIZE_ESTIMATE: u64 = 50 * 1024 * 1024;
const HANDOVER_TIMEOUT_MS: u64 = 30_000;
const WORKER_LIMIT: usize = 32;
const DEFAULT_WORKERS: usize = 3;
const THROTTLE_SLICE_MS: u64 = 200;
/// Pauses before the next attempt after a failed chunk / request, connection lost, server restarting, when the
/// last one fails too, the download is paused with the error
pub const RETRY_DELAYS_SECS: [u64; 5] = [1, 5, 10, 30, 60];
/// A server that stops answering is a failed attempt too, without them a stalled connection hung forever
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Helper Method: HTTP client with connect and read timeouts
///
/// # Returns
/// Client for all downloads
fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Settings of the download manager that apply to running downloads at once, no restart needed
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveSettings {
    pub workers: usize,
    /// Bytes per second, 0 = unlimited
    pub speed_limit: u64,
}

impl LiveSettings {
    pub fn new(workers: Option<usize>, speed_limit: Option<u64>) -> Self {
        Self {
            workers: workers.unwrap_or(DEFAULT_WORKERS).clamp(1, WORKER_LIMIT),
            speed_limit: speed_limit.unwrap_or(0),
        }
    }
}

/// Wanted state of a running job
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Control {
    Run,
    Pause,
    Cancel,
}

/// Running job with its generation and control channel
struct ActiveJob {
    generation: u64,
    control: watch::Sender<Control>,
}

/// Running downloads and the live settings shared by them
pub struct DownloadManager {
    jobs: Arc<Mutex<HashMap<String, ActiveJob>>>,
    generations: AtomicU64,
    settings: watch::Sender<LiveSettings>,
}

impl Default for DownloadManager {
    fn default() -> Self {
        Self {
            jobs: Arc::default(),
            generations: AtomicU64::new(0),
            settings: watch::Sender::new(LiveSettings::new(None, None)),
        }
    }
}

impl DownloadManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Helper Method: Running downloads follow the new values at once: the speed limit with the next bytes, the thread count by
    /// starting workers / retiring workers before their next chunk
    ///
    /// # Arguments
    /// * `settings` - LiveSettings
    fn apply_settings(&self, settings: LiveSettings) {
        self.settings.send_if_modified(|current| {
            let changed = *current != settings;
            *current = settings;
            changed
        });
    }

    /// Helper Method: Registers a job, a newer one replaces an older of the same id
    ///
    /// # Arguments
    /// * `task_id` - id of the task
    ///
    /// # Returns
    /// Generation of the job and its control receiver
    fn register(&self, task_id: &str) -> (u64, watch::Receiver<Control>) {
        let (tx, rx) = watch::channel(Control::Run);
        let generation = self.generations.fetch_add(1, Ordering::SeqCst) + 1;
        self.jobs
            .lock()
            .unwrap()
            .insert(task_id.to_string(), ActiveJob { generation, control: tx });
        (generation, rx)
    }

    /// Helper Method: Sends a control to a running job
    ///
    /// # Arguments
    /// * `task_id` - id of the task
    /// * `control` - wanted state
    ///
    /// # Returns
    /// true if the job runs
    fn signal(&self, task_id: &str, control: Control) -> bool {
        match self.jobs.lock().unwrap().get(task_id) {
            Some(job) => job.control.send(control).is_ok(),
            None => false,
        }
    }

    /// Job with the id runs
    ///
    /// # Arguments
    /// * `task_id` - &str
    ///
    /// # Returns
    /// bool
    pub(crate) fn is_running(&self, task_id: &str) -> bool {
        self.jobs.lock().unwrap().contains_key(task_id)
    }

    /// Helper Method: Removes a job, only if no newer one took its place
    ///
    /// # Arguments
    /// * `jobs` - running jobs
    /// * `task_id` - id of the task
    /// * `generation` - generation of the ending job
    fn deregister(jobs: &Mutex<HashMap<String, ActiveJob>>, task_id: &str, generation: u64) {
        let mut jobs = jobs.lock().unwrap();
        if jobs.get(task_id).map(|job| job.generation) == Some(generation) {
            jobs.remove(task_id);
        }
    }
}

/// Ids of the running downloads
///
/// # Arguments
/// * `state` - download manager of the app
///
/// # Returns
/// List of task ids
#[tauri::command]
pub fn active_downloads(state: tauri::State<'_, DownloadManager>) -> Vec<String> {
    state.jobs.lock().unwrap().keys().cloned().collect()
}

/// Changes workers and speed limit of running and new downloads
///
/// # Arguments
/// * `concurrent_workers` - parallel chunk downloads, None keeps the value
/// * `max_speed_bytes` - bytes per second, 0 unlimited, None keeps the value
/// * `state` - download manager of the app
#[tauri::command]
pub fn set_download_settings(
    concurrent_workers: Option<usize>,
    max_speed_bytes: Option<u64>,
    state: tauri::State<'_, DownloadManager>,
) {
    state.apply_settings(LiveSettings::new(concurrent_workers, max_speed_bytes));
}

/// Pauses a running download
///
/// # Arguments
/// * `task_id` - id of the task
/// * `state` - download manager of the app
///
/// # Returns
/// Ok when the job was told
///
/// # Errors
/// Err when no such download runs
#[tauri::command]
pub async fn pause_download(
    task_id: String,
    state: tauri::State<'_, DownloadManager>,
) -> Result<(), String> {
    if !state.signal(&task_id, Control::Pause) {
        return Err(format!("No active download for {}", task_id));
    }
    wait_until_free(&state, &task_id).await;
    Ok(())
}

/// Stops a download and deletes its data
///
/// # Arguments
/// * `task_id` - id of the task
/// * `kind` - game or runtime
/// * `storage_path` - storage root
/// * `server_url` - server of the task
/// * `user_id` - user of the task
/// * `state` - download manager of the app
///
/// # Returns
/// Ok when stopped and removed
///
/// # Errors
/// Err when removing failed
#[tauri::command]
pub async fn cancel_download(
    task_id: String,
    kind: TaskKind,
    storage_path: String,
    server_url: String,
    user_id: String,
    state: tauri::State<'_, DownloadManager>,
) -> Result<(), String> {
    if state.signal(&task_id, Control::Cancel) {
        wait_until_free(&state, &task_id).await;
        return Ok(());
    }
    let scope = Scope::new(&storage_path, &server_url, &user_id);
    remove_task_data(&scope, &task_id, kind);
    Ok(())
}

/// Starts or resumes a game download in the background
///
/// # Arguments
/// * `app` - app handle for events
/// * `game_id` - id of the game
/// * `title` - title for the task list
/// * `total_mb` - size for the progress
/// * `server_url` - server
/// * `token` - JWT
/// * `user_id` - user
/// * `storage_path` - storage root
/// * `concurrent_workers` - parallel chunk downloads
/// * `max_speed_bytes` - bytes per second, 0 unlimited
/// * `state` - download manager of the app
///
/// # Returns
/// Ok when started
///
/// # Errors
/// Err when it cannot start
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn start_download(
    app: AppHandle,
    game_id: String,
    title: String,
    total_mb: f32,
    server_url: String,
    token: String,
    user_id: String,
    storage_path: String,
    concurrent_workers: Option<usize>,
    max_speed_bytes: Option<u64>,
    state: tauri::State<'_, DownloadManager>,
) -> Result<(), String> {
    state.apply_settings(LiveSettings::new(concurrent_workers, max_speed_bytes));

    if !wait_until_free(&state, &game_id).await {
        return Err(format!("Download {} is still shutting down", game_id));
    }

    let (generation, control) = state.register(&game_id);
    let jobs = state.jobs.clone();

    let job = GameJob {
        app,
        scope: Scope::new(&storage_path, &server_url, &user_id),
        game_id,
        title,
        total_mb,
        server_url,
        token,
        settings: state.settings.subscribe(),
        source: ChunkSource::Server,
    };

    tokio::spawn(async move {
        let outcome = job.run(control).await;
        job.finish(outcome).await;
        DownloadManager::deregister(&jobs, &job.game_id, generation);
    });

    Ok(())
}

/// Installs a game from a folder with its manifest and chunks, instead of the server, as a download in the queue:
/// same progress, pause / resume, extraction and install steps
///
/// # Arguments
/// * `app` - AppHandle
/// * `game_id` - String
/// * `title` - String
/// * `total_mb` - f32
/// * `source_dir` - String
/// * `delete_chunks` - bool
/// * `server_url` - String
/// * `token` - String
/// * `user_id` - String
/// * `storage_path` - String
/// * `state` - tauri::State<, DownloadManager>
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn start_import(
    app: AppHandle,
    game_id: String,
    title: String,
    total_mb: f32,
    source_dir: String,
    delete_chunks: bool,
    server_url: String,
    token: String,
    user_id: String,
    storage_path: String,
    state: tauri::State<'_, DownloadManager>,
) -> Result<(), String> {
    let dir = PathBuf::from(&source_dir);
    if !dir.join(MANIFEST_FILE).is_file() {
        return Err(format!("No {} in {}", MANIFEST_FILE, source_dir));
    }
    if !wait_until_free(&state, &game_id).await {
        return Err(format!("Download {} is still shutting down", game_id));
    }

    let (generation, control) = state.register(&game_id);
    let jobs = state.jobs.clone();
    let job = GameJob {
        app,
        scope: Scope::new(&storage_path, &server_url, &user_id),
        game_id,
        title,
        total_mb,
        server_url,
        token,
        settings: state.settings.subscribe(),
        source: ChunkSource::Folder { dir, delete_after: delete_chunks },
    };

    tokio::spawn(async move {
        let outcome = job.run(control).await;
        job.finish(outcome).await;
        DownloadManager::deregister(&jobs, &job.game_id, generation);
    });
    Ok(())
}

/// What the import dialog shows before starting: whether the folder holds a manifest and all its chunks
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCheck {
    pub chunks: usize,
    pub missing: usize,
    pub total_mb: f64,
    pub first_missing: Option<String>,
}

/// Checks a packed game folder for an import
///
/// # Arguments
/// * `source_dir` - folder with manifest and chunks
///
/// # Returns
/// Size and chunk count of the package
///
/// # Errors
/// Err when the manifest is missing or invalid
#[tauri::command]
pub fn check_import_source(source_dir: String) -> Result<ImportCheck, String> {
    let dir = PathBuf::from(&source_dir);
    let manifest = std::fs::read_to_string(dir.join(MANIFEST_FILE))
        .map_err(|_| format!("No {} in {}", MANIFEST_FILE, source_dir))?;
    let groups = group_chunks(&manifest).map_err(|e| match e {
        JobError::Failed(m) | JobError::Retryable(m) => m,
        JobError::Interrupted => "interrupted".into(),
    })?;
    let mut check = ImportCheck { chunks: 0, missing: 0, total_mb: 0.0, first_missing: None };
    for chunk in groups.iter().flatten() {
        check.chunks += 1;
        match std::fs::metadata(dir.join(chunk)) {
            Ok(meta) if meta.is_file() => check.total_mb += meta.len() as f64 / (1024.0 * 1024.0),
            _ => {
                check.missing += 1;
                check.first_missing.get_or_insert_with(|| chunk.clone());
            }
        }
    }
    Ok(check)
}

/// Starts or resumes a runtime download in the background
///
/// # Arguments
/// * `app` - app handle for events
/// * `runtime_id` - id of the runtime
/// * `runtime_name` - name for the folder
/// * `runtime_kind` - category
/// * `version` - version tag
/// * `title` - title for the task list
/// * `download_url` - archive URL
/// * `archive_type` - archive extension
/// * `server_url` - server
/// * `user_id` - user
/// * `storage_path` - storage root
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn start_runtime_download(
    app: AppHandle,
    runtime_id: String,
    runtime_name: Option<String>,
    runtime_kind: String,
    version: String,
    title: String,
    download_url: String,
    archive_type: String,
    server_url: String,
    user_id: String,
    storage_path: String,
    _token: Option<String>,
    max_speed_bytes: Option<u64>,
    state: tauri::State<'_, DownloadManager>,
) -> Result<(), String> {
    let task_id = runtime_id.trim().to_string();
    let display_name = runtime_name.unwrap_or_else(|| title.clone());

    if !wait_until_free(&state, &task_id).await {
        return Err(format!("Download {} is still shutting down", task_id));
    }

    if let Some(limit) = max_speed_bytes {
        let workers = state.settings.borrow().workers;
        state.apply_settings(LiveSettings::new(Some(workers), Some(limit)));
    }
    let (generation, control) = state.register(&task_id);
    let jobs = state.jobs.clone();

    let job = RuntimeJob {
        app,
        scope: Scope::new(&storage_path, &server_url, &user_id),
        task_id: task_id.clone(),
        runtime_name: display_name,
        runtime_kind,
        version,
        title,
        download_url,
        archive_type,
        settings: state.settings.subscribe(),
        setups: std::sync::Mutex::new(BTreeMap::new()),
    };

    tokio::spawn(async move {
        let outcome = job.run(control).await;
        job.finish(outcome).await;
        DownloadManager::deregister(&jobs, &task_id, generation);
    });

    Ok(())
}

/// Helper Method: Waits until an older job of the id ended
///
/// # Arguments
/// * `manager` - download manager
/// * `task_id` - id of the task
///
/// # Returns
/// false if it did not end in time
async fn wait_until_free(manager: &DownloadManager, task_id: &str) -> bool {
    let mut waited = 0;
    while manager.is_running(task_id) {
        if waited >= HANDOVER_TIMEOUT_MS {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        waited += 100;
    }
    true
}

/// Helper Method: Temp folder of a task
///
/// # Arguments
/// * `scope` - storage scope
/// * `task_id` - id of the task
///
/// # Returns
/// Path of the folder
fn tmp_dir_of(scope: &Scope, task_id: &str) -> PathBuf {
    storage::task_tmp_dir(&scope.base_path, &scope.server_url, &scope.user_id, task_id)
}

/// Deletes temp data and the target folder of a task
///
/// # Arguments
/// * `scope` - storage scope
/// * `task_id` - id of the task
/// * `kind` - game or runtime
pub fn remove_task_data(scope: &Scope, task_id: &str, kind: TaskKind) {
    let _ = std::fs::remove_dir_all(tmp_dir_of(scope, task_id));
    match kind {
        TaskKind::Game => {
            let _ = std::fs::remove_dir_all(scope.game_dir(task_id));
        }
        TaskKind::Runtime => {
            let _ = std::fs::remove_dir_all(scope.runtime_dir(task_id));
        }
    }
}

/// How a job ended
enum Outcome {
    Completed,
    Paused,
    Cancelled,
    Failed(String),
}

/// Why a job step failed
#[derive(Debug)]
enum JobError {
    Interrupted,
    /// Retrying does not help, disk full, chunk unknown to the server: the download pauses at once
    Failed(String),
    /// Network trouble: the attempt is repeated after the next of `RETRY_DELAYS_SECS`.
    Retryable(String),
}

/// Helper Method: Error that pauses the download at once
///
/// # Arguments
/// * `error` - cause
///
/// # Returns
/// JobError::Failed
fn fail<E: std::fmt::Display>(error: E) -> JobError {
    JobError::Failed(error.to_string())
}

/// Helper Method: Error that is tried again
///
/// # Arguments
/// * `error` - cause
///
/// # Returns
/// JobError::Retryable
fn retryable<E: std::fmt::Display>(error: E) -> JobError {
    JobError::Retryable(error.to_string())
}

/// Helper Method: Server answers worth another attempt: server errors, restart, overload, timeouts and rate limits, other client
/// errors, missing chunk, no permission stay the same on every attempt
///
/// # Arguments
/// * `status` - reqwest::StatusCode
///
/// # Returns
/// bool
fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    status.is_server_error()
        || status == reqwest::StatusCode::REQUEST_TIMEOUT
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
}

/// Helper Method: Error of an HTTP status, retryable for 5xx and 429
///
/// # Arguments
/// * `status` - HTTP status
/// * `what` - what was loaded
///
/// # Returns
/// JobError
fn status_error(status: reqwest::StatusCode, what: &str) -> JobError {
    let message = format!("HTTP {} ({})", status, what);
    if is_retryable_status(status) {
        JobError::Retryable(message)
    } else {
        JobError::Failed(message)
    }
}

/// Helper Method: Waits for `future` unless the download is paused / cancelled meanwhile, a stalled request would otherwise hold
/// the pause until the read timeout
///
/// # Arguments
/// * `control` - &watch::Receiver<Control>
/// * `future` - impl Future<Output = T>
///
/// # Returns
/// Result<T, JobError>
///
/// # Errors
/// Err with the reason when it fails
async fn interruptible<T>(
    control: &watch::Receiver<Control>,
    future: impl Future<Output = T>,
) -> Result<T, JobError> {
    let mut control = control.clone();
    tokio::pin!(future);
    tokio::select! {
        biased;
        stopped = async { control.wait_for(|c| *c != Control::Run).await.is_ok() } => {
            if stopped { Err(JobError::Interrupted) } else { Ok(future.await) }
        },
        value = &mut future => Ok(value),
    }
}

/// Helper Method: Runs `attempt` until it succeeds. A retryable failure is repeated after each of `delays`, seconds, when the last
/// attempt fails as well, the download fails with that error, pausing / cancelling ends the waiting at once
///
/// # Arguments
/// * `what` - &str
/// * `delays` - &[u64]
/// * `unit` - Duration
/// * `control` - &watch::Receiver<Control>
/// * `progress` - Option<&ProgressState>
/// * `attempt` - F
///
/// # Returns
/// Result<T, JobError>
///
/// # Errors
/// Err with the reason when it fails
async fn with_retries<T, F, Fut>(
    what: &str,
    delays: &[u64],
    unit: Duration,
    control: &watch::Receiver<Control>,
    progress: Option<&ProgressState>,
    mut attempt: F,
) -> Result<T, JobError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, JobError>>,
{
    let mut failures = 0usize;
    loop {
        match attempt().await {
            Err(JobError::Retryable(message)) => {
                let Some(&delay) = delays.get(failures) else {
                    return Err(JobError::Failed(format!(
                        "{}: {} (gave up after {} retries)",
                        what,
                        message,
                        delays.len()
                    )));
                };
                failures += 1;
                eprintln!(
                    "[DownloadManager] {} failed: {} -> retry {}/{} in {} s",
                    what,
                    message,
                    failures,
                    delays.len(),
                    delay
                );
                let wait = unit * delay as u32;
                if let Some(progress) = progress {
                    progress.note_retry(wait, failures, delays.len());
                }
                interruptible(control, tokio::time::sleep(wait)).await?;
            }
            other => return other,
        }
    }
}


/// Counters shared by workers and the reporter
struct ProgressState {
    net_bytes_interval: AtomicU64,
    disk_bytes_interval: AtomicU64,
    total_downloaded: AtomicU64,
    units_completed: AtomicUsize,
    started: Instant,
    /// Latest end of a retry pause, ms since `started` and that retry's number, for the progress display
    retry_until_ms: AtomicU64,
    retry_attempt: AtomicUsize,
    retry_max: AtomicUsize,
    /// Runtime downloads: bytes at the start of the current attempt, to see whether it got anywhere
    retry_attempt_bytes: AtomicU64,
}

impl ProgressState {
    fn new(downloaded: u64, units: usize) -> Arc<Self> {
        Arc::new(Self {
            net_bytes_interval: AtomicU64::new(0),
            disk_bytes_interval: AtomicU64::new(0),
            total_downloaded: AtomicU64::new(downloaded),
            units_completed: AtomicUsize::new(units),
            started: Instant::now(),
            retry_until_ms: AtomicU64::new(0),
            retry_attempt: AtomicUsize::new(0),
            retry_max: AtomicUsize::new(0),
            retry_attempt_bytes: AtomicU64::new(0),
        })
    }

    /// Helper Method: Milliseconds since the start
    ///
    /// # Returns
    /// u64 ms
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// Helper Method: Remembers a retry wait for the progress event
    ///
    /// # Arguments
    /// * `wait` - wait before the retry
    /// * `attempt` - attempt number
    /// * `max` - maximum attempts
    fn note_retry(&self, wait: Duration, attempt: usize, max: usize) {
        let until = self.now_ms() + wait.as_millis() as u64;
        if self.retry_until_ms.fetch_max(until, Ordering::SeqCst) <= until {
            self.retry_attempt.store(attempt, Ordering::SeqCst);
            self.retry_max.store(max, Ordering::SeqCst);
        }
    }

    /// Helper Method: Seconds until the next attempt while a retry pause runs, otherwise 0
    ///
    /// # Returns
    /// u64
    fn retry_in_seconds(&self) -> u64 {
        let until = self.retry_until_ms.load(Ordering::SeqCst);
        until.saturating_sub(self.now_ms()).div_ceil(1000)
    }
}

/// Progress unit, chunks or bytes
#[derive(Clone, Copy)]
enum Metric {
    Chunks(usize),
    Bytes(u64),
}

/// Sends progress events every tick
struct Reporter {
    app: AppHandle,
    id: String,
    kind: TaskKind,
    title: String,
    metric: Metric,
}

impl Reporter {
    /// Helper Method: Starts the reporter task
    ///
    /// # Arguments
    /// * `progress` - shared counters
    /// * `control` - control of the job
    ///
    /// # Returns
    /// JoinHandle of the task
    fn spawn(
        self,
        progress: Arc<ProgressState>,
        mut control: watch::Receiver<Control>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(REPORT_INTERVAL_MS));
            let seconds_per_tick = REPORT_INTERVAL_MS as f32 / 1000.0;

            loop {
                tokio::select! {
                    _ = ticker.tick() => self.emit(&progress, seconds_per_tick),
                    _ = control.changed() => {
                        if *control.borrow() != Control::Run { break; }
                    }
                }
            }
        })
    }

    /// Helper Method: Sends one progress event
    ///
    /// # Arguments
    /// * `progress` - shared counters
    /// * `seconds_per_tick` - tick length for the speed
    fn emit(&self, progress: &ProgressState, seconds_per_tick: f32) {
        let net_speed = progress.net_bytes_interval.swap(0, Ordering::SeqCst) as f32 / seconds_per_tick;
        let disk_speed = progress.disk_bytes_interval.swap(0, Ordering::SeqCst) as f32 / seconds_per_tick;
        let downloaded = progress.total_downloaded.load(Ordering::Relaxed);
        let active_speed = f32::max(net_speed, disk_speed);

        let (percent, done, total, remaining_bytes) = match self.metric {
            Metric::Chunks(total_chunks) => {
                let done = progress.units_completed.load(Ordering::Relaxed);
                let remaining = total_chunks.saturating_sub(done);
                let average_chunk = if done > 0 {
                    downloaded as f32 / done as f32
                } else {
                    CHUNK_SIZE_ESTIMATE as f32
                };
                let percent = if total_chunks > 0 {
                    (done as f32 / total_chunks as f32) * 100.0
                } else {
                    0.0
                };
                (percent, done, total_chunks, remaining as f32 * average_chunk)
            }
            Metric::Bytes(total_bytes) => {
                let done_mb = (downloaded / (1024 * 1024)) as usize;
                let total_mb = (total_bytes / (1024 * 1024)) as usize;
                let percent = if total_bytes > 0 {
                    (downloaded as f32 / total_bytes as f32) * 100.0
                } else {
                    0.0
                };
                (percent, done_mb, total_mb, total_bytes.saturating_sub(downloaded) as f32)
            }
        };

        let retry_in = progress.retry_in_seconds();
        let eta_seconds = if active_speed > 1024.0 {
            (remaining_bytes / active_speed) as u64
        } else {
            0
        };

        let phase = if remaining_bytes <= 0.0 && disk_speed > 0.0 {
            "extracting"
        } else if remaining_bytes <= 0.0 {
            "finishing"
        } else if net_speed == 0.0 && disk_speed > 0.0 {
            "extracting"
        } else {
            "downloading"
        };

        let _ = self.app.emit(
            "download-progress",
            serde_json::json!({
                "id": self.id,
                "kind": self.kind,
                "title": self.title,
                "progress": percent,
                "downloadedMB": downloaded as f32 / (1024.0 * 1024.0),
                "rawSpeed": net_speed,
                "rawDiskSpeed": disk_speed,
                "etaSeconds": eta_seconds,
                "phase": phase,
                "chunksDone": done,
                "totalChunks": total,
                "retryInSeconds": retry_in,
                "retryAttempt": if retry_in > 0 { progress.retry_attempt.load(Ordering::SeqCst) } else { 0 },
                "retryMax": progress.retry_max.load(Ordering::SeqCst),
            }),
        );
    }
}

/// Helper Method: Sends a lifecycle event of a task
///
/// # Arguments
/// * `app` - app handle
/// * `event` - event name
/// * `id` - task id
/// * `kind` - game or runtime
/// * `extra` - message, optional
fn emit_lifecycle(app: &AppHandle, event: &str, id: &str, kind: TaskKind, extra: Option<&str>) {
    let mut payload = serde_json::json!({ "id": id, "kind": kind });
    if let Some(message) = extra {
        payload["message"] = serde_json::Value::String(message.to_string());
    }
    let _ = app.emit(event, payload);
}

/// The last step of every installation, download, import, a game folder that appeared on its own: runs the
/// OnGameInstall steps of the game's executor, when its runtimes are ready for it, otherwise the first start does it
/// and marks the game installed. A failed step removes the prefix it set up, the first start repeats the steps then
/// and shows the error with phase, step and cause. Emits `game-installed`.
///
/// # Arguments
/// * `app` - &AppHandle
/// * `scope` - &Scope
/// * `game_id` - &str
/// * `title` - &str
pub async fn complete_game_install(app: &AppHandle, scope: &Scope, game_id: &str, title: &str) {
    let store = app.state::<ConfigStore>();
    let config = store.game_config(scope, game_id);

    if let Some(exec_id) = config.executor_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(exec_cfg) = store.executor_config(scope, exec_id) {
            if let Some(plan) = exec_cfg.execution_plan.clone() {
                let has_install_steps = plan.steps.iter().any(|s| s.phase == StepPhase::OnGameInstall);
                let runtime_paths = store.resolve_runtime_paths(scope, &exec_cfg.runtime_ids);
                let all_runtimes_present = store.runtimes_to_set_up(scope, exec_id, &exec_cfg).is_empty();

                if has_install_steps && all_runtimes_present {
                    let _ = app.emit(
                        "download-progress",
                        serde_json::json!({
                            "id": game_id,
                            "kind": TaskKind::Game,
                            "title": title,
                            "progress": 100.0,
                            "rawSpeed": 0.0,
                            "rawDiskSpeed": 0.0,
                            "etaSeconds": 0,
                            "phase": "installing",
                            "chunksDone": 0,
                            "totalChunks": 0,
                        }),
                    );

                    let prefix_path = plan.prefix_path(scope.prefix_dir(game_id, exec_id));
                    let prefix_existed = prefix_path.as_deref().is_some_and(crate::library::run::prefix_is_set_up);
                    if let Some(dir) = &prefix_path {
                        let _ = tokio::fs::create_dir_all(dir).await;
                    }

                    let game_dir = scope.game_dir(game_id);
                    let game_exe = config.exe_path.as_deref().map(|exe| game_dir.join(exe));
                    let exe_dir = game_exe
                        .as_ref()
                        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                        .unwrap_or_else(|| game_dir.clone());

                    let ctx = ExecutionContext {
                        runtime_paths,
                        game_dir: Some(game_dir),
                        game_exe,
                        exe_dir: Some(exe_dir),
                        prefix_path,
                        launch_options: config.start_options,
                        user_id: Some(scope.user_id.clone()),
                        ..Default::default()
                    };

                    if let Err(err) = ExecutionRunner::run_phase(StepPhase::OnGameInstall, &plan, &ctx).await {
                        eprintln!("[DownloadManager - GameJob ERROR] OnGameInstall phase failed: {}", err);
                        if let (Some(dir), false) = (&ctx.prefix_path, prefix_existed) {
                            eprintln!("[DownloadManager] removing the incomplete prefix {}", dir.display());
                            let _ = tokio::fs::remove_dir_all(dir).await;
                        }
                    }
                }
            }
        }
    }

    let _ = store.mark_game_installed(scope, game_id);
    let _ = app.emit("game-installed", serde_json::json!({ "id": game_id }));
}

// Game Job

/// Where the chunks of a game come from
#[derive(Clone, Debug)]
pub enum ChunkSource {
    Server,
    /// Manual import: a folder with `manifest.sha256` and the chunks, e.g. copied from a friend. Every chunk is
    /// checked against the manifest's SHA-256 while it is extracted, `delete_after` removes it once its archive is
    /// extracted, saves space, but the chunks are gone
    Folder { dir: PathBuf, delete_after: bool },
}

pub const MANIFEST_FILE: &str = "manifest.sha256";

/// Download of a packed game in chunks
struct GameJob {
    app: AppHandle,
    scope: Scope,
    game_id: String,
    title: String,
    total_mb: f32,
    server_url: String,
    token: String,
    settings: watch::Receiver<LiveSettings>,
    source: ChunkSource,
}

impl GameJob {
    /// Helper Method: Install folder of the game
    ///
    /// # Returns
    /// PathBuf of the folder
    fn target_dir(&self) -> PathBuf {
        self.scope.game_dir(&self.game_id)
    }

    /// Helper Method: Temp folder of the game download
    ///
    /// # Returns
    /// PathBuf of the folder
    fn tmp_dir(&self) -> PathBuf {
        tmp_dir_of(&self.scope, &self.game_id)
    }

    /// Helper Method: Runs the download and maps the result
    ///
    /// # Arguments
    /// * `control` - control of the job
    ///
    /// # Returns
    /// Outcome of the job
    async fn run(&self, control: watch::Receiver<Control>) -> Outcome {
        match self.download(control.clone()).await {
            Ok(()) => Outcome::Completed,
            Err(JobError::Failed(message)) | Err(JobError::Retryable(message)) => Outcome::Failed(message),
            Err(JobError::Interrupted) => {
                if *control.borrow() == Control::Cancel {
                    Outcome::Cancelled
                } else {
                    Outcome::Paused
                }
            }
        }
    }

    /// Helper Method: Sends the end event and cleans up
    ///
    /// # Arguments
    /// * `outcome` - how the job ended
    async fn finish(&self, outcome: Outcome) {
        match outcome {
            Outcome::Completed => {
                let _ = tokio::fs::remove_dir_all(self.tmp_dir()).await;
                complete_game_install(&self.app, &self.scope, &self.game_id, &self.title).await;
                emit_lifecycle(&self.app, "download-complete", &self.game_id, TaskKind::Game, None);
            }
            Outcome::Paused => {
                emit_lifecycle(&self.app, "download-paused", &self.game_id, TaskKind::Game, None);
            }
            Outcome::Cancelled => {
                remove_task_data(&self.scope, &self.game_id, TaskKind::Game);
                emit_lifecycle(&self.app, "download-cancelled", &self.game_id, TaskKind::Game, None);
            }
            Outcome::Failed(message) => {
                emit_lifecycle(
                    &self.app,
                    "download-error",
                    &self.game_id,
                    TaskKind::Game,
                    Some(&message),
                );
            }
        }
    }

    /// Helper Method: Loads the chunk manifest of the game
    ///
    /// # Arguments
    /// * `client` - HTTP client
    ///
    /// # Returns
    /// Manifest text
    ///
    /// # Errors
    /// JobError when loading fails
    async fn fetch_manifest(&self, client: &reqwest::Client) -> Result<String, JobError> {
        let url = format!(
            "{}/api/gm/game/download/{}/manifest",
            self.server_url, self.game_id
        );
        let response = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", self.token))
            .send()
            .await
            .map_err(retryable)?;
        if !response.status().is_success() {
            return Err(status_error(response.status(), "manifest"));
        }
        response.text().await.map_err(retryable)
    }

    /// Helper Method: Loads the chunk groups and their hashes
    ///
    /// # Arguments
    /// * `client` - HTTP client
    /// * `control` - control of the job
    ///
    /// # Returns
    /// Groups of chunk names and the hash per chunk
    ///
    /// # Errors
    /// JobError when loading fails
    async fn fetch_groups(
        &self,
        client: &reqwest::Client,
        control: &watch::Receiver<Control>,
    ) -> Result<(Vec<Vec<String>>, HashMap<String, String>), JobError> {
        let manifest = match &self.source {
            ChunkSource::Server => {
                with_retries(
                    "Manifest",
                    &RETRY_DELAYS_SECS,
                    Duration::from_secs(1),
                    control,
                    None,
                    || interruptible_flat(control, self.fetch_manifest(client)),
                )
                .await?
            }
            ChunkSource::Folder { dir, .. } => tokio::fs::read_to_string(dir.join(MANIFEST_FILE))
                .await
                .map_err(|e| JobError::Failed(format!("{}: {}", dir.join(MANIFEST_FILE).display(), e)))?,
        };
        Ok((group_chunks(&manifest)?, manifest_hashes(&manifest)))
    }

    /// Helper Method: Downloads missing chunks, checks them and unpacks the game
    ///
    /// # Arguments
    /// * `control` - control of the job
    ///
    /// # Returns
    /// Ok when the game is installed
    ///
    /// # Errors
    /// JobError of the failed step
    async fn download(&self, control: watch::Receiver<Control>) -> Result<(), JobError> {
        let target_dir = self.target_dir();
        let tmp_dir = self.tmp_dir();
        tokio::fs::create_dir_all(&target_dir).await.map_err(fail)?;
        tokio::fs::create_dir_all(&tmp_dir).await.map_err(fail)?;

        let client = http_client();
        let (groups, hashes) = self.fetch_groups(&client, &control).await?;
        let total_chunks: usize = groups.iter().map(|group| group.len()).sum();

        let state = DownloadState {
            id: self.game_id.clone(),
            kind: TaskKind::Game,
            title: self.title.clone(),
            total_chunks,
            total_mb: self.total_mb,
            download_url: None,
            archive_type: None,
            runtime_kind: None,
            runtime_version: None,
            import_source: match &self.source {
                ChunkSource::Folder { dir, .. } => Some(dir.to_string_lossy().into_owned()),
                ChunkSource::Server => None,
            },
            import_delete: matches!(self.source, ChunkSource::Folder { delete_after: true, .. }),
        };
        let _ = state.save(&tmp_dir);

        let cursor_path = tmp_dir.join(storage::RESUME_CURSOR_FILE);
        let completed: HashMap<String, u64> = storage::read_resume_cursor(&tmp_dir).into_iter().collect();

        let mut pending = VecDeque::new();
        let mut chunks_done = 0usize;
        let mut bytes_done = 0u64;
        for group in groups {
            if group.iter().all(|chunk| completed.contains_key(chunk)) {
                chunks_done += group.len();
                bytes_done += group.iter().map(|chunk| completed[chunk]).sum::<u64>();
            } else {
                pending.push_back(group);
            }
        }

        if let ChunkSource::Folder { dir, .. } = &self.source {
            check_import_folder(dir, &pending, &hashes)?;
        }

        let queue = Arc::new(tokio::sync::Mutex::new(pending));
        let cursor = Arc::new(tokio::sync::Mutex::new(
            tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&cursor_path)
                .await
                .map_err(fail)?,
        ));

        let progress = ProgressState::new(bytes_done, chunks_done);

        let reporter = Reporter {
            app: self.app.clone(),
            id: self.game_id.clone(),
            kind: TaskKind::Game,
            title: self.title.clone(),
            metric: Metric::Chunks(total_chunks),
        }
            .spawn(progress.clone(), control.clone());

        let shared = Arc::new(Shared {
            client: client.clone(),
            server_url: self.server_url.clone(),
            game_id: self.game_id.clone(),
            token: self.token.clone(),
            tmp_dir: tmp_dir.clone(),
            target_dir: target_dir.clone(),
            limiter: RateLimiter::new(self.settings.clone()),
            settings: self.settings.clone(),
            queue,
            cursor,
            fetched: Mutex::new(HashSet::new()),
            progress: progress.clone(),
            control: control.clone(),
            retry_delays: RETRY_DELAYS_SECS.to_vec(),
            retry_unit: Duration::from_secs(1),
            source: self.source.clone(),
            hashes,
        });

        let result = run_worker_pool(shared, self.settings.clone(), control.clone()).await;
        reporter.abort();
        result
    }
}

/// Helper Method: Runs the chunk workers of one download, the pool follows the thread setting while it runs: more threads start
/// new workers at once, fewer threads retire the surplus workers before their next chunk
///
/// # Arguments
/// * `shared` - Arc<Shared>
/// * `settings` - watch::Receiver<LiveSettings>
/// * `control` - watch::Receiver<Control>
///
/// # Returns
/// Result<(), JobError>
///
/// # Errors
/// Err with the reason when it fails
async fn run_worker_pool(
    shared: Arc<Shared>,
    mut settings: watch::Receiver<LiveSettings>,
    control: watch::Receiver<Control>,
) -> Result<(), JobError> {
    let mut pool = tokio::task::JoinSet::new();
    let mut live: HashMap<tokio::task::Id, usize> = HashMap::new();
    let mut first_error: Option<JobError> = None;
    let mut settings_open = true;

    let spawn_missing = |pool: &mut tokio::task::JoinSet<Result<(), JobError>>,
                         live: &mut HashMap<tokio::task::Id, usize>,
                         wanted: usize| {
        for index in 0..wanted {
            if !live.values().any(|i| *i == index) {
                let handle = pool.spawn(worker(index, shared.clone()));
                live.insert(handle.id(), index);
            }
        }
    };
    let wanted = settings.borrow_and_update().workers;
    spawn_missing(&mut pool, &mut live, wanted);

    while !pool.is_empty() {
        tokio::select! {
            joined = pool.join_next_with_id() => {
                let (id, result) = match joined {
                    Some(Ok((id, result))) => (id, result),
                    Some(Err(join_error)) => (join_error.id(), Err(fail(join_error))),
                    None => break,
                };
                live.remove(&id);
                if let Err(error) = result {
                    // A failed download stops at once, the other workers would only run into their retries
                    if matches!(error, JobError::Failed(_)) {
                        pool.abort_all();
                    }
                    if first_error.is_none() || matches!(first_error, Some(JobError::Interrupted)) {
                        first_error = Some(error);
                    }
                }
                // A retiring worker hands its unfinished group back, a worker that found the queue empty a moment
                // before has already ended, without new workers the pool would end "successfully" with that group
                // still queued, measured under CPU load: archive incomplete, download reported as done
                let running = *control.borrow() == Control::Run;
                if first_error.is_none() && running && !shared.queue.lock().await.is_empty() {
                    let wanted = settings.borrow().workers;
                    spawn_missing(&mut pool, &mut live, wanted);
                }
            }
            changed = settings.changed(), if settings_open => {
                if changed.is_err() {
                    settings_open = false;
                    continue;
                }
                let wanted = settings.borrow_and_update().workers;
                let running = *control.borrow() == Control::Run;
                let queue_left = !shared.queue.lock().await.is_empty();
                if first_error.is_none() && running && queue_left {
                    spawn_missing(&mut pool, &mut live, wanted);
                }
            }
        }
    }

    match first_error {
        Some(error) => Err(error),
        None if *control.borrow() != Control::Run => Err(JobError::Interrupted),
        None => Ok(()),
    }
}

/// Helper Method: Splits the manifest, one chunk per line, the name last into groups: the parts of one archive
///
/// # Arguments
/// * `manifest` - &str
///
/// # Returns
/// Result<Vec<Vec<String>>, JobError>
///
/// # Errors
/// Err with the reason when it fails
fn group_chunks(manifest: &str) -> Result<Vec<Vec<String>>, JobError> {
    let chunks: Vec<String> = manifest
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        .map(|name| name.to_string())
        .collect();

    if chunks.is_empty() {
        return Err(JobError::Failed("No chunks in manifest!".into()));
    }

    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut current_base = String::new();
    for chunk in chunks {
        let base = chunk.split(".part").next().unwrap_or(&chunk).to_string();
        if base != current_base {
            current_base = base;
            groups.push(vec![chunk]);
        } else if let Some(group) = groups.last_mut() {
            group.push(chunk);
        }
    }
    Ok(groups)
}

/// Helper Method: `interruptible` for a fallible future: pausing gives `Interrupted`, otherwise the future's own result
///
/// # Arguments
/// * `control` - &watch::Receiver<Control>
/// * `future` - impl Future<Output = Result<T, JobError>>
///
/// # Returns
/// Result<T, JobError>
///
/// # Errors
/// Err with the reason when it fails
async fn interruptible_flat<T>(
    control: &watch::Receiver<Control>,
    future: impl Future<Output = Result<T, JobError>>,
) -> Result<T, JobError> {
    interruptible(control, future).await?
}

/// Download of a runtime archive
struct RuntimeJob {
    app: AppHandle,
    scope: Scope,
    task_id: String,
    runtime_name: String,
    runtime_kind: String,
    version: String,
    title: String,
    download_url: String,
    archive_type: String,
    settings: watch::Receiver<LiveSettings>,
    /// Executor id to the key of the ON_RUNTIME_INSTALL steps that ran, stored with the runtime when it completes
    setups: std::sync::Mutex<BTreeMap<String, String>>,
}

impl RuntimeJob {
    /// Helper Method: Temp folder of the runtime download
    ///
    /// # Returns
    /// PathBuf of the folder
    fn tmp_dir(&self) -> PathBuf {
        tmp_dir_of(&self.scope, &self.task_id)
    }

    /// Helper Method: Archive file in the temp folder
    ///
    /// # Returns
    /// PathBuf of the archive
    fn archive_file(&self) -> PathBuf {
        self.tmp_dir()
            .join(format!("{}{}", self.task_id, self.archive_type))
    }

    /// Helper Method: Downloads with retries, unpacks and installs the runtime
    ///
    /// # Arguments
    /// * `control` - control of the job
    ///
    /// # Returns
    /// Outcome of the job
    async fn run(&self, control: watch::Receiver<Control>) -> Outcome {
        let tmp_dir = self.tmp_dir();
        if let Err(error) = tokio::fs::create_dir_all(&tmp_dir).await {
            return Outcome::Failed(error.to_string());
        }

        let archive_path = self.archive_file();
        let client = http_client();
        let progress = ProgressState::new(0, 0);
        let mut reporter: Option<tokio::task::JoinHandle<()>> = None;
        let limiter = RateLimiter::new(self.settings.clone());

        let result = self
            .fetch_archive(&client, &archive_path, &progress, &limiter, &mut reporter, &control)
            .await;
        if let Some(reporter) = reporter {
            reporter.abort();
        }
        match result {
            Ok(()) => {}
            Err(JobError::Interrupted) => {
                return if *control.borrow() == Control::Cancel { Outcome::Cancelled } else { Outcome::Paused };
            }
            Err(JobError::Failed(message)) | Err(JobError::Retryable(message)) => return Outcome::Failed(message),
        }

        // Already there when it is downloaded again to be set up for another executor, see `runtimes_to_set_up`
        let target_dir = self.scope.runtime_dir(&self.task_id);
        let target_existed = target_dir.is_dir();
        if let Err(error) = tokio::fs::create_dir_all(&target_dir).await {
            return Outcome::Failed(error.to_string());
        }
        let outcome = self.install(&archive_path, &target_dir).await;
        // A runtime that failed to set up must not count as installed: the folder it got now goes again
        if matches!(outcome, Outcome::Failed(_)) && !target_existed {
            let _ = tokio::fs::remove_dir_all(&target_dir).await;
        }
        outcome
    }

    /// Helper Method: Runs the ON_RUNTIME_INSTALL steps of every local executor linking the runtime, places the
    /// downloaded file itself when no step put anything into the folder
    ///
    /// # Arguments
    /// * `archive_path` - &PathBuf downloaded file
    /// * `target_dir` - &PathBuf runtime folder, exists
    ///
    /// # Returns
    /// Outcome of the job
    async fn install(&self, archive_path: &PathBuf, target_dir: &PathBuf) -> Outcome {

        let store = self.app.state::<ConfigStore>();

        // Find all local executors that link this runtime ID and their respective index, 0, 1
        let linked_executors: Vec<(String, usize, Vec<PathBuf>, ExecutionPlan)> = store.read(&self.scope, |cfg| {
            cfg.executors
                .iter()
                .filter_map(|(executor_id, ex)| {
                    let idx = ex
                        .runtime_ids
                        .iter()
                        .position(|id| id.eq_ignore_ascii_case(&self.task_id))?;
                    let plan = ex.execution_plan.clone()?;
                    let runtime_paths = store.resolve_runtime_paths(&self.scope, &ex.runtime_ids);
                    Some((executor_id.clone(), idx, runtime_paths, plan))
                })
                .collect()
        });

        let mut ran_custom_install_steps = false;

        for (executor_id, runtime_idx, runtime_paths, plan) in linked_executors {
            let mut downloaded_entities = HashMap::new();
            downloaded_entities.insert(runtime_idx, archive_path.clone());

            let has_matching_steps = plan.steps.iter().any(|s| {
                s.phase == StepPhase::OnRuntimeInstall
                    && ExecutionRunner::step_matches_active_runtime_install(s, &downloaded_entities)
            });

            if has_matching_steps {
                ran_custom_install_steps = true;
                let _ = self.app.emit(
                    "download-progress",
                    serde_json::json!({
                        "id": self.task_id,
                        "kind": TaskKind::Runtime,
                        "title": self.title,
                        "progress": 100.0,
                        "rawSpeed": 0.0,
                        "rawDiskSpeed": 0.0,
                        "etaSeconds": 0,
                        "phase": "installing",
                        "chunksDone": 0,
                        "totalChunks": 0,
                    }),
                );

                let ctx = ExecutionContext {
                    runtime_paths,
                    downloaded_entities,
                    ..Default::default()
                };

                if let Err(err) =
                    ExecutionRunner::run_phase(StepPhase::OnRuntimeInstall, &plan, &ctx).await
                {
                    let mut message = format!("ON_RUNTIME_INSTALL phase failed: {}", err);
                    // A damaged download would stay in tmp and be "complete" on every retry: remove it, the next
                    // attempt loads it again
                    let archive = archive_path.clone();
                    let damage = tokio::task::spawn_blocking(move || crate::library::execution::archive_damage(&archive))
                        .await
                        .unwrap_or(None);
                    if let Some(reason) = damage {
                        let _ = tokio::fs::remove_file(&archive_path).await;
                        message = format!(
                            "{} (the downloaded archive is damaged: {}; it was removed and is loaded again on the next attempt)",
                            message, reason
                        );
                    }
                    return Outcome::Failed(message);
                }
                if let Some(key) = crate::library::config::runtime_setup_key(&plan, runtime_idx) {
                    if let Ok(mut setups) = self.setups.lock() {
                        setups.insert(executor_id, key);
                    }
                }
            }
        }

        // If no OnRuntimeInstall step unpacked files into target_dir, e.g. a firmware or raw binary that
        // intentionally has no UNPACK_ARCHIVE step, place the downloaded file directly into target_dir
        let target_has_files = std::fs::read_dir(&target_dir)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false);

        if !ran_custom_install_steps || !target_has_files {
            let file_name = archive_path
                .file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("runtime_package"));
            let target_file = target_dir.join(file_name);

            if let Err(err) = tokio::fs::copy(&archive_path, &target_file).await {
                return Outcome::Failed(format!("Failed to place runtime file: {}", err));
            }

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(metadata) = std::fs::metadata(&target_file) {
                    let mut perms = metadata.permissions();
                    perms.set_mode(0o755);
                    let _ = std::fs::set_permissions(&target_file, perms);
                }
            }
        }

        Outcome::Completed
    }

    /// Helper Method: Loads the archive, continuing a partial file with a range request, a broken connection is retried
    /// (`RETRY_DELAYS_SECS`, counted anew once bytes arrive again), continuing where it stopped
    ///
    /// # Arguments
    /// * `client` - &reqwest::Client
    /// * `archive_path` - &PathBuf
    /// * `progress` - &Arc<ProgressState>
    /// * `limiter` - &RateLimiter
    /// * `reporter` - &mut Option<tokio::task::JoinHandle<()>>
    /// * `control` - &watch::Receiver<Control>
    ///
    /// # Returns
    /// Result<(), JobError>
    ///
    /// # Errors
    /// Err with the reason when it fails
    async fn fetch_archive(
        &self,
        client: &reqwest::Client,
        archive_path: &PathBuf,
        progress: &Arc<ProgressState>,
        limiter: &RateLimiter,
        reporter: &mut Option<tokio::task::JoinHandle<()>>,
        control: &watch::Receiver<Control>,
    ) -> Result<(), JobError> {
        let tmp_dir = self.tmp_dir();
        let mut failures = 0usize;
        loop {
            let attempt = self
                .fetch_archive_once(client, archive_path, progress, limiter, reporter, control, &tmp_dir)
                .await;
            match attempt {
                Ok(()) => return Ok(()),
                Err(JobError::Retryable(message)) => {
                    let Some(&delay) = RETRY_DELAYS_SECS.get(failures) else {
                        return Err(JobError::Failed(format!(
                            "{}: {} (gave up after {} retries)",
                            self.title,
                            message,
                            RETRY_DELAYS_SECS.len()
                        )));
                    };
                    failures += 1;
                    eprintln!(
                        "[DownloadManager] runtime {} failed: {} -> retry {}/{} in {} s",
                        self.task_id, message, failures, RETRY_DELAYS_SECS.len(), delay
                    );
                    let wait = Duration::from_secs(delay);
                    progress.note_retry(wait, failures, RETRY_DELAYS_SECS.len());
                    interruptible(control, tokio::time::sleep(wait)).await?;
                }
                Err(error) => return Err(error),
            }
            // Bytes arrived since the last failure: the next failure starts the delays over
            if progress.total_downloaded.load(Ordering::SeqCst) > progress.retry_attempt_bytes.load(Ordering::SeqCst) {
                failures = 0;
            }
        }
    }

    /// Helper Method: One download attempt, resumes from the bytes on disk
    ///
    /// # Arguments
    /// * `client` - HTTP client
    /// * `archive_path` - target file
    /// * `progress` - shared counters
    /// * `limiter` - speed limit
    /// * `reporter` - progress reporter, started on the first bytes
    /// * `control` - control of the job
    /// * `tmp_dir` - temp folder
    ///
    /// # Returns
    /// Ok when complete
    ///
    /// # Errors
    /// JobError when the attempt failed
    #[allow(clippy::too_many_arguments)]
    async fn fetch_archive_once(
        &self,
        client: &reqwest::Client,
        archive_path: &PathBuf,
        progress: &Arc<ProgressState>,
        limiter: &RateLimiter,
        reporter: &mut Option<tokio::task::JoinHandle<()>>,
        control: &watch::Receiver<Control>,
        tmp_dir: &PathBuf,
    ) -> Result<(), JobError> {
        let mut offset = tokio::fs::metadata(archive_path).await.map(|meta| meta.len()).unwrap_or(0);
        progress.retry_attempt_bytes.store(offset, Ordering::SeqCst);

        let mut request = client.get(&self.download_url).header("User-Agent", "Fream-Client");
        if offset > 0 {
            request = request.header("Range", format!("bytes={}-", offset));
        }
        let mut response = interruptible(control, request.send()).await?.map_err(retryable)?;
        let status = response.status();
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && offset > 0 {
            // The partial file already holds everything
            return Ok(());
        }
        if !status.is_success() {
            return Err(status_error(status, "runtime archive"));
        }
        // A server that ignores the range sends the whole file: start it over
        let truncate = offset > 0 && status != reqwest::StatusCode::PARTIAL_CONTENT;
        if truncate {
            offset = 0;
        }
        let total_size = response.content_length().unwrap_or(0) + offset;
        progress.total_downloaded.store(offset, Ordering::SeqCst);
        progress.retry_attempt_bytes.store(offset, Ordering::SeqCst);

        if reporter.is_none() {
            let state = DownloadState {
                id: self.task_id.clone(),
                kind: TaskKind::Runtime,
                title: self.title.clone(),
                total_chunks: 0,
                total_mb: total_size as f32 / (1024.0 * 1024.0),
                download_url: Some(self.download_url.clone()),
                archive_type: Some(self.archive_type.clone()),
                runtime_kind: Some(self.runtime_kind.clone()),
                runtime_version: Some(self.version.clone()),
                import_source: None,
                import_delete: false,
            };
            let _ = state.save(tmp_dir);
            *reporter = Some(
                Reporter {
                    app: self.app.clone(),
                    id: self.task_id.clone(),
                    kind: TaskKind::Runtime,
                    title: self.title.clone(),
                    metric: Metric::Bytes(total_size),
                }
                .spawn(progress.clone(), control.clone()),
            );
        }

        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(!truncate)
            .truncate(truncate)
            .open(archive_path)
            .await
            .map_err(fail)?;

        let result: Result<(), JobError> = async {
            while let Some(chunk) = interruptible(control, response.chunk()).await?.map_err(retryable)? {
                file.write_all(&chunk).await.map_err(fail)?;
                let chunk_len = chunk.len() as u64;
                progress.net_bytes_interval.fetch_add(chunk_len, Ordering::SeqCst);
                progress.disk_bytes_interval.fetch_add(chunk_len, Ordering::SeqCst);
                progress.total_downloaded.fetch_add(chunk_len, Ordering::SeqCst);
                limiter.throttle(chunk_len, control).await?;
            }
            Ok(())
        }
        .await;
        // What arrived stays in the file, also when paused: the next attempt continues there
        let _ = file.flush().await;
        result
    }

    /// Helper Method: Sends the end event and cleans up
    ///
    /// # Arguments
    /// * `outcome` - how the job ended
    async fn finish(&self, outcome: Outcome) {
        match outcome {
            Outcome::Completed => {
                let _ = tokio::fs::remove_dir_all(self.tmp_dir()).await;
                let store = self.app.state::<ConfigStore>();

                let setups = self.setups.lock().map(|setups| setups.clone()).unwrap_or_default();
                let _ = store.mark_runtime_installed(
                    &self.scope,
                    &self.task_id,
                    &self.runtime_name,
                    &self.runtime_kind,
                    &self.version,
                    &self.download_url,
                    setups,
                );
                emit_lifecycle(&self.app, "download-complete", &self.task_id, TaskKind::Runtime, None);
            }
            Outcome::Paused => {
                emit_lifecycle(&self.app, "download-paused", &self.task_id, TaskKind::Runtime, None);
            }
            Outcome::Cancelled => {
                remove_task_data(&self.scope, &self.task_id, TaskKind::Runtime);
                emit_lifecycle(&self.app, "download-cancelled", &self.task_id, TaskKind::Runtime, None);
            }
            Outcome::Failed(message) => {
                emit_lifecycle(
                    &self.app,
                    "download-error",
                    &self.task_id,
                    TaskKind::Runtime,
                    Some(&message),
                );
            }
        }
    }
}


/// What the workers of one game download share
struct Shared {
    client: reqwest::Client,
    server_url: String,
    game_id: String,
    token: String,
    tmp_dir: PathBuf,
    target_dir: PathBuf,
    limiter: RateLimiter,
    settings: watch::Receiver<LiveSettings>,
    queue: Queue,
    cursor: Cursor,
    /// Chunks completely in `tmp_dir` whose group is not extracted yet: a group handed back by a retiring worker
    /// does not load them again
    fetched: Mutex<HashSet<String>>,
    progress: Arc<ProgressState>,
    control: watch::Receiver<Control>,
    /// `RETRY_DELAYS_SECS` in units of `retry_unit`, one second, shorter in tests
    retry_delays: Vec<u64>,
    retry_unit: Duration,
    source: ChunkSource,
    /// SHA-256, hex per chunk name from the manifest, imported chunks are checked against it
    hashes: HashMap<String, String>,
}

/// Token bucket whose rate is read from the live settings on every use, so a changed limit applies at once
/// (0 = unlimited: no waiting, no debt)
struct RateLimiter {
    settings: watch::Receiver<LiveSettings>,
    bucket: tokio::sync::Mutex<Bucket>,
}

/// Tokens of the rate limiter
struct Bucket {
    tokens: f64,
    refilled_at: Instant,
}

impl RateLimiter {
    fn new(settings: watch::Receiver<LiveSettings>) -> Self {
        Self {
            settings,
            bucket: tokio::sync::Mutex::new(Bucket { tokens: 0.0, refilled_at: Instant::now() }),
        }
    }

    /// Helper Method: Adds tokens for the time passed
    ///
    /// # Arguments
    /// * `bucket` - bucket to fill
    ///
    /// # Returns
    /// Rate in bytes per second, 0 unlimited
    fn refill(&self, bucket: &mut Bucket) -> f64 {
        let rate = self.settings.borrow().speed_limit as f64;
        let now = Instant::now();
        let elapsed = now.duration_since(bucket.refilled_at).as_secs_f64();
        bucket.refilled_at = now;
        // At most one second of burst, without a limit nothing is owed
        bucket.tokens = if rate > 0.0 { (bucket.tokens + elapsed * rate).min(rate) } else { 0.0 };
        rate
    }

    /// Helper Method: Waits until the bytes are allowed
    ///
    /// # Arguments
    /// * `bytes` - bytes read
    async fn consume(&self, bytes: u64) {
        let mut bucket = self.bucket.lock().await;
        if self.refill(&mut bucket) > 0.0 {
            bucket.tokens -= bytes as f64;
        }
    }

    /// Helper Method: How long the debt still takes to pay off at the current rate
    ///
    /// # Returns
    /// Duration
    async fn wait_time(&self) -> Duration {
        let mut bucket = self.bucket.lock().await;
        let rate = self.refill(&mut bucket);
        if rate <= 0.0 || bucket.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-bucket.tokens / rate)
        }
    }

    /// Helper Method: Takes `bytes` and waits until they fit the limit. Waits in slices that look at the current rate again, so
    /// lifting or raising the limit ends the wait early
    ///
    /// # Arguments
    /// * `bytes` - u64
    /// * `control` - &watch::Receiver<Control>
    ///
    /// # Returns
    /// Result<(), JobError>
    ///
    /// # Errors
    /// Err with the reason when it fails
    async fn throttle(&self, bytes: u64, control: &watch::Receiver<Control>) -> Result<(), JobError> {
        self.consume(bytes).await;
        loop {
            let wait = self.wait_time().await;
            if wait.is_zero() {
                return Ok(());
            }
            interruptible(control, tokio::time::sleep(wait.min(Duration::from_millis(THROTTLE_SLICE_MS)))).await?;
        }
    }
}

type Queue = Arc<tokio::sync::Mutex<VecDeque<Vec<String>>>>;
type Cursor = Arc<tokio::sync::Mutex<tokio::fs::File>>;

/// Helper Method: Worker `index` of the pool: takes groups, the chunks of one archive from the queue, loads and extracts them
/// It retires when the thread setting drops to `index` or below, handing its unfinished group back
///
/// # Arguments
/// * `index` - usize
/// * `ctx` - Arc<Shared>
///
/// # Returns
/// Result<(), JobError>
///
/// # Errors
/// Err with the reason when it fails
async fn worker(index: usize, ctx: Arc<Shared>) -> Result<(), JobError> {
    let retired = || index >= ctx.settings.borrow().workers;

    loop {
        if *ctx.control.borrow() != Control::Run {
            return Err(JobError::Interrupted);
        }
        if retired() {
            return Ok(());
        }

        let group = match ctx.queue.lock().await.pop_front() {
            Some(group) => group,
            None => return Ok(()),
        };

        let mut group_paths = Vec::with_capacity(group.len());
        for chunk_name in &group {
            if let ChunkSource::Folder { dir, .. } = &ctx.source {
                // Imported chunks are read in place
                group_paths.push(dir.join(chunk_name));
                continue;
            }
            let chunk_path = ctx.tmp_dir.join(chunk_name);
            group_paths.push(chunk_path.clone());
            if ctx.fetched.lock().unwrap().contains(chunk_name) {
                continue;
            }
            if retired() {
                ctx.queue.lock().await.push_front(group.clone());
                return Ok(());
            }

            let fetched = with_retries(
                &format!("Chunk {}", chunk_name),
                &ctx.retry_delays,
                ctx.retry_unit,
                &ctx.control,
                Some(&ctx.progress),
                || fetch_chunk(&ctx, chunk_name, &chunk_path),
            )
            .await;
            if let Err(error) = fetched {
                if matches!(error, JobError::Failed(_)) {
                    ctx.queue.lock().await.clear();
                }
                return Err(error);
            }
            ctx.fetched.lock().unwrap().insert(chunk_name.clone());
        }

        if *ctx.control.borrow() != Control::Run {
            return Err(JobError::Interrupted);
        }

        let target_dir = ctx.target_dir.clone();
        let paths = group_paths.clone();
        let extract_progress = ctx.progress.clone();
        let importing = matches!(ctx.source, ChunkSource::Folder { .. });
        let extract = tokio::task::spawn_blocking(move || {
            let mut stream = ChunkStream::new(paths)?;
            if importing {
                // Imports have no download step: reading the chunks is the progress, and they are checked
                stream.hash_and_count(extract_progress.clone());
            }
            extract_group(stream, &target_dir, extract_progress)
        })
            .await
            .map_err(fail)?;

        let digests = match extract {
            Ok(digests) => digests,
            Err(error) => {
                ctx.queue.lock().await.clear();
                return Err(JobError::Failed(format!("Extraction failed: {}", error)));
            }
        };
        if importing {
            if let Err(message) = verify_digests(&group, &digests, &ctx.hashes) {
                ctx.queue.lock().await.clear();
                return Err(JobError::Failed(message));
            }
        }

        ctx.progress.units_completed.fetch_add(group.len(), Ordering::SeqCst);

        // Download size of each chunk for the resume cursor, read before the chunks are deleted
        let mut chunk_bytes = Vec::with_capacity(group_paths.len());
        for path in &group_paths {
            chunk_bytes.push(tokio::fs::metadata(path).await.map(|meta| meta.len()).unwrap_or(0));
        }

        let mut cursor = ctx.cursor.lock().await;
        {
            let mut fetched = ctx.fetched.lock().unwrap();
            for chunk_name in &group {
                fetched.remove(chunk_name);
            }
        }
        for (chunk_name, bytes) in group.iter().zip(chunk_bytes) {
            match &ctx.source {
                ChunkSource::Server => {
                    let _ = tokio::fs::remove_file(ctx.tmp_dir.join(chunk_name)).await;
                }
                ChunkSource::Folder { dir, delete_after: true } => {
                    let _ = tokio::fs::remove_file(dir.join(chunk_name)).await;
                }
                ChunkSource::Folder { .. } => {}
            }
            let _ = cursor.write_all(format!("{} {}\n", chunk_name, bytes).as_bytes()).await;
        }
        let _ = cursor.flush().await;
    }
}

/// Helper Method: One attempt to load a chunk into `chunk_path`. A broken connection / timeout is retryable, the bytes of the
/// failed attempt are taken off the progress again, the next attempt starts the chunk over
///
/// # Arguments
/// * `ctx` - &Shared
/// * `chunk_name` - &str
/// * `chunk_path` - &PathBuf
///
/// # Returns
/// Result<(), JobError>
///
/// # Errors
/// Err with the reason when it fails
async fn fetch_chunk(ctx: &Shared, chunk_name: &str, chunk_path: &PathBuf) -> Result<(), JobError> {
    let url = format!(
        "{}/api/gm/game/download/{}/chunk/{}",
        ctx.server_url, ctx.game_id, chunk_name
    );
    let request = ctx
        .client
        .get(&url)
        .header("Authorization", format!("Bearer {}", ctx.token))
        .send();
    let mut response = interruptible(&ctx.control, request).await?.map_err(retryable)?;
    if !response.status().is_success() {
        return Err(status_error(response.status(), &format!("chunk {}", chunk_name)));
    }

    let mut file = tokio::fs::File::create(chunk_path).await.map_err(fail)?;
    let mut received = 0u64;
    let result: Result<(), JobError> = async {
        while let Some(bytes) = interruptible(&ctx.control, response.chunk()).await?.map_err(retryable)? {
            file.write_all(&bytes).await.map_err(fail)?;
            let len = bytes.len() as u64;
            received += len;
            ctx.progress.net_bytes_interval.fetch_add(len, Ordering::SeqCst);
            ctx.progress.total_downloaded.fetch_add(len, Ordering::SeqCst);
            ctx.limiter.throttle(len, &ctx.control).await?;
        }
        file.flush().await.map_err(fail)
    }
    .await;

    if result.is_err() {
        ctx.progress.total_downloaded.fetch_sub(received, Ordering::SeqCst);
    }
    result
}

/// The chunks of one archive read as one stream, optionally computes each chunk's SHA-256 and counts the bytes read
/// as progress, imports
struct ChunkStream {
    paths: Vec<PathBuf>,
    index: usize,
    current: Option<std::fs::File>,
    hasher: Option<sha2::Sha256>,
    digests: Vec<String>,
    progress: Option<Arc<ProgressState>>,
}

impl ChunkStream {
    fn new(paths: Vec<PathBuf>) -> std::io::Result<Self> {
        let mut reader = Self {
            paths,
            index: 0,
            current: None,
            hasher: None,
            digests: Vec::new(),
            progress: None,
        };
        reader.open_next()?;
        Ok(reader)
    }

    /// Helper Method: Hashes and counts what is read from now on
    ///
    /// # Arguments
    /// * `progress` - shared counters
    fn hash_and_count(&mut self, progress: Arc<ProgressState>) {
        use sha2::Digest;
        self.hasher = Some(sha2::Sha256::new());
        self.progress = Some(progress);
    }

    /// Helper Method: Opens the next chunk file
    ///
    /// # Returns
    /// Ok when opened or at the end
    ///
    /// # Errors
    /// io error when opening fails
    fn open_next(&mut self) -> std::io::Result<()> {
        self.current = match self.paths.get(self.index) {
            Some(path) => {
                self.index += 1;
                Some(std::fs::File::open(path)?)
            }
            None => None,
        };
        Ok(())
    }

    /// Helper Method: Reads whatever the archive reader left, tar stops at its end marker, so every chunk is hashed completely
    ///
    /// # Returns
    /// std::io::Result<Vec<String>>
    ///
    /// # Errors
    /// Err with the reason when it fails
    fn finish(mut self) -> std::io::Result<Vec<String>> {
        std::io::copy(&mut self, &mut std::io::sink())?;
        Ok(self.digests)
    }
}

impl Read for ChunkStream {
    /// Reads across the chunk files, hashes every chunk
    ///
    /// # Arguments
    /// * `buf` - target buffer
    ///
    /// # Returns
    /// Bytes read, 0 at the end
    ///
    /// # Errors
    /// io error of the files
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        loop {
            let Some(file) = self.current.as_mut() else {
                return Ok(0);
            };
            match file.read(buf)? {
                0 => {
                    if let Some(hasher) = self.hasher.as_mut() {
                        let digest = std::mem::replace(hasher, sha2::Sha256::new()).finalize();
                        self.digests.push(digest.iter().map(|b| format!("{:02x}", b)).collect());
                    }
                    self.open_next()?;
                    if self.current.is_none() {
                        return Ok(0);
                    }
                }
                read => {
                    if let Some(hasher) = self.hasher.as_mut() {
                        hasher.update(&buf[..read]);
                    }
                    if let Some(progress) = &self.progress {
                        progress.net_bytes_interval.fetch_add(read as u64, Ordering::SeqCst);
                        progress.total_downloaded.fetch_add(read as u64, Ordering::SeqCst);
                    }
                    return Ok(read);
                }
            }
        }
    }
}

/// Helper Method: Extracts one archive, gzip'd tar into `target_dir` and returns the chunks' digests, empty when not hashing
///
/// # Arguments
/// * `stream` - ChunkStream
/// * `target_dir` - &std::path::Path
/// * `progress` - Arc<ProgressState>
///
/// # Returns
/// std::io::Result<Vec<String>>
///
/// # Errors
/// Err with the reason when it fails
fn extract_group(stream: ChunkStream, target_dir: &std::path::Path, progress: Arc<ProgressState>) -> std::io::Result<Vec<String>> {
    let decompressed = flate2::read::GzDecoder::new(stream);
    let counted = CountingReader { inner: decompressed, progress };
    let mut archive = tar::Archive::new(counted);
    archive.unpack(target_dir)?;
    let mut decoder = archive.into_inner().inner;
    std::io::copy(&mut decoder, &mut std::io::sink())?;
    decoder.into_inner().finish()
}

/// Helper Method: Compares the digests of a group's chunks with the manifest
///
/// # Arguments
/// * `group` - &[String]
/// * `digests` - &[String]
/// * `hashes` - &HashMap<String, String>
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
fn verify_digests(group: &[String], digests: &[String], hashes: &HashMap<String, String>) -> Result<(), String> {
    for (index, chunk) in group.iter().enumerate() {
        let Some(expected) = hashes.get(chunk) else { continue };
        match digests.get(index) {
            Some(actual) if actual.eq_ignore_ascii_case(expected) => {}
            Some(_) => return Err(format!("Chunk {} is damaged (SHA-256 does not match the manifest)", chunk)),
            None => return Err(format!("Chunk {} could not be read completely", chunk)),
        }
    }
    Ok(())
}

/// Helper Method: SHA-256 per chunk name, `<hash>  <name>` lines, lines without a hash are skipped
///
/// # Arguments
/// * `manifest` - &str
///
/// # Returns
/// HashMap<String, String>
fn manifest_hashes(manifest: &str) -> HashMap<String, String> {
    manifest
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let name = parts.last()?;
            (hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())).then(|| (name.to_string(), hash.to_lowercase()))
        })
        .collect()
}

/// Helper Method: Before an import starts: every chunk still to extract is in the folder with the manifest's size class, non-empty
///
/// # Arguments
/// * `dir` - &std::path::Path
/// * `pending` - &VecDeque<Vec<String>>
/// * `hashes` - &HashMap<String, String>
///
/// # Returns
/// Result<(), JobError>
///
/// # Errors
/// Err with the reason when it fails
fn check_import_folder(dir: &std::path::Path, pending: &VecDeque<Vec<String>>, hashes: &HashMap<String, String>) -> Result<(), JobError> {
    let missing: Vec<&String> = pending
        .iter()
        .flatten()
        .filter(|chunk| !dir.join(chunk).is_file())
        .collect();
    if !missing.is_empty() {
        return Err(JobError::Failed(format!(
            "{} chunk(s) missing in {} (e.g. {})",
            missing.len(),
            dir.display(),
            missing[0]
        )));
    }
    if hashes.is_empty() {
        eprintln!("[DownloadManager] import from {}: manifest has no checksums, chunks are not verified", dir.display());
    }
    Ok(())
}

/// Reader counting the bytes for the progress
struct CountingReader<R: Read> {
    inner: R,
    progress: Arc<ProgressState>,
}

impl<R: Read> Read for CountingReader<R> {
    /// Reads and counts
    ///
    /// # Arguments
    /// * `buf` - target buffer
    ///
    /// # Returns
    /// Bytes read
    ///
    /// # Errors
    /// io error of the inner reader
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buf)?;
        if read > 0 {
            self.progress
                .disk_bytes_interval
                .fetch_add(read as u64, Ordering::SeqCst);
        }
        Ok(read)
    }
}
#[cfg(test)]
#[path = "../../tests/library/download_test.rs"]
mod tests;
