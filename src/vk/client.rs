use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use thiserror::Error;
use url::Url;

use crate::models::{PdfItem, Series};

use super::parse_search::parse_search;
use super::parse_topic::parse_topic;
use super::web_search::{
    is_weak_series_title, parse_bing_results, parse_brave_results, parse_google_results,
    title_from_vk_topic_html,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchEngine {
    Bing,
    Brave,
    Google,
}

impl SearchEngine {
    pub fn from_index(i: u32) -> Self {
        match i {
            1 => Self::Brave,
            2 => Self::Google,
            _ => Self::Bing,
        }
    }

    pub fn index(self) -> u32 {
        match self {
            Self::Bing => 0,
            Self::Brave => 1,
            Self::Google => 2,
        }
    }
}

const USER_AGENT_STR: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";

const BOARD_PAGE_SIZE: u32 = 40;
/// Hard ceiling if the topic count cannot be read from the board HTML.
const BOARD_MAX_PAGES_FALLBACK: u32 = 200;
/// Absolute safety cap (even when the board advertises a huge count).
const BOARD_MAX_PAGES_HARD: u32 = 500;
const BOARD_FETCH_PARALLEL: usize = 4;

/// VK shows 20 posts per topic page.
const TOPIC_PAGE_SIZE: u32 = 20;
const TOPIC_MAX_PAGES: u32 = 200;

#[derive(Debug, Error)]
pub enum VkError {
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("invalid URL: {0}")]
    Url(#[from] url::ParseError),
    #[error("{0}")]
    Message(String),
}

fn client() -> Result<Client, VkError> {
    client_with_cookies(None)
}

fn client_with_cookies(cookies: Option<&str>) -> Result<Client, VkError> {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_STR));
    headers.insert(
        reqwest::header::ACCEPT_LANGUAGE,
        HeaderValue::from_static("fr-FR,fr;q=0.9,en;q=0.8,ru;q=0.7"),
    );
    headers.insert(
        reqwest::header::ACCEPT,
        HeaderValue::from_static(
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        ),
    );
    headers.insert(
        reqwest::header::ACCEPT_ENCODING,
        HeaderValue::from_static("gzip, deflate"),
    );
    let mut builder = Client::builder()
        .default_headers(headers)
        .redirect(reqwest::redirect::Policy::limited(10));
    if let Some(jar) = cookie_jar(cookies) {
        builder = builder.cookie_provider(jar);
    }
    Ok(builder
        .timeout(std::time::Duration::from_secs(20))
        .pool_max_idle_per_host(BOARD_FETCH_PARALLEL)
        .build()?)
}

/// Minimal client for VK board/topic pages — a rich `Accept` header makes VK
/// serve a login shell without topic rows (`blst_title`) or doc attachments
/// (`page_doc_row`).
fn vk_board_client() -> Result<Client, VkError> {
    vk_board_client_with_cookies(None)
}

fn vk_board_client_with_cookies(cookies: Option<&str>) -> Result<Client, VkError> {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_STR));
    headers.insert(
        reqwest::header::ACCEPT_LANGUAGE,
        HeaderValue::from_static("fr-FR,fr;q=0.9,en;q=0.8,ru;q=0.7"),
    );
    let mut builder = Client::builder()
        .default_headers(headers)
        .redirect(reqwest::redirect::Policy::limited(10));
    if let Some(jar) = cookie_jar(cookies) {
        builder = builder.cookie_provider(jar);
    }
    Ok(builder
        .timeout(std::time::Duration::from_secs(20))
        .build()?)
}

/// Seed a cookie jar with the browser session instead of a static `Cookie`
/// header: when VK refreshes the session it bounces through
/// `login.vk.ru?role=fast_return` → `login.php?act=slogin` → back, setting new
/// cookies (`remixstlid`, …) on the way. A fixed header never sends them, so
/// the client loops until reqwest gives up ("error following redirect").
/// The jar also carries `login.vk.ru`'s `p` / `sui`, which the fast re-login
/// needs to mint a fresh `remixsid` once the browser's one has gone stale.
pub(crate) fn cookie_jar(cookies: Option<&str>) -> Option<Arc<reqwest::cookie::Jar>> {
    let c = cookies.map(str::trim).filter(|s| !s.is_empty())?;
    let jar = reqwest::cookie::Jar::default();
    let pairs: Vec<String> = if c.contains('=') {
        c.split(';')
            .map(str::trim)
            .filter(|p| p.contains('='))
            .map(str::to_string)
            .collect()
    } else {
        vec![format!("remixsid={c}")]
    };
    for (host, domain) in [("https://vk.ru/", ".vk.ru"), ("https://vk.com/", ".vk.com")] {
        let Ok(url) = host.parse::<Url>() else { continue };
        for pair in &pairs {
            jar.add_cookie_str(&format!("{pair}; Domain={domain}; Path=/"), &url);
        }
    }
    Some(Arc::new(jar))
}

pub fn board_url(board_id: &str) -> String {
    format!("https://vk.ru/board{}", board_id.trim())
}

pub fn absolute_vk_url(href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    if href.starts_with("//") {
        return format!("https:{href}");
    }
    if href.starts_with('/') {
        return format!("https://vk.ru{href}");
    }
    format!("https://vk.ru/{href}")
}

fn looks_like_login_wall(html: &str) -> bool {
    if html.contains(r#""method":"board."#) {
        return false;
    }
    // Require a real topic anchor — the CSS file also contains the bare string `blst_title`.
    if html.contains(r#"class="blst_title""#)
        || html.contains("class='blst_title'")
        || html.contains(r#"class="bp_topic""#)
        || html.contains("class='bp_topic'")
    {
        return false;
    }
    let lower = html.to_ascii_lowercase();
    lower.contains("vk | welcome")
        || lower.contains("id=\"quick_login\"")
        || !html.contains("topic-")
}

fn board_native_search_url(board_id: &str, query: &str) -> String {
    format!(
        "https://vk.ru/board{}?act=search&q={}",
        board_id.trim(),
        urlencoding::encode(query.trim())
    )
}

fn fetch_html_with(client: &Client, url: &str) -> Result<String, VkError> {
    let resp = client.get(url).send()?;
    if !resp.status().is_success() {
        return Err(VkError::Message(format!(
            "HTTP {} for {url}",
            resp.status()
        )));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = resp.bytes()?;
    let force_1251 = url.contains("vk.ru/") || url.contains("vk.com/");
    let html = decode_html_bytes(&bytes, &content_type, force_1251);
    if html.len() > 200 && !html.contains('<') {
        return Err(VkError::Message(format!(
            "non-HTML response for {url} ({} bytes)",
            html.len()
        )));
    }
    Ok(html)
}

/// VK board pages declare `charset=windows-1251`; mis-decoding breaks title matching.
fn decode_html_bytes(bytes: &[u8], content_type: &str, force_1251: bool) -> String {
    // VK's current UI declares `charset=utf-8`; older board pages were windows-1251.
    let declared_utf8 = content_type.contains("utf-8") || content_type.contains("utf8");
    let looks_1251 = (force_1251 && !declared_utf8)
        || content_type.contains("1251")
        || bytes
            .windows(20)
            .any(|w| w.eq_ignore_ascii_case(b"charset=windows-1251"));
    if looks_1251 {
        let (cow, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
        return cow.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (cow, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
            cow.into_owned()
        }
    }
}

fn board_page_url(board_id: &str, offset: u32) -> String {
    if offset == 0 {
        board_url(board_id)
    } else {
        format!("{}?offset={offset}", board_url(board_id))
    }
}

fn matches_query(title: &str, query: &str) -> bool {
    let q = normalize_match_key(query);
    if q.is_empty() {
        return true;
    }
    normalize_match_key(title).contains(&q)
}

/// Lowercase + strip combining accents so « légendaires » matches « legendaires ».
fn normalize_match_key(s: &str) -> String {
    let lower = s.trim().to_lowercase();
    lower
        .chars()
        .filter(|c| match c {
            '\u{0300}'..='\u{036f}' => false, // combining marks after NFD-ish manual strip
            _ => true,
        })
        .flat_map(|c| {
            // Common French accents → ASCII base
            let mapped = match c {
                'à' | 'á' | 'â' | 'ä' | 'ã' => 'a',
                'è' | 'é' | 'ê' | 'ë' => 'e',
                'ì' | 'í' | 'î' | 'ï' => 'i',
                'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
                'ù' | 'ú' | 'û' | 'ü' => 'u',
                'ý' | 'ÿ' => 'y',
                'ç' => 'c',
                'ñ' => 'n',
                other => other,
            };
            std::iter::once(mapped)
        })
        .collect()
}

fn brave_search_url_raw(q: &str) -> String {
    format!(
        "https://search.brave.com/search?q={}",
        urlencoding::encode(q)
    )
}

fn bing_search_url_raw(q: &str) -> String {
    format!(
        "https://www.bing.com/search?q={}&count=50&setlang=fr-FR&cc=FR",
        urlencoding::encode(q)
    )
}

fn google_search_url_raw(q: &str) -> String {
    format!(
        "https://www.google.com/search?hl=fr&num=20&q={}",
        urlencoding::encode(q)
    )
}

fn site_queries(board_id: &str, query: &str, community: Option<&str>) -> Vec<String> {
    let q = query.trim();
    let board_id = board_id.trim();
    // One query only — extra SERP traffic gets us blocked and then starves the board crawl.
    if let Some(name) = community.map(str::trim).filter(|s| !s.is_empty()) {
        vec![format!("\"{name}\" site:vk.ru \"{q}\"")]
    } else {
        vec![format!("site:vk.ru/topic-{board_id} \"{q}\"")]
    }
}

/// Read the public board name from the board page title (e.g. "Au Phil Des Bulles | VK").
fn fetch_community_name(client: &Client, board_id: &str) -> Option<String> {
    let html = fetch_html_with(client, &board_url(board_id)).ok()?;
    let document = scraper::Html::parse_document(&html);
    let mut raw = String::new();
    if let Ok(sel) = scraper::Selector::parse("meta[property='og:title']") {
        if let Some(m) = document.select(&sel).next() {
            if let Some(c) = m.value().attr("content") {
                raw = c.to_string();
            }
        }
    }
    if raw.trim().is_empty() {
        if let Ok(sel) = scraper::Selector::parse("title") {
            if let Some(t) = document.select(&sel).next() {
                raw = t.text().collect::<String>();
            }
        }
    }
    let mut name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    for sep in [" | ", " — ", " - "] {
        if let Some((left, _)) = name.split_once(sep) {
            name = left.trim().to_string();
            break;
        }
    }
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("vk") {
        None
    } else {
        Some(name.to_string())
    }
}

fn default_community_name(board_id: &str) -> Option<&'static str> {
    match board_id.trim() {
        "203785966" => Some("Au Phil Des Bulles"),
        _ => None,
    }
}

fn fetch_via_engine(
    client: &Arc<Client>,
    board_id: &str,
    query: &str,
    community: Option<&str>,
    kind: EngineKind,
) -> Vec<Series> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let board_id = board_id.trim();
    let queries = site_queries(board_id, q, community);

    let mut handles = Vec::new();
    for raw_q in queries {
        let client = Arc::clone(client);
        let board = board_id.to_string();
        handles.push(thread::spawn(move || {
            let url = match kind {
                EngineKind::Bing => bing_search_url_raw(&raw_q),
                EngineKind::Brave => brave_search_url_raw(&raw_q),
                EngineKind::Google => google_search_url_raw(&raw_q),
            };
            let html = fetch_html_with(&client, &url).ok()?;
            let items = match kind {
                EngineKind::Bing => parse_bing_results(&html, &board),
                EngineKind::Brave => parse_brave_results(&html, &board),
                EngineKind::Google => parse_google_results(&html, &board),
            };
            Some(items)
        }));
    }

    let mut merged = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for h in handles {
        if let Ok(Some(items)) = h.join() {
            for s in items {
                if seen.insert(s.url.clone()) {
                    merged.push(s);
                }
            }
        }
    }
    merged
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EngineKind {
    Bing,
    Brave,
    Google,
}

/// Parallel board listing + title filter (fallback).
///
/// Reports progress via `on_progress(pages_done, pages_total)` and emits each
/// matching series as soon as it is found (`on_match`). Stops early when `cancel`
/// is set (e.g. user opened a series from the progressive list).
///
/// `resume`: when set, skip pages already scanned and continue from `next_page`
/// (using `total_pages` from the previous run when available).
fn fetch_board_filtered(
    client: Arc<Client>,
    board_id: &str,
    query: &str,
    on_progress: &dyn Fn(u32, u32),
    on_match: &dyn Fn(Series),
    cancel: &AtomicBool,
    resume: Option<BoardScanResume>,
) -> Result<Vec<Series>, VkError> {
    let board_id = board_id.to_string();
    on_progress(0, 0);

    let mut matches = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut push_matches = |html: &str| {
        for s in parse_search(html) {
            if !matches_query(&s.title, query) {
                continue;
            }
            if seen.insert(s.url.clone()) {
                on_match(s.clone());
                matches.push(s);
            }
        }
    };

    let (total_pages, mut page) = if let Some(r) = resume.filter(|r| r.next_page > 0) {
        let total = if r.total_pages > 0 {
            r.total_pages.min(BOARD_MAX_PAGES_HARD)
        } else {
            // Re-probe page 0 only for the topic count.
            let first_html = fetch_html_with(&client, &board_page_url(&board_id, 0))?;
            if looks_like_login_wall(&first_html) {
                return Err(VkError::Message(
                    "VK board page looks like a login wall (no topic list). Try again later."
                        .into(),
                ));
            }
            match parse_board_topic_count(&first_html) {
                Some(n) if n > 0 => {
                    ((n + BOARD_PAGE_SIZE - 1) / BOARD_PAGE_SIZE).min(BOARD_MAX_PAGES_HARD)
                }
                _ => default_board_pages(&board_id).min(BOARD_MAX_PAGES_HARD),
            }
        };
        on_progress(r.next_page.min(total), total);
        (total, r.next_page.min(total))
    } else {
        let first_url = board_page_url(&board_id, 0);
        let first_html = fetch_html_with(&client, &first_url)?;
        if looks_like_login_wall(&first_html) {
            return Err(VkError::Message(
                "VK board page looks like a login wall (no topic list). Try again later.".into(),
            ));
        }

        let total_topics = parse_board_topic_count(&first_html);
        let total_pages = match total_topics {
            Some(n) if n > 0 => {
                ((n + BOARD_PAGE_SIZE - 1) / BOARD_PAGE_SIZE).min(BOARD_MAX_PAGES_HARD)
            }
            // Prefer a known floor for the default board over a heuristic that aborts early.
            _ => default_board_pages(&board_id).min(BOARD_MAX_PAGES_HARD),
        };

        on_progress(0, total_pages);
        push_matches(&first_html);
        on_progress(1, total_pages);
        (total_pages, 1u32)
    };

    // Serial crawl: parallel bursts to VK often fail silently after search-engine traffic.
    let mut consecutive_failures = 0u32;
    // VK's current UI ignores `?offset=` on board pages: stop once pages repeat.
    let mut last_page_topics: Option<Vec<String>> = None;
    while page < total_pages {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let offset = page * BOARD_PAGE_SIZE;
        let url = board_page_url(&board_id, offset);
        match fetch_html_with(&client, &url) {
            Ok(html) => {
                consecutive_failures = 0;
                if std::env::var_os("VK_PDF_DL_DEBUG").is_some()
                    && (page == 19 || page == 20 || page == 22)
                {
                    let raw = html.to_ascii_lowercase().matches("tintin").count();
                    let parsed = parse_search(&html);
                    let hits = parsed
                        .iter()
                        .filter(|s| s.title.to_ascii_lowercase().contains("tintin"))
                        .count();
                    eprintln!(
                        "VK_PDF_DL_DEBUG page={page} offset={offset} raw_tintin={raw} parsed={} hits={hits}",
                        parsed.len()
                    );
                }
                let topics: Vec<String> = parse_search(&html).into_iter().map(|s| s.url).collect();
                if !topics.is_empty() && last_page_topics.as_ref() == Some(&topics) {
                    break;
                }
                last_page_topics = Some(topics);
                if !looks_like_login_wall(&html) {
                    push_matches(&html);
                }
            }
            Err(_) => {
                consecutive_failures += 1;
                thread::sleep(std::time::Duration::from_millis(300));
                match fetch_html_with(&client, &url) {
                    Ok(html) => {
                        consecutive_failures = 0;
                        push_matches(&html);
                    }
                    Err(_) if consecutive_failures >= 8 => break,
                    Err(_) => {}
                }
            }
        }

        page += 1;
        on_progress(page, total_pages);
        thread::sleep(std::time::Duration::from_millis(60));
    }

    if !cancel.load(Ordering::Relaxed) {
        on_progress(total_pages, total_pages);
    }
    if std::env::var_os("VK_PDF_DL_DEBUG").is_some() {
        eprintln!(
            "VK_PDF_DL_DEBUG board_matches={} cancelled={}",
            matches.len(),
            cancel.load(Ordering::Relaxed)
        );
    }
    Ok(matches)
}

fn default_board_pages(board_id: &str) -> u32 {
    match board_id.trim() {
        // Au Phil Des Bulles ≈ 4300 topics → ~110 pages; keep a cushion.
        "203785966" => 120,
        _ => BOARD_MAX_PAGES_FALLBACK,
    }
}

/// e.g. meta `discussions: 4334 topics`, crumb `4,334`, or JS `count: 4334`.
fn parse_board_topic_count(html: &str) -> Option<u32> {
    let mut best = 0u32;
    let lower = html.to_ascii_lowercase();

    // Board.load config: `count: 4334`
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find("count:") {
        let idx = from + rel + "count:".len();
        let digits: String = lower[idx..]
            .chars()
            .skip_while(|c| c.is_whitespace())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(n) = digits.parse::<u32>() {
            best = best.max(n);
        }
        from = idx;
    }

    // meta description="… 4334 topics"
    if let Some(idx) = lower.find("name=\"description\"") {
        let slice = &html[idx..idx.saturating_add(300).min(html.len())];
        if let Some(n) = first_int_before_topics(slice) {
            best = best.max(n);
        }
    }

    // crumb may use thousands separators: 4,334 or 4 334
    if let Some(idx) = lower.find("ui_crumb_count") {
        let slice = &html[idx..idx.saturating_add(64).min(html.len())];
        if let Some(n) = parse_grouped_int(slice) {
            best = best.max(n);
        }
    }

    // Any "N topics" — keep the largest (ignore tiny JS false positives).
    from = 0;
    while let Some(rel) = lower[from..].find(" topic") {
        let idx = from + rel;
        if let Some(n) = trailing_int(&html[..idx]) {
            best = best.max(n);
        }
        from = idx + 1;
    }

    (best > 0).then_some(best)
}

fn trailing_int(before: &str) -> Option<u32> {
    let digits: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    digits.parse().ok().filter(|n| *n > 0)
}

fn first_int_before_topics(slice: &str) -> Option<u32> {
    let lower = slice.to_ascii_lowercase();
    let idx = lower.find("topic")?;
    trailing_int(&slice[..idx])
}

/// Parse `4,334` / `4 334` / `4334` from a short HTML slice.
fn parse_grouped_int(slice: &str) -> Option<u32> {
    let start = slice.find(|c: char| c.is_ascii_digit())?;
    let mut num = String::new();
    for c in slice[start..].chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else if (c == ',' || c == ' ' || c == '\u{00a0}') && !num.is_empty() {
            continue;
        } else {
            break;
        }
    }
    num.parse().ok().filter(|n| *n > 0)
}

fn merge_series(dst: &mut Vec<Series>, src: Vec<Series>) {
    let mut seen: std::collections::HashSet<String> =
        dst.iter().map(|s| s.url.clone()).collect();
    for s in src {
        if seen.insert(s.url.clone()) {
            dst.push(s);
        }
    }
}

/// Live updates while `fetch_search` runs (board fallback only for matches).
pub enum SearchProgress {
    BoardPages { done: u32, total: u32 },
    Series(Series),
}

/// Resume a paused board crawl at `next_page` (pages `0..next_page` already done).
#[derive(Debug, Clone, Copy)]
pub struct BoardScanResume {
    pub next_page: u32,
    pub total_pages: u32,
}

/// Result of a series search, including whether the web engine came up empty.
pub struct SearchOutcome {
    pub series: Vec<Series>,
    /// `true` when the engine returned nothing and we scanned the board instead.
    pub used_board_fallback: bool,
    /// `true` when hits came from VK `board?act=search` with the user session.
    pub used_vk_session_search: bool,
    pub engine: SearchEngine,
    /// `true` when the caller cancelled mid-scan (e.g. opened a progressive hit).
    pub cancelled: bool,
}

/// Search series by title.
///
/// 0. If `cookies` is set: VK board native search (`?act=search&q=`) — same as the site UI.
/// 1. Bing first (least aggressive bot blocking for this query shape).
/// 2. If still thin, try the engine selected in the UI (Brave/Google/Bing).
/// 3. Enrich weak titles from each VK topic page.
/// 4. Prefer titles that contain the query; otherwise keep all SERP hits.
/// 5. Board page crawl as last resort (`on_progress` reports page + matches).
///
/// When `resume` is set, skips the web engines and continues the board crawl
/// from the saved page cursor.
pub fn fetch_search(
    board_id: &str,
    query: &str,
    engine: SearchEngine,
    on_progress: &dyn Fn(SearchProgress),
    cancel: &AtomicBool,
    resume: Option<BoardScanResume>,
    cookies: Option<&str>,
) -> Result<SearchOutcome, VkError> {
    if let Some(r) = resume {
        let board_client = Arc::new(vk_board_client_with_cookies(cookies)?);
        let mut board_hits = fetch_board_filtered(
            Arc::clone(&board_client),
            board_id,
            query,
            &|done, total| on_progress(SearchProgress::BoardPages { done, total }),
            &|s| on_progress(SearchProgress::Series(s)),
            cancel,
            Some(r),
        )?;
        let cancelled = cancel.load(Ordering::Relaxed);
        if !cancelled {
            enrich_series_titles(&board_client, &mut board_hits);
        }
        return Ok(SearchOutcome {
            series: board_hits,
            used_board_fallback: true,
            used_vk_session_search: false,
            engine,
            cancelled,
        });
    }

    // Logged-in board search mirrors https://vk.ru/board{ID}?act=search&q=…
    if let Some(c) = cookies.map(str::trim).filter(|s| !s.is_empty()) {
        if !cancel.load(Ordering::Relaxed) {
            if let Ok(hits) = fetch_vk_board_search(board_id, query, c, on_progress, cancel) {
                if !hits.is_empty() {
                    return Ok(SearchOutcome {
                        series: hits,
                        used_board_fallback: false,
                        used_vk_session_search: true,
                        engine,
                        cancelled: cancel.load(Ordering::Relaxed),
                    });
                }
            }
        }
    }

    let community = {
        let probe = vk_board_client_with_cookies(cookies)?;
        fetch_community_name(&probe, board_id)
            .or_else(|| default_community_name(board_id).map(str::to_string))
    };
    let community_ref = community.as_deref();

    // Isolated client for SERP — must not share pool/state with the board crawl.
    let web = {
        if cancel.load(Ordering::Relaxed) {
            Vec::new()
        } else {
            let search_http = Arc::new(client()?);
            let mut web = fetch_via_engine(
                &search_http,
                board_id,
                query,
                community_ref,
                EngineKind::Bing,
            );
            if cancel.load(Ordering::Relaxed) {
                return Ok(SearchOutcome {
                    series: Vec::new(),
                    used_board_fallback: false,
                    used_vk_session_search: false,
                    engine,
                    cancelled: true,
                });
            }
            let selected = match engine {
                SearchEngine::Bing => EngineKind::Bing,
                SearchEngine::Brave => EngineKind::Brave,
                SearchEngine::Google => EngineKind::Google,
            };
            if selected != EngineKind::Bing && !web.is_empty() && web.len() < 3 {
                merge_series(
                    &mut web,
                    fetch_via_engine(&search_http, board_id, query, community_ref, selected),
                );
            }
            if cancel.load(Ordering::Relaxed) {
                return Ok(SearchOutcome {
                    series: Vec::new(),
                    used_board_fallback: false,
                    used_vk_session_search: false,
                    engine,
                    cancelled: true,
                });
            }
            enrich_series_titles(&search_http, &mut web);
            web
        }
    };
    // Drop search client before talking to VK again.
    if !cancel.load(Ordering::Relaxed) {
        thread::sleep(std::time::Duration::from_millis(400));
    }

    if cancel.load(Ordering::Relaxed) {
        return Ok(SearchOutcome {
            series: Vec::new(),
            used_board_fallback: false,
            used_vk_session_search: false,
            engine,
            cancelled: true,
        });
    }

    if !web.is_empty() {
        let mut matching: Vec<Series> = web
            .iter()
            .filter(|s| matches_query(&s.title, query))
            .cloned()
            .collect();
        let series = if !matching.is_empty() {
            matching.sort_by(|a, b| {
                a.title
                    .to_ascii_lowercase()
                    .cmp(&b.title.to_ascii_lowercase())
            });
            matching
        } else {
            web
        };
        return Ok(SearchOutcome {
            series,
            used_board_fallback: false,
            used_vk_session_search: false,
            engine,
            cancelled: false,
        });
    }

    // Fresh minimal client for the board crawl (see `vk_board_client`).
    let board_client = Arc::new(vk_board_client_with_cookies(cookies)?);
    let mut board_hits = fetch_board_filtered(
        Arc::clone(&board_client),
        board_id,
        query,
        &|done, total| on_progress(SearchProgress::BoardPages { done, total }),
        &|s| on_progress(SearchProgress::Series(s)),
        cancel,
        None,
    )?;
    let cancelled = cancel.load(Ordering::Relaxed);
    if !cancelled {
        enrich_series_titles(&board_client, &mut board_hits);
    }
    Ok(SearchOutcome {
        series: board_hits,
        used_board_fallback: true,
        used_vk_session_search: false,
        engine,
        cancelled,
    })
}

/// Same path as the VK board UI: `?act=search&q=` (needs a logged-in session).
fn fetch_vk_board_search(
    board_id: &str,
    query: &str,
    cookies: &str,
    on_progress: &dyn Fn(SearchProgress),
    cancel: &AtomicBool,
) -> Result<Vec<Series>, VkError> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let client = Arc::new(vk_board_client_with_cookies(Some(cookies))?);
    let url = board_native_search_url(board_id, query);
    let html = fetch_html_with(&client, &url)?;
    if looks_like_login_wall(&html) {
        return Err(VkError::Message(
            "VK board search needs a logged-in session (login wall).".into(),
        ));
    }
    if let Some(Err(msg)) = super::embedded_api::method_response(&html, "board.search") {
        return Err(VkError::Message(format!("VK board search failed: {msg}")));
    }
    let mut series = parse_search(&html);
    // Deduplicate + stable title sort.
    let mut seen = std::collections::HashSet::new();
    series.retain(|s| seen.insert(s.url.clone()));
    // Titles matching the query first (comment-only hits like index topics after).
    series.sort_by(|a, b| {
        matches_query(&b.title, query)
            .cmp(&matches_query(&a.title, query))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    for s in &series {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        on_progress(SearchProgress::Series(s.clone()));
    }
    if !series.is_empty() {
        enrich_series_titles(&client, &mut series);
    }
    Ok(series)
}

/// Fill placeholder titles (`topic-…`, bare URLs) from each topic page `<title>` / og:title.
fn enrich_series_titles(client: &Arc<Client>, series: &mut [Series]) {
    let mut handles = Vec::new();
    for (i, s) in series.iter().enumerate() {
        if !is_weak_series_title(&s.title, &s.topic_id) {
            continue;
        }
        let client = Arc::clone(client);
        let url = s.url.clone();
        let topic_id = s.topic_id.clone();
        handles.push(thread::spawn(move || {
            let html = fetch_html_with(&client, &url).ok()?;
            let title = title_from_vk_topic_html(&html, &topic_id)?;
            Some((i, title))
        }));
    }
    for h in handles {
        if let Ok(Some((i, title))) = h.join() {
            if let Some(s) = series.get_mut(i) {
                s.title = title;
            }
        }
    }
}

/// Strip any existing `offset=` and point at `offset`.
fn topic_page_url(topic_url: &str, offset: u32) -> String {
    let (base, query) = match topic_url.split_once('?') {
        Some((b, q)) => (b, q),
        None => (topic_url, ""),
    };
    let mut params: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty() && !p.starts_with("offset="))
        .collect();
    let offset_param = format!("offset={offset}");
    if offset > 0 {
        params.push(&offset_param);
    }
    if params.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", params.join("&"))
    }
}

/// Smallest `offset=` value strictly greater than `current` found in the page links.
fn next_offset_from_html(html: &str, current: u32) -> Option<u32> {
    let document = scraper::Html::parse_document(html);
    let sel = scraper::Selector::parse("a[href*='offset=']").ok()?;
    let mut best: Option<u32> = None;
    for a in document.select(&sel) {
        let href = a.value().attr("href").unwrap_or("");
        for part in href.split("offset=").skip(1) {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            let Ok(off) = digits.parse::<u32>() else {
                continue;
            };
            if off > current && best.map(|b| off < b).unwrap_or(true) {
                best = Some(off);
            }
        }
    }
    best
}

/// Walk every page of a VK topic (`offset=`) and merge the PDF links, deduplicated by URL.
pub fn fetch_topic(topic_url: &str) -> Result<Vec<PdfItem>, VkError> {
    let base = absolute_vk_url(topic_url);
    let _ = Url::parse(&base)?;
    // Same minimal client as the board crawl: a rich `Accept` header makes VK
    // serve a login shell without `page_doc_row` /doc attachments.
    let client = vk_board_client()?;

    let mut out: Vec<PdfItem> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut offset = 0u32;

    for page in 0..TOPIC_MAX_PAGES {
        let url = topic_page_url(&base, offset);
        let html = match fetch_html_with(&client, &url) {
            Ok(h) => h,
            // The first page must work; later pages just end the walk.
            Err(e) if page == 0 => return Err(e),
            Err(_) => break,
        };

        if page == 0 && !html.contains("page_doc_row") && !html.contains("/doc") {
            // Likely a login/empty shell (rich Accept used to trigger this).
            if looks_like_login_wall(&html) {
                return Err(VkError::Message(
                    "VK topic page looks like a login wall (no documents). Try again later."
                        .into(),
                ));
            }
        }

        let mut new = 0usize;
        for item in parse_topic(&html) {
            if seen.insert(item.url.clone()) {
                out.push(item);
                new += 1;
            }
        }
        // Current VK UI: page by the embedded `board.getComments` count.
        if let Some((req_offset, n, total)) = super::embedded_api::topic_comments_paging(&html) {
            let next = req_offset + n;
            if n == 0 || next >= total || next <= offset {
                break;
            }
            offset = next;
            continue;
        }

        // Empty first page is a real "no PDFs"; later empty pages end pagination.
        if new == 0 {
            break;
        }

        let next = next_offset_from_html(&html, offset).unwrap_or(offset + TOPIC_PAGE_SIZE);
        if next <= offset {
            break;
        }
        offset = next;
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_query_substring() {
        assert!(matches_query("LES SCHTROUMPFS", "schtroumpfs"));
        assert!(!matches_query("TINTIN", "schtroumpfs"));
    }

    #[test]
    fn builds_topic_page_urls() {
        let base = "https://vk.ru/topic-203785966_49421486";
        assert_eq!(topic_page_url(base, 0), base);
        assert_eq!(topic_page_url(base, 20), format!("{base}?offset=20"));
        assert_eq!(
            topic_page_url(&format!("{base}?offset=40"), 60),
            format!("{base}?offset=60")
        );
        assert_eq!(
            topic_page_url(&format!("{base}?post=7&offset=40"), 0),
            format!("{base}?post=7")
        );
    }

    #[test]
    fn finds_next_offset_in_pager() {
        let html = r#"<html><body>
            <a href="/topic-1_2?offset=0">1</a>
            <a href="/topic-1_2?offset=40">3</a>
            <a href="/topic-1_2?offset=20">2</a>
        </body></html>"#;
        assert_eq!(next_offset_from_html(html, 0), Some(20));
        assert_eq!(next_offset_from_html(html, 20), Some(40));
        assert_eq!(next_offset_from_html(html, 40), None);
    }

    #[test]
    fn parses_board_topic_count_from_meta() {
        let html = r#"<meta name="description" content="Au Phil Des Bulles's discussions: 4334 topics" />
            <span class="ui_crumb_count">4,334</span>
            count: 4334,"#;
        assert_eq!(parse_board_topic_count(html), Some(4334));
        assert_eq!((4334 + BOARD_PAGE_SIZE - 1) / BOARD_PAGE_SIZE, 109);
    }

    #[test]
    fn parses_grouped_crumb_count() {
        assert_eq!(parse_grouped_int(r#"class="ui_crumb_count">4,334</span>"#), Some(4334));
        assert_eq!(parse_grouped_int("count>12</"), Some(12));
        // Crumb alone with thousands separator (the 1/1 pages bug).
        assert_eq!(
            parse_board_topic_count(r#"<span class="ui_crumb_count">4,334</span>"#),
            Some(4334)
        );
    }
}
