use std::collections::HashSet;

use scraper::{Html, Selector};

use crate::models::Series;

use super::client::absolute_vk_url;

/// Build a Google-style query for this board + free text.
/// Preferred form (works in browser): `"au phil des bulles" site:vk.ru "tintin"`.
#[allow(dead_code)]
pub fn site_query(board_id: &str, community_name: Option<&str>, query: &str) -> String {
    let board_id = board_id.trim();
    let q = query.trim();
    if let Some(name) = community_name.map(str::trim).filter(|s| !s.is_empty()) {
        format!("\"{name}\" site:vk.ru \"{q}\"")
    } else {
        format!("site:vk.ru/topic-{board_id} \"{q}\"")
    }
}

#[allow(dead_code)]
pub fn google_search_url(board_id: &str, community_name: Option<&str>, query: &str) -> String {
    format!(
        "https://www.google.com/search?q={}",
        urlencoding::encode(&site_query(board_id, community_name, query))
    )
}

#[allow(dead_code)]
pub fn brave_search_url(board_id: &str, community_name: Option<&str>, query: &str) -> String {
    format!(
        "https://search.brave.com/search?q={}",
        urlencoding::encode(&site_query(board_id, community_name, query))
    )
}

#[allow(dead_code)]
pub fn duckduckgo_search_url(board_id: &str, community_name: Option<&str>, query: &str) -> String {
    format!(
        "https://duckduckgo.com/?ia=web&t=h_&q={}",
        urlencoding::encode(&site_query(board_id, community_name, query))
    )
}

/// Parse DuckDuckGo HTML/lite results (`result__a` / `uddg=`).
/// Note: DDG often serves an anomaly/captcha page to non-browser clients.
pub fn parse_duckduckgo_results(html: &str, board_id: &str) -> Vec<Series> {
    let lower = html.to_ascii_lowercase();
    if lower.contains("anomaly.js") || lower.contains("challenge-form") {
        return Vec::new();
    }

    let board_id = board_id.trim();
    let prefix = format!("topic-{board_id}_");
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    // uddg=https%3A%2F%2Fvk.ru%2Ftopic-...
    for part in html.split("uddg=").skip(1) {
        let enc = part.split('&').next().unwrap_or("").split('"').next().unwrap_or("");
        let decoded = urlencoding::decode(enc).unwrap_or_default();
        if !decoded.contains(&prefix) {
            continue;
        }
        push_topic(&mut out, &mut seen, &decoded, board_id, None);
    }

    let document = Html::parse_document(html);
    if let Ok(sel) = Selector::parse("a.result__a, a.result-link, a[href*='topic-']") {
        for a in document.select(&sel) {
            let href = a.value().attr("href").unwrap_or("").trim();
            let href = if let Some(rest) = href.split("uddg=").nth(1) {
                urlencoding::decode(rest.split('&').next().unwrap_or(""))
                    .unwrap_or_default()
                    .into_owned()
            } else {
                href.to_string()
            };
            if !href.contains(&prefix) {
                continue;
            }
            let title = a.text().collect::<String>();
            push_topic(&mut out, &mut seen, &href, board_id, Some(&title));
        }
    }

    out
}

#[allow(dead_code)]
fn push_topic(
    out: &mut Vec<Series>,
    seen: &mut HashSet<String>,
    href: &str,
    board_id: &str,
    title: Option<&str>,
) {
    let url = absolute_vk_url(href);
    let Some(topic_id) = extract_topic_id(&url) else {
        return;
    };
    if !topic_id.starts_with(&format!("{board_id}_")) {
        return;
    }
    let canonical = format!("https://vk.ru/topic-{topic_id}");
    if !seen.insert(canonical.clone()) {
        return;
    }
    let title = title
        .map(|t| clean_search_title(t, &topic_id))
        .filter(|t| !t.is_empty() && t != &format!("topic-{topic_id}"))
        .unwrap_or_else(|| clean_search_title("", &topic_id));
    out.push(Series {
        title,
        url: canonical,
        topic_id,
    });
}

/// Parse Bing SERP HTML for `topic-{board_id}_*` hits.
/// Bing is currently the least blocked engine for plain HTTP clients.
pub fn parse_bing_results(html: &str, board_id: &str) -> Vec<Series> {
    let lower = html.to_ascii_lowercase();
    if lower.contains("captcha") && !html.contains("topic-") {
        return Vec::new();
    }

    let board_id = board_id.trim();
    let prefix = format!("topic-{board_id}_");
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let document = Html::parse_document(html);
    if let Ok(sel) = Selector::parse("a[href*='topic-']") {
        for a in document.select(&sel) {
            let href = a.value().attr("href").unwrap_or("").trim();
            if href.is_empty() || !href.contains(&prefix) {
                continue;
            }
            let url = absolute_vk_url(href);
            let Some(topic_id) = extract_topic_id(&url) else {
                continue;
            };
            if !topic_id.starts_with(&format!("{board_id}_")) {
                continue;
            }
            let canonical = format!("https://vk.ru/topic-{topic_id}");
            if !seen.insert(canonical.clone()) {
                continue;
            }
            let title = title_from_search_anchor(&a, &topic_id);
            out.push(Series {
                title,
                url: canonical,
                topic_id,
            });
        }
    }

    for s in collect_topics_from_raw_html(html, board_id) {
        if seen.insert(s.url.clone()) {
            out.push(s);
        }
    }

    out
}

/// Parse Brave Search HTML for `topic-{board_id}_*` hits.
pub fn parse_brave_results(html: &str, board_id: &str) -> Vec<Series> {
    let board_id = board_id.trim();
    let prefix = format!("topic-{board_id}_");
    let document = Html::parse_document(html);
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let Ok(sel) = Selector::parse("a[href*='topic-']") else {
        return collect_topics_from_raw_html(html, board_id);
    };

    for a in document.select(&sel) {
        let href = a.value().attr("href").unwrap_or("").trim();
        if href.is_empty() || !href.contains(&prefix) {
            continue;
        }
        let url = absolute_vk_url(href);
        let Some(topic_id) = extract_topic_id(&url) else {
            continue;
        };
        if !topic_id.starts_with(&format!("{board_id}_")) {
            continue;
        }
        let canonical = format!("https://vk.ru/topic-{topic_id}");
        if !seen.insert(canonical.clone()) {
            continue;
        }

        let title = title_from_search_anchor(&a, &topic_id);
        out.push(Series {
            title,
            url: canonical,
            topic_id,
        });
    }

    // Brave often buries extra hits in JSON / bare URLs — pick those up too.
    for s in collect_topics_from_raw_html(html, board_id) {
        if seen.insert(s.url.clone()) {
            out.push(s);
        }
    }

    out
}

/// Scan raw SERP HTML for every `topic-{board_id}_…` occurrence (links, JSON, crumbs).
fn collect_topics_from_raw_html(html: &str, board_id: &str) -> Vec<Series> {
    let board_id = board_id.trim();
    let marker = format!("topic-{board_id}_");
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = html;
    while let Some(idx) = rest.find(&marker) {
        let from = &rest[idx + "topic-".len()..];
        let id: String = from
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '_')
            .collect();
        rest = &from[id.len().min(from.len())..];
        if !id.contains('_') || !id.starts_with(&format!("{board_id}_")) {
            continue;
        }
        let canonical = format!("https://vk.ru/topic-{id}");
        if !seen.insert(canonical.clone()) {
            continue;
        }
        out.push(Series {
            title: format!("topic-{id}"),
            url: canonical,
            topic_id: id,
        });
    }
    out
}

/// Best-effort title from a SERP anchor (text, attributes, nearby heading).
fn title_from_search_anchor(a: &scraper::ElementRef<'_>, topic_id: &str) -> String {
    let mut candidates: Vec<String> = Vec::new();

    let text = a.text().collect::<String>();
    if !text.trim().is_empty() {
        candidates.push(text);
    }
    for attr in ["title", "aria-label", "data-title"] {
        if let Some(v) = a.value().attr(attr) {
            if !v.trim().is_empty() {
                candidates.push(v.to_string());
            }
        }
    }

    // Climb a few ancestors for a heading / title class (Brave result cards).
    let mut node = a.parent();
    for _ in 0..6 {
        let Some(parent) = node else { break };
        if let Some(el) = scraper::ElementRef::wrap(parent) {
            let name = el.value().name();
            let class = el.value().attr("class").unwrap_or("");
            let looks_title = matches!(name, "h1" | "h2" | "h3" | "h4")
                || class.contains("title")
                || class.contains("Title")
                || class.contains("snippet");
            if looks_title {
                let t = el.text().collect::<String>();
                if !t.trim().is_empty() {
                    candidates.push(t);
                }
            }
        }
        node = parent.parent();
    }

    for raw in candidates {
        let cleaned = clean_search_title(&raw, topic_id);
        if !is_weak_series_title(&cleaned, topic_id) {
            return cleaned;
        }
    }

    format!("topic-{topic_id}")
}

/// True when the title is just a placeholder / URL, not a human series name.
pub fn is_weak_series_title(title: &str, topic_id: &str) -> bool {
    let t = title.trim();
    if t.is_empty() {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    let placeholder = format!("topic-{}", topic_id.to_ascii_lowercase());
    if lower == placeholder {
        return true;
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return true;
    }
    if lower.contains("vk.ru/") || lower.contains("vk.com/") {
        return true;
    }
    false
}

/// Pull a readable name from a VK topic HTML `<title>` / og:title.
pub fn title_from_vk_topic_html(html: &str, topic_id: &str) -> Option<String> {
    let document = Html::parse_document(html);
    let mut raw = String::new();
    if let Ok(sel) = Selector::parse("meta[property='og:title']") {
        if let Some(m) = document.select(&sel).next() {
            if let Some(c) = m.value().attr("content") {
                raw = c.to_string();
            }
        }
    }
    if raw.trim().is_empty() {
        if let Ok(sel) = Selector::parse("title") {
            if let Some(t) = document.select(&sel).next() {
                raw = t.text().collect::<String>();
            }
        }
    }
    if raw.trim().is_empty() {
        return None;
    }
    let cleaned = clean_vk_document_title(&raw);
    if is_weak_series_title(&cleaned, topic_id) {
        None
    } else {
        Some(cleaned)
    }
}

/// "TINTIN | Au Phil Des Bulles | VK" → "TINTIN"
fn clean_vk_document_title(raw: &str) -> String {
    let mut t = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    for sep in [" | ", " — ", " - "] {
        if let Some((main, rest)) = t.split_once(sep) {
            let rest_l = rest.to_ascii_lowercase();
            // Drop trailing site/community crumbs, keep the left-most meaningful bit.
            if rest_l.contains("vk")
                || rest_l.contains("phil")
                || rest_l.contains("bulles")
                || main.chars().count() >= 2
            {
                t = main.trim().to_string();
                break;
            }
        }
    }
    t.trim().to_string()
}

/// Parse Google SERP when it actually returns links (often empty for bots).
#[allow(dead_code)]
pub fn parse_google_results(html: &str, board_id: &str) -> Vec<Series> {
    if html.to_ascii_lowercase().contains("enablejs") || html.contains("/sorry/") {
        return Vec::new();
    }

    let board_id = board_id.trim();
    let prefix = format!("topic-{board_id}_");
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    // /url?q=https://vk.ru/topic-...
    for cap in html.split("/url?q=").skip(1) {
        let enc = cap.split('&').next().unwrap_or("");
        let decoded = urlencoding::decode(enc).unwrap_or_default();
        if !decoded.contains(&prefix) {
            continue;
        }
        let url = decoded.split('#').next().unwrap_or(&decoded).to_string();
        let Some(topic_id) = extract_topic_id(&url) else {
            continue;
        };
        let canonical = format!("https://vk.ru/topic-{topic_id}");
        if !seen.insert(canonical.clone()) {
            continue;
        }
        out.push(Series {
            title: format!("topic-{topic_id}"),
            url: canonical,
            topic_id,
        });
    }

    // Direct hrefs
    let document = Html::parse_document(html);
    if let Ok(sel) = Selector::parse("a[href*='topic-']") {
        for a in document.select(&sel) {
            let href = a.value().attr("href").unwrap_or("");
            let href = if let Some(rest) = href.strip_prefix("/url?q=") {
                urlencoding::decode(rest.split('&').next().unwrap_or(""))
                    .unwrap_or_default()
                    .into_owned()
            } else {
                href.to_string()
            };
            if !href.contains(&prefix) {
                continue;
            }
            let url = absolute_vk_url(&href);
            let Some(topic_id) = extract_topic_id(&url) else {
                continue;
            };
            let canonical = format!("https://vk.ru/topic-{topic_id}");
            if !seen.insert(canonical.clone()) {
                continue;
            }
            let title = title_from_search_anchor(&a, &topic_id);
            out.push(Series {
                title,
                url: canonical,
                topic_id,
            });
        }
    }

    for s in collect_topics_from_raw_html(html, board_id) {
        if seen.insert(s.url.clone()) {
            out.push(s);
        }
    }

    out
}

fn clean_search_title(raw: &str, topic_id: &str) -> String {
    let mut t = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    // "Vk m.vk.ru › topic-203785966_123 TITLE | Au Phil Des Bulles"
    if let Some(idx) = t.to_ascii_lowercase().find(&format!("topic-{topic_id}")) {
        t = t[idx + format!("topic-{topic_id}").len()..].trim().to_string();
    }
    t = t
        .trim_start_matches(['›', '>', '|', '-', ' '])
        .to_string();
    if let Some((main, _)) = t.split_once(" | ") {
        t = main.trim().to_string();
    }
    if t.is_empty() {
        format!("topic-{topic_id}")
    } else {
        t
    }
}

fn extract_topic_id(url: &str) -> Option<String> {
    let marker = "topic-";
    let idx = url.find(marker)?;
    let rest = &url[idx + marker.len()..];
    let id: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '_')
        .collect();
    if id.contains('_') {
        Some(id)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bing_raw_topic_ids() {
        let html = r#"
        <html><body>
          <a href="https://vk.ru/topic-203785966_47429115">TINTIN | Au Phil Des Bulles</a>
          <cite>https://vk.ru/topic-203785966_47499018</cite>
        </body></html>"#;
        let series = parse_bing_results(html, "203785966");
        assert!(series.iter().any(|s| s.url.contains("47429115")));
        assert!(series.iter().any(|s| s.url.contains("47499018")));
    }

    #[test]
    fn site_query_uses_community_name() {
        let q = site_query("203785966", Some("Au Phil Des Bulles"), "tintin");
        assert_eq!(q, "\"Au Phil Des Bulles\" site:vk.ru \"tintin\"");
    }

    #[test]
    fn parses_brave_fixture() {
        let html = include_str!("../../tests/fixtures/brave_search.html");
        let series = parse_brave_results(html, "203785966");
        assert!(!series.is_empty());
        assert!(series.iter().any(|s| s.title.to_ascii_lowercase().contains("schtroumpf")
            || s.url.contains("topic-203785966_")));
    }

    #[test]
    fn cleans_vk_title_crumbs() {
        assert_eq!(
            clean_vk_document_title("TINTIN | Au Phil Des Bulles | VK"),
            "TINTIN"
        );
        assert!(!is_weak_series_title("TINTIN", "203785966_1"));
        assert!(is_weak_series_title(
            "topic-203785966_47499018",
            "203785966_47499018"
        ));
        assert!(is_weak_series_title(
            "https://vk.ru/topic-203785966_47499018",
            "203785966_47499018"
        ));
    }

    #[test]
    fn title_from_vk_html() {
        let html = r#"<html><head><title>LES AVENTURES DE TINTIN | Au Phil Des Bulles | VK</title></head></html>"#;
        let t = title_from_vk_topic_html(html, "203785966_47499018").expect("title");
        assert!(t.to_ascii_lowercase().contains("tintin"));
    }
}
