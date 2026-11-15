use scraper::{Html, Selector};
use std::collections::HashSet;

use crate::models::PdfItem;

use super::client::absolute_vk_url;

/// Parse PDF / document attachments from a VK topic HTML page.
pub fn parse_topic(html: &str) -> Vec<PdfItem> {
    let document = Html::parse_document(html);
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    // Current VK UI: attachments come from the embedded `board.getComments` JSON.
    for item in super::embedded_api::pdfs_from_topic_comments(html) {
        if seen.insert(item.url.clone()) {
            out.push(item);
        }
    }
    if !out.is_empty() {
        return out;
    }

    // Classic page_doc_row blocks
    if let Ok(row_sel) = Selector::parse(".page_doc_row, a.page_doc_row, .SecondaryAttachment") {
        for row in document.select(&row_sel) {
            if let Some(item) = pdf_from_doc_row(&row) {
                if seen.insert(item.url.clone()) {
                    out.push(item);
                }
            }
        }
    }

    // Direct anchors: /doc… with &dl=.pdf or .pdf in href/text
    if let Ok(a_sel) = Selector::parse("a[href]") {
        for a in document.select(&a_sel) {
            let href = a.value().attr("href").unwrap_or("").trim();
            if href.is_empty() {
                continue;
            }
            if !is_likely_pdf_href(href) && !is_vk_doc_href(href) {
                continue;
            }
            let title = anchor_title(&a, href);
            if is_vk_doc_href(href) && !is_likely_pdf_href(href) && !looks_like_pdf_title(&title) {
                // Keep docs that advertise PDF in nearby description
                let parent_text = a
                    .parent()
                    .and_then(|n| scraper::ElementRef::wrap(n))
                    .map(|e| e.text().collect::<String>())
                    .unwrap_or_default();
                if !looks_like_pdf_title(&parent_text) && !parent_text.to_ascii_lowercase().contains("pdf") {
                    continue;
                }
            }
            let url = absolute_vk_url(href);
            if !seen.insert(url.clone()) {
                continue;
            }
            out.push(PdfItem {
                title: sanitize_title(&title),
                url,
                size_label: None,
            });
        }
    }

    out
}

fn pdf_from_doc_row(row: &scraper::ElementRef<'_>) -> Option<PdfItem> {
    let a_sel = Selector::parse("a[href]").ok()?;
    let mut best_href: Option<String> = None;
    let mut title = String::new();

    for a in row.select(&a_sel) {
        let href = a.value().attr("href")?.trim();
        if href.is_empty() {
            continue;
        }
        let classes = a.value().attr("class").unwrap_or("");
        let text = a.text().collect::<String>();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");

        if classes.contains("page_doc_title")
            || classes.contains("SecondaryAttachment__childrenText")
            || classes.contains("page_doc_icon")
            || is_vk_doc_href(href)
            || is_likely_pdf_href(href)
        {
            if best_href.is_none() || classes.contains("page_doc_title") || is_likely_pdf_href(href) {
                best_href = Some(href.to_string());
            }
            if !text.is_empty() && (classes.contains("page_doc_title") || title.is_empty()) {
                title = text;
            }
        }
    }

    let href = best_href?;
    if !is_vk_doc_href(&href) && !is_likely_pdf_href(&href) {
        return None;
    }

    let row_text = row.text().collect::<String>();
    if !is_likely_pdf_href(&href) && !looks_like_pdf_title(&title) && !row_text.to_ascii_lowercase().contains("pdf") {
        return None;
    }

    let size_label = extract_size_label(&row_text);
    if title.is_empty() {
        title = filename_from_url(&href).unwrap_or_else(|| "document.pdf".into());
    }

    Some(PdfItem {
        title: sanitize_title(&title),
        url: absolute_vk_url(&href),
        size_label,
    })
}

fn anchor_title(a: &scraper::ElementRef<'_>, href: &str) -> String {
    let text = a.text().collect::<String>();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text.is_empty() {
        return text;
    }
    if let Some(t) = a.value().attr("title") {
        if !t.trim().is_empty() {
            return t.trim().to_string();
        }
    }
    filename_from_url(href).unwrap_or_else(|| "document.pdf".into())
}

fn is_vk_doc_href(href: &str) -> bool {
    let h = href.to_ascii_lowercase();
    h.contains("/doc") || h.contains("docs.vk.") || h.contains("doc.php")
}

fn is_likely_pdf_href(href: &str) -> bool {
    let h = href.to_ascii_lowercase();
    h.contains(".pdf") || (h.contains("dl=") && h.contains("pdf")) || h.contains("mime=pdf")
}

fn looks_like_pdf_title(title: &str) -> bool {
    title.to_ascii_lowercase().contains(".pdf") || title.to_ascii_lowercase().ends_with("pdf")
}

fn filename_from_url(href: &str) -> Option<String> {
    // Prefer &dl= filename
    if let Some(idx) = href.find("dl=") {
        let rest = &href[idx + 3..];
        let end = rest.find('&').unwrap_or(rest.len());
        let name = urlencoding::decode(&rest[..end]).ok()?.into_owned();
        if !name.is_empty() {
            return Some(name);
        }
    }
    let path = href.split('?').next().unwrap_or(href);
    let name = path.rsplit('/').next()?;
    if name.to_ascii_lowercase().ends_with(".pdf") {
        Some(name.to_string())
    } else {
        None
    }
}

fn extract_size_label(text: &str) -> Option<String> {
    // e.g. "PDF, 12.4 MB" or "PDF · 3 MB"
    let lower = text.to_ascii_lowercase();
    if let Some(idx) = lower.find("pdf") {
        let slice = text[idx..].chars().take(40).collect::<String>();
        let cleaned = slice.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.len() > 3 {
            return Some(cleaned);
        }
    }
    None
}

fn sanitize_title(title: &str) -> String {
    crate::models::clean_pdf_title(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pdf_docs_from_fixture() {
        let html = include_str!("../../tests/fixtures/topic.html");
        let items = parse_topic(html);
        assert!(items.len() >= 2, "expected PDFs, got {:?}", items);
        assert!(items.iter().all(|i| i.url.contains("doc") || i.url.contains(".pdf")));
        assert!(items.iter().any(|i| i.title.to_ascii_lowercase().contains("pdf") || i.url.contains("pdf")));
    }

    #[test]
    fn parses_tintin_live_shaped_docs() {
        let html = include_str!("../../tests/fixtures/tintin_topic_live.html");
        let items = parse_topic(html);
        assert!(
            items.len() >= 5,
            "expected Tintin PDFs from live-shaped HTML, got {}",
            items.len()
        );
        assert!(items.iter().any(|i| i.title.to_ascii_lowercase().contains("soviets")));
    }
}
