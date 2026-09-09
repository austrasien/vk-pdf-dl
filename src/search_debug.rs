//! Ephemeral last-search log for debugging while the app is open.
//!
//! Written under `$XDG_RUNTIME_DIR/vk-pdf-dl/` (or `/tmp/vk-pdf-dl-<uid>/`).
//! Cleared on app shutdown so nothing persists after the window closes.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::models::Series;
use crate::vk::{SearchEngine, SearchOutcome};

const LOG_FILE: &str = "last-search.json";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchLogStatus {
    Running,
    Done,
    /// User stopped the search (Stop button or opened a series mid-scan).
    Cancelled,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct SeriesLog {
    pub title: String,
    pub url: String,
    pub topic_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchLog {
    pub status: SearchLogStatus,
    pub started_unix_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_unix_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    pub board_id: String,
    pub query: String,
    pub engine: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_board_fallback: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_vk_session_search: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub series: Vec<SeriesLog>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_message: Option<String>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn engine_name(engine: SearchEngine) -> &'static str {
    match engine {
        SearchEngine::Bing => "bing",
        SearchEngine::Brave => "brave",
        SearchEngine::Google => "google",
    }
}

/// Directory for the ephemeral debug log (created on demand).
pub fn log_dir() -> PathBuf {
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        if !runtime.is_empty() {
            return PathBuf::from(runtime).join("vk-pdf-dl");
        }
    }
    // Stable path so debug tooling can find the log without knowing the PID.
    PathBuf::from("/tmp/vk-pdf-dl")
}

pub fn log_path() -> PathBuf {
    log_dir().join(LOG_FILE)
}

fn write_log(log: &SearchLog) {
    let dir = log_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(log) {
        let _ = fs::write(log_path(), text);
    }
}

/// Mark a search as in progress (overwrites any previous log).
/// Returns the start timestamp used in the log (for `mark_done` / `mark_error`).
pub fn mark_running(board_id: &str, query: &str, engine: SearchEngine) -> u64 {
    let started_unix_ms = now_ms();
    write_log(&SearchLog {
        status: SearchLogStatus::Running,
        started_unix_ms,
        finished_unix_ms: None,
        elapsed_ms: None,
        board_id: board_id.to_string(),
        query: query.to_string(),
        engine: engine_name(engine).to_string(),
        used_board_fallback: None,
        used_vk_session_search: None,
        series_count: None,
        series: Vec::new(),
        error: None,
        status_message: None,
    });
    started_unix_ms
}

/// Persist the successful search outcome (same data the UI shows).
pub fn mark_done(
    board_id: &str,
    query: &str,
    started_unix_ms: u64,
    outcome: &SearchOutcome,
    status_message: &str,
) {
    let finished = now_ms();
    let series: Vec<SeriesLog> = outcome
        .series
        .iter()
        .map(|s: &Series| SeriesLog {
            title: s.title.clone(),
            url: s.url.clone(),
            topic_id: s.topic_id.clone(),
        })
        .collect();
    write_log(&SearchLog {
        status: SearchLogStatus::Done,
        started_unix_ms,
        finished_unix_ms: Some(finished),
        elapsed_ms: Some(finished.saturating_sub(started_unix_ms)),
        board_id: board_id.to_string(),
        query: query.to_string(),
        engine: engine_name(outcome.engine).to_string(),
        used_board_fallback: Some(outcome.used_board_fallback),
        used_vk_session_search: Some(outcome.used_vk_session_search),
        series_count: Some(series.len()),
        series,
        error: None,
        status_message: Some(status_message.to_string()),
    });
}

pub fn mark_error(
    board_id: &str,
    query: &str,
    engine: SearchEngine,
    started_unix_ms: u64,
    error: &str,
) {
    let finished = now_ms();
    write_log(&SearchLog {
        status: SearchLogStatus::Error,
        started_unix_ms,
        finished_unix_ms: Some(finished),
        elapsed_ms: Some(finished.saturating_sub(started_unix_ms)),
        board_id: board_id.to_string(),
        query: query.to_string(),
        engine: engine_name(engine).to_string(),
        used_board_fallback: None,
        used_vk_session_search: None,
        series_count: None,
        series: Vec::new(),
        error: Some(error.to_string()),
        status_message: None,
    });
}

/// User aborted an in-flight search (Stop button or opened a hit mid-scan).
pub fn mark_cancelled(
    board_id: &str,
    query: &str,
    engine: SearchEngine,
    started_unix_ms: u64,
    reason: &str,
    series: &[Series],
) {
    let finished = now_ms();
    let series_log: Vec<SeriesLog> = series
        .iter()
        .map(|s| SeriesLog {
            title: s.title.clone(),
            url: s.url.clone(),
            topic_id: s.topic_id.clone(),
        })
        .collect();
    write_log(&SearchLog {
        status: SearchLogStatus::Cancelled,
        started_unix_ms,
        finished_unix_ms: Some(finished),
        elapsed_ms: Some(finished.saturating_sub(started_unix_ms)),
        board_id: board_id.to_string(),
        query: query.to_string(),
        engine: engine_name(engine).to_string(),
        used_board_fallback: None,
        used_vk_session_search: None,
        series_count: Some(series_log.len()),
        series: series_log,
        error: None,
        status_message: Some(reason.to_string()),
    });
}

/// Delete the debug log (call on app shutdown).
pub fn clear() {
    let path = log_path();
    let _ = fs::remove_file(&path);
    // Best-effort: remove empty dir if we created it under XDG_RUNTIME_DIR.
    if let Some(parent) = path.parent() {
        let _ = fs::remove_dir(parent);
    }
}
