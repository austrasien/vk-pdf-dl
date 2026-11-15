//! VK's current web UI ships server-side API responses as JSON inside the page
//! (`{"method":"board.search","request":{…},"response":{…}}`). This reads them.

use serde_json::Value;

use crate::models::{PdfItem, Series};

/// The embedded block for `method` (e.g. `board.search`), if present.
pub fn find_method_block(html: &str, method: &str) -> Option<Value> {
    let needle = format!(r#""method":"{method}""#);
    let mut from = 0usize;
    while let Some(rel) = html[from..].find(&needle) {
        let at = from + rel;
        from = at + needle.len();
        let Some(start) = html[..at].rfind('{') else {
            continue;
        };
        let mut stream = serde_json::Deserializer::from_str(&html[start..]).into_iter::<Value>();
        if let Some(Ok(v)) = stream.next() {
            if v.get("method").and_then(Value::as_str) == Some(method) {
                return Some(v);
            }
        }
    }
    None
}

/// `response` of an embedded block, or an error message when VK returned `error`.
pub fn method_response(html: &str, method: &str) -> Option<Result<Value, String>> {
    let block = find_method_block(html, method)?;
    if let Some(r) = block.get("response") {
        return Some(Ok(r.clone()));
    }
    let msg = block
        .get("error")
        .and_then(|e| e.get("error_msg").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| format!("{method}: no response"));
    Some(Err(msg))
}

fn owner_and_topic(item: &Value, topic_key: &str) -> Option<(i64, i64)> {
    let owner = item.get("owner_id").and_then(Value::as_i64)?;
    let topic = item.get(topic_key).and_then(Value::as_i64)?;
    Some((owner, topic))
}

fn series_from(owner: i64, topic: i64, title: &str) -> Series {
    let group = owner.abs();
    Series {
        title: title.trim().to_string(),
        url: format!("https://vk.ru/topic-{group}_{topic}"),
        topic_id: format!("{group}_{topic}"),
    }
}

/// Distinct topics from a `board.search` response: topic hits first, then
/// topics that only matched through a comment.
pub fn series_from_board_search(response: &Value) -> Vec<Series> {
    let Some(items) = response.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for pass_topics in [true, false] {
        for item in items {
            let is_topic = item.get("type").and_then(Value::as_str) == Some("topic");
            if is_topic != pass_topics {
                continue;
            }
            let key = if is_topic { "id" } else { "topic_id" };
            let Some((owner, topic)) = owner_and_topic(item, key) else {
                continue;
            };
            let title = item.get("topic_title").and_then(Value::as_str).unwrap_or("");
            if seen.insert(topic) {
                out.push(series_from(owner, topic, title));
            }
        }
    }
    out
}

/// Topics listed in an embedded `board.getTopics` response.
pub fn series_from_board_topics(html: &str) -> Vec<Series> {
    let Some(block) = find_method_block(html, "board.getTopics") else {
        return Vec::new();
    };
    let owner = block
        .get("request")
        .and_then(|r| r.get("group_id"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let Some(items) = block
        .get("response")
        .and_then(|r| r.get("items"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|it| {
            let id = it.get("id").and_then(Value::as_i64)?;
            let title = it.get("title").and_then(Value::as_str)?;
            Some(series_from(owner, id, title))
        })
        .collect()
}

/// Paging info of the embedded `board.getComments`: (request offset, items on page, total).
pub fn topic_comments_paging(html: &str) -> Option<(u32, u32, u32)> {
    let block = find_method_block(html, "board.getComments")?;
    let offset = block
        .get("request")
        .and_then(|r| r.get("offset"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let resp = block.get("response")?;
    let total = resp.get("count").and_then(Value::as_u64)? as u32;
    let n = resp
        .get("items")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0) as u32;
    Some((offset, n, total))
}

/// PDF doc attachments from the embedded `board.getComments` response.
pub fn pdfs_from_topic_comments(html: &str) -> Vec<PdfItem> {
    let Some(block) = find_method_block(html, "board.getComments") else {
        return Vec::new();
    };
    let Some(items) = block
        .get("response")
        .and_then(|r| r.get("items"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(atts) = item.get("attachments").and_then(Value::as_array) else {
            continue;
        };
        for att in atts {
            if att.get("type").and_then(Value::as_str) != Some("doc") {
                continue;
            }
            let Some(doc) = att.get("doc") else { continue };
            let ext = doc.get("ext").and_then(Value::as_str).unwrap_or("");
            let title = doc.get("title").and_then(Value::as_str).unwrap_or("");
            if !ext.eq_ignore_ascii_case("pdf") && !title.to_ascii_lowercase().ends_with(".pdf") {
                continue;
            }
            let Some(url) = doc.get("url").and_then(Value::as_str) else {
                continue;
            };
            let size_label = doc
                .get("size")
                .and_then(Value::as_u64)
                .map(|b| format!("{:.1} MB", b as f64 / 1_048_576.0));
            out.push(PdfItem {
                title: title.to_string(),
                url: url.to_string(),
                size_label,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &str = r#"<script>var x=[{"method":"board.search","request":{"q":"robin dubois"},"version":"5.289","response":{"count":3,"items":[
        {"type":"comment","id":155,"owner_id":-203785966,"topic_id":47386884,"topic_title":"HUMOUR"},
        {"type":"topic","id":47446118,"owner_id":-203785966,"topic_title":"ROBIN DUBOIS"},
        {"type":"comment","id":27010,"owner_id":-203785966,"topic_id":47446118,"topic_title":"ROBIN DUBOIS"}]}}];</script>"#;

    #[test]
    fn board_search_topics_first_and_deduped() {
        let resp = method_response(SEARCH, "board.search").unwrap().unwrap();
        let s = series_from_board_search(&resp);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].title, "ROBIN DUBOIS");
        assert_eq!(s[0].url, "https://vk.ru/topic-203785966_47446118");
        assert_eq!(s[0].topic_id, "203785966_47446118");
        assert_eq!(s[1].title, "HUMOUR");
    }

    #[test]
    fn error_block_is_reported() {
        let html = r#"{"method":"board.search","request":{},"error":{"error_code":5,"error_msg":"auth failed"}}"#;
        assert_eq!(
            method_response(html, "board.search"),
            Some(Err("auth failed".to_string()))
        );
        assert!(method_response("<html></html>", "board.search").is_none());
    }

    #[test]
    fn topic_pdfs_and_paging() {
        let html = r#"x={"method":"board.getComments","request":{"offset":20,"topic_id":1},"response":{"count":27,"items":[
            {"id":1,"attachments":[
                {"type":"photo","photo":{}},
                {"type":"doc","doc":{"title":"T01.pdf","ext":"pdf","size":2097152,"url":"https:\/\/vk.com\/doc1_2?hash=a"}},
                {"type":"doc","doc":{"title":"cover.jpg","ext":"jpg","url":"https:\/\/vk.com\/doc1_3"}}]},
            {"id":2}]}}"#;
        let pdfs = pdfs_from_topic_comments(html);
        assert_eq!(pdfs.len(), 1);
        assert_eq!(pdfs[0].url, "https://vk.com/doc1_2?hash=a");
        assert_eq!(pdfs[0].size_label.as_deref(), Some("2.0 MB"));
        assert_eq!(topic_comments_paging(html), Some((20, 2, 27)));
    }
}
