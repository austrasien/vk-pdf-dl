use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use reqwest::blocking::{Client, Response};
use reqwest::header::{HeaderMap, HeaderValue, LOCATION, USER_AGENT};
use reqwest::redirect::Policy;
use url::Url;

use crate::models::{clean_pdf_title, DownloadJob, DownloadStatus, PdfItem};

/// Max workers in the pool (slider upper bound).
pub const PARALLEL_MAX: usize = 10;
pub const PARALLEL_DEFAULT: usize = 3;

const USER_AGENT_STR: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";

#[derive(Debug, Clone)]
pub struct ProgressUpdate {
    pub id: u64,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub status: DownloadStatus,
    pub error: Option<String>,
    #[allow(dead_code)]
    pub dest: Option<PathBuf>,
}

pub enum DownloadEvent {
    Progress(ProgressUpdate),
}

/// How a job ended when no error occurred.
enum JobOutcome {
    Done { downloaded: u64, total: Option<u64> },
    Paused { downloaded: u64, total: Option<u64> },
}

pub struct DownloadQueue {
    next_id: AtomicU64,
    job_tx: Sender<DownloadJob>,
    event_rx: Mutex<Receiver<DownloadEvent>>,
    download_dir: Mutex<PathBuf>,
    running: AtomicBool,
    parallel_limit: AtomicUsize,
    active: AtomicUsize,
    cancelled: Mutex<HashSet<u64>>,
    /// Optional `Cookie` header (`remixsid=…`) — VK often hides CDN URLs without it.
    vk_cookies: Mutex<Option<String>>,
}

impl DownloadQueue {
    pub fn start(download_dir: PathBuf) -> Arc<Self> {
        let _ = fs::create_dir_all(&download_dir);
        let (job_tx, job_rx) = mpsc::channel::<DownloadJob>();
        let (event_tx, event_rx) = mpsc::channel::<DownloadEvent>();
        let job_rx = Arc::new(Mutex::new(job_rx));

        let queue = Arc::new(Self {
            next_id: AtomicU64::new(1),
            job_tx,
            event_rx: Mutex::new(event_rx),
            download_dir: Mutex::new(download_dir),
            running: AtomicBool::new(true),
            parallel_limit: AtomicUsize::new(PARALLEL_DEFAULT),
            active: AtomicUsize::new(0),
            cancelled: Mutex::new(HashSet::new()),
            vk_cookies: Mutex::new(None),
        });

        for _ in 0..PARALLEL_MAX {
            let job_rx = Arc::clone(&job_rx);
            let event_tx = event_tx.clone();
            let running = Arc::clone(&queue);
            thread::Builder::new()
                .name("vk-dl-worker".into())
                .spawn(move || worker_loop(job_rx, event_tx, running))
                .expect("spawn download worker");
        }

        queue
    }

    pub fn download_dir(&self) -> PathBuf {
        self.download_dir.lock().clone()
    }

    pub fn set_download_dir(&self, path: PathBuf) {
        let _ = fs::create_dir_all(&path);
        *self.download_dir.lock() = path;
    }

    pub fn parallel_limit(&self) -> usize {
        self.parallel_limit.load(Ordering::SeqCst).clamp(1, PARALLEL_MAX)
    }

    pub fn set_parallel_limit(&self, n: usize) {
        let n = n.clamp(1, PARALLEL_MAX);
        self.parallel_limit.store(n, Ordering::SeqCst);
    }

    pub fn set_vk_cookies(&self, cookies: Option<String>) {
        let cleaned = cookies.and_then(|s| {
            let t = s.trim().to_string();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        });
        *self.vk_cookies.lock() = cleaned;
    }

    pub fn vk_cookies(&self) -> Option<String> {
        self.vk_cookies.lock().clone()
    }

    pub fn enqueue(&self, series_title: &str, items: &[PdfItem]) -> Vec<DownloadJob> {
        let series_dir = self
            .download_dir()
            .join(sanitize_series_dirname(series_title));
        let _ = fs::create_dir_all(&series_dir);

        let mut jobs = Vec::with_capacity(items.len());
        for item in items {
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            let filename = unique_filename(&series_dir, &suggest_filename(item));
            let dest = series_dir.join(&filename);
            let job = DownloadJob {
                id,
                title: item.title.clone(),
                url: item.url.clone(),
                dest,
                status: DownloadStatus::Queued,
                downloaded: 0,
                total: None,
                error: None,
            };
            let _ = self.job_tx.send(job.clone());
            jobs.push(job);
        }
        jobs
    }

    /// Re-send an existing job (same id, same dest) for retry or resume-from-`.part`.
    pub fn requeue(&self, job: DownloadJob) {
        self.cancelled.lock().remove(&job.id);
        if let Some(parent) = job.dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = self.job_tx.send(job);
    }

    /// Ask a queued or running job to stop; it will emit `Paused` and keep its `.part`.
    pub fn cancel_job(&self, id: u64) {
        self.cancelled.lock().insert(id);
    }

    fn is_cancelled(&self, id: u64) -> bool {
        self.cancelled.lock().contains(&id)
    }

    fn clear_cancel(&self, id: u64) {
        self.cancelled.lock().remove(&id);
    }

    pub fn try_recv(&self) -> Option<DownloadEvent> {
        self.event_rx.lock().try_recv().ok()
    }

    #[allow(dead_code)]
    pub fn shutdown(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    fn try_acquire_slot(&self) -> bool {
        let limit = self.parallel_limit();
        let cur = self.active.load(Ordering::SeqCst);
        if cur >= limit {
            return false;
        }
        self.active
            .compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    fn release_slot(&self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

fn worker_loop(
    job_rx: Arc<Mutex<Receiver<DownloadJob>>>,
    event_tx: Sender<DownloadEvent>,
    queue: Arc<DownloadQueue>,
) {
    while queue.running.load(Ordering::SeqCst) {
        let job = {
            let rx = job_rx.lock();
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(j) => j,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        };

        // Stop requested while still waiting in the queue
        if queue.is_cancelled(job.id) {
            queue.clear_cancel(job.id);
            let _ = event_tx.send(DownloadEvent::Progress(ProgressUpdate {
                id: job.id,
                downloaded: part_len(&job.dest),
                total: None,
                status: DownloadStatus::Paused,
                error: None,
                dest: Some(job.dest.clone()),
            }));
            continue;
        }

        // Wait until under the user-selected parallel limit
        while queue.running.load(Ordering::SeqCst) && !queue.try_acquire_slot() {
            thread::sleep(Duration::from_millis(40));
        }
        if !queue.running.load(Ordering::SeqCst) {
            break;
        }

        // Pick up a browser session if nothing was set yet (or cache was empty).
        if queue.vk_cookies().is_none() {
            if let Some(c) = crate::browser_cookies::discover_vk_cookie_header() {
                queue.set_vk_cookies(Some(c));
            }
        }

        let client = match build_client(queue.vk_cookies().as_deref()) {
            Ok(c) => c,
            Err(e) => {
                queue.release_slot();
                let _ = event_tx.send(DownloadEvent::Progress(ProgressUpdate {
                    id: job.id,
                    downloaded: part_len(&job.dest),
                    total: None,
                    status: DownloadStatus::Failed,
                    error: Some(format!("http:{e}")),
                    dest: Some(job.dest.clone()),
                }));
                continue;
            }
        };

        let _ = event_tx.send(DownloadEvent::Progress(ProgressUpdate {
            id: job.id,
            downloaded: part_len(&job.dest),
            total: None,
            status: DownloadStatus::Running,
            error: None,
            dest: Some(job.dest.clone()),
        }));

        let result = match download_with_retries(&client, &job, &event_tx, &queue) {
            Err(code) if code == "vk_login_required" => {
                // Stale cache: re-read Brave/Chrome/Firefox and retry once.
                if let Some(fresh) = crate::browser_cookies::refresh_from_browsers() {
                    queue.set_vk_cookies(Some(fresh));
                    match build_client(queue.vk_cookies().as_deref()) {
                        Ok(c2) => download_one(&c2, &job, &event_tx, &queue),
                        Err(e) => Err(format!("http:{e}")),
                    }
                } else {
                    Err(code)
                }
            }
            other => other,
        };

        let update = match result {
            Ok(JobOutcome::Done { downloaded, total }) => ProgressUpdate {
                id: job.id,
                downloaded,
                total: total.or(Some(downloaded)),
                status: DownloadStatus::Done,
                error: None,
                dest: Some(job.dest.clone()),
            },
            Ok(JobOutcome::Paused { downloaded, total }) => ProgressUpdate {
                id: job.id,
                downloaded,
                total,
                status: DownloadStatus::Paused,
                error: None,
                dest: Some(job.dest.clone()),
            },
            Err(code) => ProgressUpdate {
                id: job.id,
                downloaded: part_len(&job.dest),
                total: None,
                status: DownloadStatus::Failed,
                error: Some(code),
                dest: Some(job.dest.clone()),
            },
        };
        queue.clear_cancel(job.id);
        let _ = event_tx.send(DownloadEvent::Progress(update));

        queue.release_slot();
    }
}

fn part_path_for(dest: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part", dest.display()))
}

fn part_len(dest: &Path) -> u64 {
    fs::metadata(part_path_for(dest)).map(|m| m.len()).unwrap_or(0)
}

fn build_client(cookies: Option<&str>) -> Result<Client, reqwest::Error> {
    // Match `vk_board_client`: a rich `Accept` makes VK serve a login shell.
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_STR));
    headers.insert(
        reqwest::header::ACCEPT_LANGUAGE,
        HeaderValue::from_static("fr-FR,fr;q=0.9,en;q=0.8,ru;q=0.7"),
    );

    // Redirects are still followed by hand (`get_follow`), but cookies go through a
    // jar so the ones VK sets during its `role=fast` re-login are sent back.
    let mut builder = Client::builder()
        .default_headers(headers)
        .timeout(Duration::from_secs(300))
        .redirect(Policy::none());
    if let Some(jar) = crate::vk::cookie_jar(cookies) {
        builder = builder.cookie_provider(jar);
    }
    builder.build()
}

/// GET with manual redirect following. Maps VK login walls to `vk_login_required`.
fn get_follow(
    client: &Client,
    url: &str,
    referer: &str,
) -> Result<Response, String> {
    get_follow_with_range(client, url, referer, 0)
}

fn get_follow_with_range(
    client: &Client,
    url: &str,
    referer: &str,
    range_from: u64,
) -> Result<Response, String> {
    let mut current = url.to_string();
    let mut referer = referer.to_string();
    let mut login_hops = 0usize;
    for _ in 0..16 {
        let mut req = client
            .get(&current)
            .header(reqwest::header::REFERER, &referer);
        if range_from > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={range_from}-"));
        }
        let resp = req.send().map_err(map_reqwest_err)?;
        let status = resp.status();
        if !status.is_redirection() {
            return Ok(resp);
        }
        let loc = resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "http:redirect without Location".to_string())?;
        let next = normalize_redirect_location(&current, loc)?;
        if is_vk_login_url(&next) {
            // VK refreshes a stale remixsid via login.vk.ru (`role=fast`) and
            // login.php?act=slogin, then bounces back to the original URL. Let
            // that round-trip happen; anything else is a real login wall.
            login_hops += 1;
            if !is_vk_fast_relogin(&next) || login_hops > 4 {
                return Err("vk_login_required".into());
            }
        } else if is_vk_login_url(&current) && is_vk_home(&next) {
            // Fast re-login failed: VK dropped the session and sends us home.
            return Err("vk_login_required".into());
        }
        referer = current;
        current = next;
    }
    Err("http:too many redirects".into())
}

fn normalize_redirect_location(base: &str, loc: &str) -> Result<String, String> {
    let loc = loc.trim();
    if loc.starts_with("https://") || loc.starts_with("http://") {
        return Ok(loc.to_string());
    }
    if let Some(rest) = loc.strip_prefix("//") {
        return Ok(format!("https://{rest}"));
    }
    // VK sometimes emits a host-like Location without a scheme (`login.vk.ru/…`).
    // reqwest's auto-follow then blows up with "error following redirect".
    if looks_like_host_relative(loc) {
        return Ok(format!("https://{loc}"));
    }
    let base_url = Url::parse(base).map_err(|e| format!("http:{e}"))?;
    base_url
        .join(loc)
        .map(|u| u.to_string())
        .map_err(|e| format!("http:{e}"))
}

fn looks_like_host_relative(loc: &str) -> bool {
    let host = loc.split('/').next().unwrap_or("");
    if host.is_empty() || host.contains(' ') || !host.contains('.') {
        return false;
    }
    host.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        && host.split('.').count() >= 2
}

fn is_vk_login_url(url: &str) -> bool {
    let Ok(u) = Url::parse(url) else {
        let lower = url.to_ascii_lowercase();
        return lower.contains("login.vk.") || lower.contains("/login");
    };
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    host == "login.vk.ru"
        || host == "login.vk.com"
        || host.ends_with(".login.vk.ru")
        || host.ends_with(".login.vk.com")
        || ((host == "vk.ru" || host == "vk.com" || host == "m.vk.ru" || host == "m.vk.com")
            && u.path().to_ascii_lowercase().starts_with("/login"))
}

/// `login.vk.ru/?role=fast…` and `login.php?act=slogin&role=fast…` hops.
fn is_vk_fast_relogin(url: &str) -> bool {
    let Ok(u) = Url::parse(url) else {
        return false;
    };
    u.query_pairs()
        .any(|(k, v)| k == "role" && (v == "fast" || v == "fast_return"))
}

fn is_vk_home(url: &str) -> bool {
    let Ok(u) = Url::parse(url) else {
        return false;
    };
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    matches!(host.as_str(), "vk.ru" | "vk.com" | "m.vk.ru" | "m.vk.com")
        && matches!(u.path(), "" | "/" | "/feed")
}

/// Delays before each automatic retry of a transient network failure.
const RETRY_DELAYS_SECS: [u64; 3] = [3, 10, 30];

/// Network hiccups and VK CDN 5xx are often temporary (they cluster when several
/// big files download in parallel). Client errors (4xx) and disk errors are not.
fn is_transient(code: &str) -> bool {
    code.starts_with("http:") && !code.contains("client error")
}

/// `download_one`, retried (resuming from the `.part`) on transient failures.
fn download_with_retries(
    client: &Client,
    job: &DownloadJob,
    event_tx: &Sender<DownloadEvent>,
    queue: &Arc<DownloadQueue>,
) -> Result<JobOutcome, String> {
    let mut attempt = 0usize;
    loop {
        match download_one(client, job, event_tx, queue) {
            Err(code) if is_transient(&code) && attempt < RETRY_DELAYS_SECS.len() => {
                let wait = Duration::from_secs(RETRY_DELAYS_SECS[attempt]);
                attempt += 1;
                let start = std::time::Instant::now();
                while start.elapsed() < wait {
                    if queue.is_cancelled(job.id) || !queue.running.load(Ordering::SeqCst) {
                        return Err(code);
                    }
                    thread::sleep(Duration::from_millis(200));
                }
            }
            other => return other,
        }
    }
}

fn download_one(
    client: &Client,
    job: &DownloadJob,
    event_tx: &Sender<DownloadEvent>,
    queue: &Arc<DownloadQueue>,
) -> Result<JobOutcome, String> {
    let part_path = part_path_for(&job.dest);

    if let Some(parent) = part_path.parent() {
        fs::create_dir_all(parent).map_err(io_err)?;
    }

    // Resume when a previous attempt left bytes behind.
    let existing = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    let mut resp = open_pdf(client, &job.url, existing)?;
    let status = resp.status();

    // Server says the requested range is past the end: the `.part` already holds everything.
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && existing > 0 {
        if content_range_total(&resp) != Some(existing) {
            return Err("http:invalid range".into());
        }
        fs::rename(&part_path, &job.dest).map_err(io_err)?;
        return Ok(JobOutcome::Done {
            downloaded: existing,
            total: Some(existing),
        });
    }

    let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT && existing > 0;
    if resumed {
        let range = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if !range.starts_with(&format!("bytes {existing}-")) {
            return Err("http:invalid range".into());
        }
    }
    resp = resp.error_for_status().map_err(http_err)?;

    let ctype = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let (mut file, mut downloaded) = if resumed {
        let f = OpenOptions::new()
            .append(true)
            .open(&part_path)
            .map_err(io_err)?;
        (f, existing)
    } else {
        // 200 (or no part yet): the server ignored our Range, start over.
        (File::create(&part_path).map_err(io_err)?, 0)
    };

    let body_len = resp.content_length();
    let total = if resumed {
        content_range_total(&resp).or_else(|| body_len.map(|n| n + existing))
    } else {
        body_len
    };

    let mut buf = [0u8; 64 * 1024];
    let mut last_emit = downloaded;
    // A resumed body starts mid-file, so `%PDF` is only expected on a fresh download.
    let mut checked_magic = resumed;

    loop {
        if queue.is_cancelled(job.id) {
            let _ = file.flush();
            drop(file);
            return Ok(JobOutcome::Paused { downloaded, total });
        }

        // A failed read here is the network dropping mid-transfer, not the disk.
        let n = resp.read(&mut buf).map_err(|e| format!("http:{e}"))?;
        if n == 0 {
            break;
        }

        if !checked_magic {
            checked_magic = true;
            if !looks_like_pdf(&buf[..n], &ctype) {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Err("html_instead_of_pdf".into());
            }
        }

        file.write_all(&buf[..n]).map_err(io_err)?;
        downloaded += n as u64;

        if downloaded - last_emit >= 256 * 1024 || total.map(|t| downloaded >= t).unwrap_or(false)
        {
            last_emit = downloaded;
            let _ = event_tx.send(DownloadEvent::Progress(ProgressUpdate {
                id: job.id,
                downloaded,
                total,
                status: DownloadStatus::Running,
                error: None,
                dest: Some(job.dest.clone()),
            }));
        }
    }

    if downloaded == 0 {
        drop(file);
        let _ = fs::remove_file(&part_path);
        return Err("empty_file".into());
    }

    file.flush().map_err(io_err)?;
    drop(file);
    fs::rename(&part_path, &job.dest).map_err(io_err)?;

    Ok(JobOutcome::Done { downloaded, total })
}

/// Stable error codes; the UI translates them via `Lang::download_error`.
fn io_err(e: std::io::Error) -> String {
    format!("io:{e}")
}

fn http_err(e: reqwest::Error) -> String {
    map_reqwest_err(e)
}

fn map_reqwest_err(e: reqwest::Error) -> String {
    format!("http:{e}")
}

/// CLI / debug: exercise the same download resolve path. Never prints cookie values.
pub fn probe_doc_download(doc_url: &str) -> String {
    let cookies = crate::browser_cookies::discover_vk_cookie_header();
    let mut out = String::new();
    out.push_str(&format!(
        "cookies={}\n",
        match &cookies {
            Some(c) => format!("yes len={} keys={}", c.len(), c.split(';').count()),
            None => "no".into(),
        }
    ));
    let client = match build_client(cookies.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            out.push_str(&format!("build_client_err={e}\n"));
            return out;
        }
    };
    out.push_str("client=ok redirect=manual\n");

    let viewer = absolute_doc_url(doc_url);
    match get_follow(&client, &viewer, "https://vk.ru/") {
        Ok(resp) => {
            out.push_str(&format!(
                "viewer status={} url_host={} url_path_len={} ctype={}\n",
                resp.status().as_u16(),
                resp.url().host_str().unwrap_or("?"),
                resp.url().path().len(),
                resp.headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
            ));
            if is_download_response(&resp) {
                out.push_str("viewer=direct_download\n");
                return out;
            }
            match resp.text() {
                Ok(html) => {
                    out.push_str(&format!(
                        "viewer bytes={} docUrl={} psv4={} err404={} login_wall={}\n",
                        html.len(),
                        html.contains("docUrl"),
                        html.contains("psv4"),
                        html.contains("err404"),
                        html_looks_like_login_wall(&html)
                    ));
                    if std::env::var_os("VK_PDF_DL_DUMP").is_some() {
                        let dump = std::path::Path::new("/tmp/vk-doc-viewer.html");
                        let _ = std::fs::write(dump, &html);
                        out.push_str(&format!("dumped {}\n", dump.display()));
                    }
                    for needle in [
                        "doc_url",
                        "userapi.com",
                        "Docs.",
                        "al_docs",
                        "docDownload",
                        "ajax.php",
                        "z=doc",
                        "page_doc",
                        "application/pdf",
                        "getDoc",
                        "docUrl\\u",
                        "\"url\":\"",
                        "viewer.js",
                        "doc_player",
                    ] {
                        let n = html.matches(needle).count();
                        if n > 0 {
                            out.push_str(&format!("  hit[{needle}]={n}\n"));
                        }
                    }
                    // Heuristic: collect interesting assignment-like snippets.
                    let mut interesting = 0u32;
                    for (i, _) in html.match_indices("http") {
                        if interesting >= 12 {
                            break;
                        }
                        let end = (i + 120).min(html.len());
                        let chunk = &html[i..end];
                        let lower = chunk.to_ascii_lowercase();
                        if lower.contains("pdf")
                            || lower.contains("doc")
                            || lower.contains("psv")
                            || lower.contains("userapi")
                            || lower.contains("download")
                        {
                            interesting += 1;
                            out.push_str(&format!(
                                "  urlish={}\n",
                                redact_long_tokens(&chunk.chars().take(100).collect::<String>())
                            ));
                        }
                    }
                    // Try direct dl=1 / api=1 on the same client.
                    for suffix in ["&dl=1", "?dl=1", "&api=1&no_preview=1", "?api=1&no_preview=1"] {
                        let u = if viewer.contains('?') && suffix.starts_with('?') {
                            format!("{viewer}&{}", &suffix[1..])
                        } else if !viewer.contains('?') && suffix.starts_with('&') {
                            format!("{viewer}?{}", &suffix[1..])
                        } else {
                            format!("{viewer}{suffix}")
                        };
                        match get_follow(&client, &u, &viewer) {
                            Ok(r) => {
                                let st = r.status().as_u16();
                                let ct = r
                                    .headers()
                                    .get(reqwest::header::CONTENT_TYPE)
                                    .and_then(|v| v.to_str().ok())
                                    .unwrap_or("")
                                    .to_string();
                                let bytes = r.bytes().unwrap_or_default();
                                let magic = bytes
                                    .get(..4)
                                    .map(|b| format!("{b:?}"))
                                    .unwrap_or_else(|| "-".into());
                                out.push_str(&format!(
                                    "  try {suffix} -> status={st} ctype={ct} magic={magic} len={}\n",
                                    bytes.len()
                                ));
                            }
                            Err(e) => out.push_str(&format!("  try {suffix} -> err={e}\n")),
                        }
                    }
                    if let Some(cdn) = extract_doc_url_from_viewer(&html) {
                        let cdn = ensure_dl_query(&cdn);
                        out.push_str(&format!(
                            "cdn host={} path_len={}\n",
                            Url::parse(&cdn)
                                .ok()
                                .and_then(|u| u.host_str().map(|s| s.to_string()))
                                .unwrap_or_else(|| "?".into()),
                            Url::parse(&cdn).map(|u| u.path().len()).unwrap_or(0)
                        ));
                        match get_follow(&client, &cdn, &viewer) {
                            Ok(r) => out.push_str(&format!(
                                "cdn_get status={} ctype={} bytes_hint={:?}\n",
                                r.status().as_u16(),
                                r.headers()
                                    .get(reqwest::header::CONTENT_TYPE)
                                    .and_then(|v| v.to_str().ok())
                                    .unwrap_or(""),
                                r.content_length()
                            )),
                            Err(e) => out.push_str(&format!("cdn_get_err={e}\n")),
                        }
                    } else {
                        out.push_str("cdn=none\n");
                        match open_pdf(&client, doc_url, 0) {
                            Ok(u) => out.push_str(&format!(
                                "resolve_ok host={}\n",
                                u.url().host_str().unwrap_or("?")
                            )),
                            Err(e) => out.push_str(&format!("resolve_err={e}\n")),
                        }
                    }
                }
                Err(e) => out.push_str(&format!("viewer_body_err={e}\n")),
            }
        }
        Err(e) => out.push_str(&format!("viewer_err={e}\n")),
    }
    out
}

fn redact_long_tokens(s: &str) -> String {
    let mut out = String::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, out: &mut String| {
        if cur.len() >= 18 {
            out.push('…');
        } else {
            out.push_str(cur);
        }
        cur.clear();
    };
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            cur.push(c);
        } else {
            flush(&mut cur, &mut out);
            out.push(c);
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// `Content-Range: bytes 100-999/1000` → `Some(1000)`.
fn content_range_total(resp: &reqwest::blocking::Response) -> Option<u64> {
    resp.headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit('/').next().map(|s| s.trim().to_string()))
        .and_then(|s| s.parse::<u64>().ok())
}

fn is_download_response(resp: &Response) -> bool {
    let mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "application/pdf" | "application/octet-stream" | "binary/octet-stream"
    ) || (mime.is_empty() && is_cdn_pdf_url(resp.url().as_str()))
}

// Keep the first binary response open so the progress loop consumes it directly.
fn open_pdf(client: &Client, doc_url: &str, existing: u64) -> Result<Response, String> {
    if is_cdn_pdf_url(doc_url) {
        return get_follow_with_range(client, &ensure_dl_query(doc_url), doc_url, existing);
    }

    // Session cookies are freshest on vk.ru; vk.com often 302s to login with the same jar.
    let viewer = absolute_doc_url(doc_url)
        .replacen("https://vk.com/", "https://vk.ru/", 1)
        .replacen("http://vk.com/", "https://vk.ru/", 1);
    let response = get_follow(client, &viewer, "https://vk.ru/")?
        .error_for_status()
        .map_err(http_err)?;
    if is_download_response(&response) {
        if existing == 0 {
            return Ok(response);
        }
        let direct = response.url().to_string();
        drop(response);
        return get_follow_with_range(client, &direct, &viewer, existing);
    }
    let html = response.text().map_err(http_err)?;

    if viewer_doc_url_is_blocked(&html) {
        return Err("vk_login_required".into());
    }
    if html_looks_like_login_wall(&html) {
        return Err("vk_login_required".into());
    }
    if html_doc_unavailable(&html) {
        return Err("no_doc_url".into());
    }

    // Prefer a CDN link that actually looks like a PDF (skip jpg/png previews).
    if let Some(cdn) = extract_doc_url_from_viewer(&html) {
        if cdn_looks_like_pdf(&cdn, &html) {
            return get_follow_with_range(client, &ensure_dl_query(&cdn), doc_url, existing);
        }
    }

    // Fallback: api=1&no_preview=1 often streams the real PDF bytes.
    let api_url = append_query(&viewer, &[("api", "1"), ("no_preview", "1")]);
    let probe = get_follow_with_range(client, &api_url, &viewer, existing)?;
    if probe.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE
        || (probe.status().is_success()
            && (is_download_response(&probe)
                || !probe.headers().contains_key(reqwest::header::CONTENT_TYPE)
                || is_cdn_pdf_url(probe.url().as_str())
                || probe.url().path().to_ascii_lowercase().ends_with(".pdf")))
    {
        return Ok(probe);
    }
    Err("no_doc_url".into())
}

fn html_doc_unavailable(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    lower.contains("file is unavailable")
        || lower.contains("has been deleted")
        || lower.contains("файл недоступен")
        || lower.contains("был удалён")
        || lower.contains("был удален")
}

fn cdn_looks_like_pdf(cdn: &str, html: &str) -> bool {
    let u = cdn.to_ascii_lowercase();
    if u.contains(".pdf") {
        return true;
    }
    if u.contains(".jpg") || u.contains(".jpeg") || u.contains(".png") || u.contains(".webp") {
        return false;
    }
    // docExt from viewer JSON when present
    if let Some(ext) = html
        .split("\"docExt\"")
        .nth(1)
        .and_then(|s| s.split('"').nth(1))
    {
        return ext.eq_ignore_ascii_case("pdf");
    }
    // Unknown extension on psv4 — allow; magic check later.
    is_cdn_pdf_url(cdn)
}

fn html_looks_like_login_wall(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    // Viewer HTML for anonymous/expired sessions often bounces into the login chrome.
    (lower.contains("login.vk.ru") || lower.contains("login.vk.com"))
        && (lower.contains("name=\"email\"")
            || lower.contains("name=\"pass\"")
            || lower.contains("id=\"login_submit\"")
            || lower.contains("data-testid=\"login\""))
}

fn is_cdn_pdf_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    (u.contains("vkuserphoto.ru") || u.contains("userapi.com") || u.contains("psv4."))
        && !u.contains("err404")
}

/// VK serves `"docUrl":"https://vk.ru/err404.php"` when the session cannot access the file.
fn viewer_doc_url_is_blocked(html: &str) -> bool {
    html.contains("err404.php")
        && (html.contains("\"docUrl\"") || html.contains("'docUrl'"))
        && extract_doc_url_from_viewer(html).is_none()
}

fn absolute_doc_url(url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else if url.starts_with('/') {
        format!("https://vk.ru{url}")
    } else {
        format!("https://vk.ru/{url}")
    }
}

/// Parse `"docUrl":"https:\/\/psv4.vkuserphoto.ru\/..."` from the viewer HTML/JS.
fn extract_doc_url_from_viewer(html: &str) -> Option<String> {
    // Prefer explicit docUrl JSON field
    let patterns = [
        r#""docUrl"\s*:\s*"([^"]+)""#,
        r#"'docUrl'\s*:\s*'([^']+)'"#,
        r#"https:\\?/\\?/?psv4\.vkuserphoto\.ru[^"'\s<>\\]+"#,
    ];
    for pat in patterns {
        let Ok(re) = regex_lite_find(pat, html) else {
            continue;
        };
        if let Some(raw) = re {
            let url = unescape_js_url(&raw);
            if url.contains("err404") {
                continue;
            }
            if url.contains("vkuserphoto.ru")
                || url.contains("userapi.com")
                || url.contains("psv4.")
                || (url.contains(".pdf") && url.starts_with("http"))
            {
                return Some(url);
            }
        }
    }
    None
}

fn regex_lite_find(pat: &str, hay: &str) -> Result<Option<String>, ()> {
    // Avoid adding regex crate: manual parse for docUrl, simple scan for psv4
    if pat.starts_with(r#""docUrl""#) || pat.contains("docUrl") && pat.contains('\"') {
        if let Some(idx) = hay.find("\"docUrl\"") {
            let rest = &hay[idx + 8..];
            if let Some(start) = rest.find('"') {
                let rest = &rest[start + 1..];
                if let Some(end) = rest.find('"') {
                    return Ok(Some(rest[..end].to_string()));
                }
            }
        }
        // also try without spaces variants already covered
        return Ok(None);
    }
    if pat.contains("psv4") {
        if let Some(idx) = hay.find("psv4.vkuserphoto.ru") {
            // walk back to https
            let prefix = &hay[idx.saturating_sub(20)..idx];
            let start = if let Some(i) = prefix.rfind("https:") {
                idx.saturating_sub(20) + i
            } else if let Some(i) = prefix.rfind("http:") {
                idx.saturating_sub(20) + i
            } else {
                return Ok(None);
            };
            let slice = &hay[start..];
            let end = slice
                .find(|c: char| c == '"' || c == '\'' || c.is_whitespace() || c == '<')
                .unwrap_or(slice.len().min(500));
            return Ok(Some(slice[..end].to_string()));
        }
    }
    Ok(None)
}

fn unescape_js_url(s: &str) -> String {
    s.replace("\\/", "/")
        .replace("\\u0026", "&")
        .replace("&amp;", "&")
}

fn ensure_dl_query(url: &str) -> String {
    if url.contains("dl=1") {
        return url.to_string();
    }
    // CDN: force attachment-style download like the "Download file" button
    if url.contains("vkuserphoto.ru") || url.contains("userapi.com") {
        if url.contains('?') {
            format!("{url}&dl=1")
        } else {
            format!("{url}?dl=1")
        }
    } else {
        url.to_string()
    }
}

fn append_query(url: &str, params: &[(&str, &str)]) -> String {
    let mut out = url.to_string();
    for (k, v) in params {
        if out.to_ascii_lowercase().contains(&format!("{k}=").to_ascii_lowercase()) {
            continue;
        }
        let sep = if out.contains('?') { '&' } else { '?' };
        out.push(sep);
        out.push_str(k);
        out.push('=');
        out.push_str(v);
    }
    out
}

fn looks_like_pdf(first_chunk: &[u8], content_type: &str) -> bool {
    if first_chunk.starts_with(b"%PDF") {
        return true;
    }
    let trimmed = first_chunk
        .iter()
        .position(|&b| !b.is_ascii_whitespace())
        .map(|i| &first_chunk[i..])
        .unwrap_or(first_chunk);
    if trimmed.starts_with(b"%PDF") {
        return true;
    }
    if content_type.contains("application/pdf") {
        return true;
    }
    if trimmed.starts_with(b"<!DOCTYPE")
        || trimmed.starts_with(b"<html")
        || trimmed.starts_with(b"<HTML")
        || content_type.contains("text/html")
    {
        return false;
    }
    false
}

fn suggest_filename(item: &PdfItem) -> String {
    let raw = if item.title.to_ascii_lowercase().ends_with(".pdf") {
        item.title.clone()
    } else if let Some(name) = filename_from_dl_param(&item.url) {
        name
    } else {
        format!("{}.pdf", item.title)
    };
    let cleaned = clean_pdf_title(&raw);
    let cleaned = sanitize_filename::sanitize(&cleaned);
    if cleaned.is_empty() {
        "document.pdf".into()
    } else if cleaned.to_ascii_lowercase().ends_with(".pdf") {
        cleaned
    } else {
        format!("{cleaned}.pdf")
    }
}

fn filename_from_dl_param(url: &str) -> Option<String> {
    let name = url.split("dl=").nth(1)?.split('&').next()?;
    let name = urlencoding::decode(name).ok()?.into_owned();
    // VK sometimes uses opaque tokens in dl=, not filenames
    if name.to_ascii_lowercase().ends_with(".pdf") {
        Some(name)
    } else {
        None
    }
}

fn sanitize_series_dirname(title: &str) -> String {
    let cleaned = sanitize_filename::sanitize(title.trim());
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return "serie".into();
    }

    let lower = cleaned.to_lowercase();
    let (rest, article) = strip_leading_article(&lower);
    let name = if rest.is_empty() {
        lower
    } else if let Some(art) = article {
        format!("{rest} ({art})")
    } else {
        lower
    };

    let name = sanitize_filename::sanitize(&name);
    if name.is_empty() {
        "serie".into()
    } else {
        name
    }
}

/// Move French articles to the end: "les schtroumpfs" → ("schtroumpfs", Some("les")).
fn strip_leading_article(lower: &str) -> (String, Option<&'static str>) {
    let articles: &[(&str, &str)] = &[
        ("les ", "les"),
        ("le ", "le"),
        ("la ", "la"),
        ("l'", "l'"),
        ("l’", "l'"), // typographic apostrophe
    ];
    for (prefix, art) in articles {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let rest = rest.trim().to_string();
            return (rest, Some(*art));
        }
    }
    (lower.to_string(), None)
}

fn unique_filename(dir: &Path, name: &str) -> String {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return name.to_string();
    }
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("pdf");
    for i in 2..10_000 {
        let alt = format!("{stem}-{i}.{ext}");
        if !dir.join(&alt).exists() {
            return alt;
        }
    }
    format!("{stem}-{}.{}", uuidish(), ext)
}

fn uuidish() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_pdf_reports_progress_before_eof_and_resumes() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let dir =
            std::env::temp_dir().join(format!("vk-test-{}-{}", std::process::id(), addr.port()));
        fs::create_dir(&dir).unwrap();
        let queue = DownloadQueue::start(dir.clone());
        let job = DownloadJob {
            id: 1,
            title: "test".into(),
            url: format!("http://{addr}/doc"),
            dest: dir.join("test.pdf"),
            status: DownloadStatus::Running,
            downloaded: 0,
            total: None,
            error: None,
        };
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            for request in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let headers = BufReader::new(&stream)
                    .lines()
                    .map(Result::unwrap)
                    .take_while(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                if request == 2 {
                    assert!(headers.to_lowercase().contains("range: bytes=4-"));
                    write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Type: application/pdf\r\nContent-Range: bytes 4-6/7\r\nContent-Length: 3\r\n\r\nabc").unwrap();
                    return;
                }
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nContent-Length: 262147\r\nConnection: close\r\n\r\n").unwrap();
                if request == 0 {
                    stream.write_all(b"%PDF").unwrap();
                    stream.write_all(&vec![0; 262144 - 4]).unwrap();
                    let event = rx.recv_timeout(Duration::from_secs(5)).unwrap();
                    assert!(
                        matches!(event, DownloadEvent::Progress(p) if p.downloaded == 262144 && p.total == Some(262147))
                    );
                    stream.write_all(b"end").unwrap();
                }
            }
        });
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();
        download_one(&client, &job, &tx, &queue).unwrap();
        assert_eq!(fs::metadata(&job.dest).unwrap().len(), 262147);
        fs::rename(&job.dest, part_path_for(&job.dest)).unwrap();
        File::options()
            .write(true)
            .open(part_path_for(&job.dest))
            .unwrap()
            .set_len(4)
            .unwrap();
        download_one(&client, &job, &tx, &queue).unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(&job.dest).unwrap(), b"%PDFabc");
        queue.shutdown();
        fs::remove_file(job.dest).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn transient_errors_are_retried() {
        assert!(is_transient("http:HTTP status server error (504 Gateway Time-out) for url (x)"));
        assert!(is_transient("http:error sending request for url (x)"));
        assert!(!is_transient("http:HTTP status client error (404 Not Found) for url (x)"));
        assert!(!is_transient("io:No space left on device"));
        assert!(!is_transient("html_instead_of_pdf"));
    }

    #[test]
    fn extracts_doc_url_from_viewer_json() {
        let html = r#"{"docTitle":"Tome.pdf","docUrl":"https:\/\/psv4.vkuserphoto.ru\/s\/v1\/d\/abc\/Tome.pdf","docBuyLink":"/x"}"#;
        let url = extract_doc_url_from_viewer(html).expect("docUrl");
        assert!(url.starts_with("https://psv4.vkuserphoto.ru/"));
        assert!(url.ends_with("Tome.pdf"));
        assert!(!url.contains('\\'));
    }

    #[test]
    fn rejects_html_magic() {
        assert!(!looks_like_pdf(b"<!DOCTYPE html>", "text/html"));
        assert!(looks_like_pdf(b"%PDF-1.4\n", "application/octet-stream"));
    }

    #[test]
    fn sanitizes_series_dir() {
        assert_eq!(sanitize_series_dirname("LES SCHTROUMPFS"), "schtroumpfs (les)");
        assert_eq!(sanitize_series_dirname("Le Petit Prince"), "petit prince (le)");
        assert_eq!(sanitize_series_dirname("LA FORET"), "foret (la)");
        assert_eq!(sanitize_series_dirname("L'Île noire"), "île noire (l')");
        assert_eq!(sanitize_series_dirname("l’aventure"), "aventure (l')");
        assert_eq!(sanitize_series_dirname("Tintin"), "tintin");
        assert_eq!(sanitize_series_dirname("  "), "serie");
    }

    #[test]
    fn appends_dl1_on_cdn() {
        let u = ensure_dl_query("https://psv4.vkuserphoto.ru/s/v1/d/x/Tome.pdf");
        assert!(u.ends_with("?dl=1"));
    }

    #[test]
    fn normalizes_host_like_login_location() {
        let next = normalize_redirect_location(
            "https://vk.ru/doc1_2?hash=abc",
            "login.vk.ru/?to=https://vk.ru/doc1_2",
        )
        .unwrap();
        assert!(next.starts_with("https://login.vk.ru/"));
        assert!(is_vk_login_url(&next));
    }

    #[test]
    fn normalizes_protocol_relative_location() {
        let next =
            normalize_redirect_location("https://vk.ru/doc1", "//login.vk.ru/").unwrap();
        assert_eq!(next, "https://login.vk.ru/");
    }

    #[test]
    fn detects_login_urls() {
        assert!(is_vk_login_url("https://login.vk.ru/"));
        assert!(is_vk_login_url("https://vk.ru/login?u=1"));
        assert!(!is_vk_login_url("https://vk.ru/doc1_2"));
        assert!(!is_vk_login_url(
            "https://psv4.vkuserphoto.ru/s/v1/d/x/Tome.pdf"
        ));
    }
}
