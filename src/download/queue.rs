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
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};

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

        let result = match download_one(&client, &job, &event_tx, &queue) {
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
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_STR));
    headers.insert(
        reqwest::header::ACCEPT_LANGUAGE,
        HeaderValue::from_static("fr-FR,fr;q=0.9,en;q=0.8"),
    );
    if let Some(c) = cookies.map(str::trim).filter(|s| !s.is_empty()) {
        // Accept either `remixsid=…` or a full Cookie header.
        let value = if c.contains('=') {
            c.to_string()
        } else {
            format!("remixsid={c}")
        };
        if let Ok(hv) = HeaderValue::from_str(&value) {
            headers.insert(reqwest::header::COOKIE, hv);
        }
    }
    Client::builder()
        .default_headers(headers)
        .cookie_store(true)
        .redirect(reqwest::redirect::Policy::limited(15))
        .timeout(Duration::from_secs(300))
        .build()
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

    let url = resolve_real_pdf_url(client, &job.url)?;

    // Resume when a previous attempt left bytes behind.
    let existing = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    let mut req = client.get(&url).header(reqwest::header::REFERER, &job.url);
    if existing > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={existing}-"));
    }
    let mut resp = req.send().map_err(http_err)?;
    let status = resp.status();

    // Server says the requested range is past the end: the `.part` already holds everything.
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && existing > 0 {
        fs::rename(&part_path, &job.dest).map_err(io_err)?;
        return Ok(JobOutcome::Done {
            downloaded: existing,
            total: Some(existing),
        });
    }

    let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT && existing > 0;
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

        let n = resp.read(&mut buf).map_err(io_err)?;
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
    format!("http:{e}")
}

/// `Content-Range: bytes 100-999/1000` → `Some(1000)`.
fn content_range_total(resp: &reqwest::blocking::Response) -> Option<u64> {
    resp.headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit('/').next().map(|s| s.trim().to_string()))
        .and_then(|s| s.parse::<u64>().ok())
}

/// Open the VK doc viewer page, read `docUrl` (psv4 CDN), else fall back to api=1&no_preview=1.
fn resolve_real_pdf_url(client: &Client, doc_url: &str) -> Result<String, String> {
    // Already a CDN direct link
    if is_cdn_pdf_url(doc_url) {
        return Ok(ensure_dl_query(doc_url));
    }

    let viewer = absolute_doc_url(doc_url);
    let html = client
        .get(&viewer)
        .header(reqwest::header::REFERER, "https://vk.ru/")
        .send()
        .map_err(http_err)?
        .error_for_status()
        .map_err(http_err)?
        .text()
        .map_err(http_err)?;

    if viewer_doc_url_is_blocked(&html) {
        return Err("vk_login_required".into());
    }

    if let Some(cdn) = extract_doc_url_from_viewer(&html) {
        return Ok(ensure_dl_query(&cdn));
    }

    // Fallback that works with a warm cookie jar + Referer
    let api_url = append_query(&viewer, &[("api", "1"), ("no_preview", "1")]);
    let probe = client
        .get(&api_url)
        .header(reqwest::header::REFERER, &viewer)
        .send()
        .map_err(http_err)?;
    let status = probe.status();
    let final_url = probe.url().clone();
    if status.is_success() {
        let ctype = probe
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ctype.contains("pdf") || is_cdn_pdf_url(final_url.as_str()) {
            drop(probe);
            return Ok(final_url.to_string());
        }
        if final_url.as_str().contains(".pdf") {
            drop(probe);
            return Ok(final_url.to_string());
        }
    }
    drop(probe);

    Err("no_doc_url".into())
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
}
