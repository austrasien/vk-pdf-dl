use scraper::{Html, Selector};

use crate::models::Series;

use super::client::absolute_vk_url;

/// Parse VK board search / board listing pages (`blst_row` / `blst_title`).
pub fn parse_search(html: &str) -> Vec<Series> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // Prefer a tolerant scan: VK board HTML is large/messy and scraper sometimes
    // misses `a.blst_title` rows that a simple string scan still finds.
    parse_blst_titles_raw(html, &mut out, &mut seen);

    if out.is_empty() {
        let document = Html::parse_document(html);
        if let Ok(sel) = Selector::parse("a.blst_title") {
            for a in document.select(&sel) {
                let href = a.value().attr("href").unwrap_or("").trim();
                if href.is_empty() {
                    continue;
                }
                let title = a.text().collect::<String>();
                let title = clean_title(&title);
                if title.is_empty() {
                    continue;
                }
                push_series(&mut out, &mut seen, href, &title);
            }
        }
    }

    // Fallback: any topic-* link with non-empty text (skip pagination-only digits)
    if out.is_empty() {
        let document = Html::parse_document(html);
        if let Ok(sel) = Selector::parse("a[href*='topic-']") {
            for a in document.select(&sel) {
                let href = a.value().attr("href").unwrap_or("").trim();
                let title = clean_title(&a.text().collect::<String>());
                if title.is_empty() || title.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                if href.contains("offset=") || href.contains("scroll=") {
                    continue;
                }
                push_series(&mut out, &mut seen, href, &title);
            }
        }
    }

    out
}

fn clean_title(raw: &str) -> String {
    let t = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    // VK sometimes leaves entities in attribute-less inner HTML.
    t.replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&nbsp;", " ")
}

fn push_series(out: &mut Vec<Series>, seen: &mut std::collections::HashSet<String>, href: &str, title: &str) {
    if let Some(series) = series_from_href(href, title) {
        if seen.insert(series.url.clone()) {
            out.push(series);
        }
    }
}

/// String-scan `class="blst_title" … href="…" …>TITLE</a>` (and slight variants).
fn parse_blst_titles_raw(
    html: &str,
    out: &mut Vec<Series>,
    seen: &mut std::collections::HashSet<String>,
) {
    // Match the class attribute specifically — not `blst_title_wrap`.
    for marker in [r#"class="blst_title""#, r#"class='blst_title'"#] {
        let mut from = 0usize;
        while let Some(rel) = html[from..].find(marker) {
            let start = from + rel;
            let window_end = (start + 500).min(html.len());
            let window = &html[start..window_end];
            from = start + marker.len();

            let Some(href) = anchor_href(window) else {
                continue;
            };
            if href.contains("offset=") || href.contains("scroll=") {
                continue;
            }
            let Some(title_raw) = anchor_inner_text(window) else {
                continue;
            };
            let title = clean_title(&title_raw);
            if title.is_empty() || title.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            push_series(out, seen, href, &title);
        }
    }
}

fn anchor_href(window: &str) -> Option<&str> {
    let marker = "href=";
    let idx = window.find(marker)?;
    let rest = &window[idx + marker.len()..];
    let rest = rest.trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let body = &rest[1..];
    let end = body.find(quote)?;
    Some(&body[..end])
}

fn anchor_inner_text(window: &str) -> Option<&str> {
    let gt = window.find('>')?;
    let after = &window[gt + 1..];
    let end = after.find("</a>").or_else(|| after.find("</A>"))?;
    Some(&after[..end])
}

fn series_from_href(href: &str, title: &str) -> Option<Series> {
    let url = absolute_vk_url(href);
    let topic_id = extract_topic_id(&url)?;
    // Canonical topic URL without offset/scroll
    let canonical = format!("https://vk.ru/topic-{topic_id}");
    Some(Series {
        title: title.to_string(),
        url: canonical,
        topic_id,
    })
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
    fn parses_blst_title_fixture() {
        let html = include_str!("../../tests/fixtures/search.html");
        let series = parse_search(html);
        assert!(!series.is_empty(), "expected series from fixture");
        assert!(series
            .iter()
            .any(|s| s.title.contains("Asterix") || s.url.contains("topic-")));
        assert!(series[0].url.starts_with("https://vk.ru/topic-"));
    }

    #[test]
    fn parses_live_shaped_tintin_row() {
        let html = r#"
        <div class="blst_title_wrap">
          <a class="blst_title" href="/topic-203785966_47429115" onclick="return nav.go(this, event)">TINTIN</a>
        </div>
        <div class="blst_title_wrap">
          <a class="blst_title" href="/topic-203785966_47499018">TINTIN - PARODIES, PASTICHES &amp; PIRATES</a>
        </div>"#;
        let series = parse_search(html);
        assert_eq!(series.len(), 2);
        assert!(series.iter().any(|s| s.title == "TINTIN"));
        assert!(series.iter().any(|s| s.title.contains("PARODIES") && s.title.contains('&')));
    }
}
