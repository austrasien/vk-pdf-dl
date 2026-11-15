use scraper::{Html, Selector};

use crate::models::Series;

use super::client::absolute_vk_url;

/// Parse VK board search / board listing pages (`blst_row` / `blst_title`).
pub fn parse_search(html: &str) -> Vec<Series> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // Current VK UI: results are embedded API JSON (`board.search` / `board.getTopics`).
    let mut json_hits = Vec::new();
    if let Some(Ok(resp)) = super::embedded_api::method_response(html, "board.search") {
        json_hits.extend(super::embedded_api::series_from_board_search(&resp));
    }
    json_hits.extend(super::embedded_api::series_from_board_topics(html));
    for s in json_hits {
        if seen.insert(s.url.clone()) {
            out.push(s);
        }
    }
    if !out.is_empty() {
        return out;
    }

    // Prefer a tolerant scan: VK board HTML is large/messy and scraper sometimes
    // misses `a.blst_title` rows that a simple string scan still finds.
    parse_blst_titles_raw(html, &mut out, &mut seen);

    // Logged-in board search (`?act=search&q=`) renders hits as `bp_topic` links.
    parse_bp_topic_titles_raw(html, &mut out, &mut seen);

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
                if href.contains("offset=") || href.contains("scroll=") || href.contains("post=") {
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
    decode_basic_entities(&t)
}

fn decode_basic_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[..=semi];
            let decoded = match ent {
                "&amp;" => Some("&"),
                "&lt;" => Some("<"),
                "&gt;" => Some(">"),
                "&quot;" => Some("\""),
                "&nbsp;" | "&#160;" => Some(" "),
                "&#39;" | "&apos;" => Some("'"),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push_str(ch);
                rest = &rest[semi + 1..];
                continue;
            }
            // Numeric &#201; / &#xC9;
            if let Some(num) = ent
                .strip_prefix("&#x")
                .or_else(|| ent.strip_prefix("&#X"))
                .and_then(|s| s.strip_suffix(';'))
            {
                if let Ok(code) = u32::from_str_radix(num, 16) {
                    if let Some(c) = char::from_u32(code) {
                        out.push(c);
                        rest = &rest[semi + 1..];
                        continue;
                    }
                }
            } else if let Some(num) = ent.strip_prefix("&#").and_then(|s| s.strip_suffix(';')) {
                if let Ok(code) = num.parse::<u32>() {
                    if let Some(c) = char::from_u32(code) {
                        out.push(c);
                        rest = &rest[semi + 1..];
                        continue;
                    }
                }
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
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

/// `?act=search` hits: `<span class="bp_topic">… in the topic <a href="/topic-…">TITLE</a>`
fn parse_bp_topic_titles_raw(
    html: &str,
    out: &mut Vec<Series>,
    seen: &mut std::collections::HashSet<String>,
) {
    for marker in [r#"class="bp_topic""#, r#"class='bp_topic'"#] {
        let mut from = 0usize;
        while let Some(rel) = html[from..].find(marker) {
            let start = from + rel;
            let window_end = (start + 800).min(html.len());
            let window = &html[start..window_end];
            from = start + marker.len();

            // Prefer the topic title link (no post=), not "Go to the comment".
            let mut href_from = 0usize;
            while let Some(rel_h) = window[href_from..].find("href=") {
                let abs = href_from + rel_h;
                let Some(href) = anchor_href(&window[abs..]) else {
                    href_from = abs + 5;
                    continue;
                };
                href_from = abs + 5;
                if !href.contains("topic-") || href.contains("post=") || href.contains("offset=") {
                    continue;
                }
                let Some(title_raw) = anchor_inner_text(&window[abs..]) else {
                    continue;
                };
                let title = clean_title(&title_raw);
                if title.is_empty()
                    || title.chars().all(|c| c.is_ascii_digit())
                    || title.eq_ignore_ascii_case("go to the comment")
                {
                    continue;
                }
                push_series(out, seen, href, &title);
                break;
            }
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
    fn parses_bp_topic_search_hit() {
        let html = r#"
        <div class="bp_info">
          <span class="bp_topic">&#8194;in the topic <a href="/topic-203785966_47466297" onclick="return Board.searchGo(this, event)">LES L&#201;GENDAIRES</a></span>
        </div>
        <div class="bp_info">
          <span class="bp_topic">in the topic <a href="/topic-203785966_111">VOS DEMANDES / YOUR REQUESTS</a></span>
        </div>"#;
        let series = parse_search(html);
        assert_eq!(series.len(), 2);
        assert!(series.iter().any(|s| s.title == "LES LÉGENDAIRES"));
        assert!(series.iter().any(|s| s.title.contains("VOS DEMANDES")));
    }

    #[test]
    fn decodes_numeric_entities() {
        assert_eq!(decode_basic_entities("L&#201;GENDAIRES"), "LÉGENDAIRES");
        assert_eq!(decode_basic_entities("A &amp; B"), "A & B");
    }
}
