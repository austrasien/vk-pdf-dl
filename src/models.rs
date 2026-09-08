use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Series {
    pub title: String,
    pub url: String,
    pub topic_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfItem {
    pub title: String,
    pub url: String,
    pub size_label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStatus {
    Queued,
    Running,
    /// Stopped by the user (or interrupted): the `.part` file is kept for resume.
    Paused,
    Done,
    Failed,
}

#[derive(Debug, Clone)]
pub struct DownloadJob {
    pub id: u64,
    pub title: String,
    pub url: String,
    pub dest: PathBuf,
    #[allow(dead_code)]
    pub status: DownloadStatus,
    #[allow(dead_code)]
    pub downloaded: u64,
    #[allow(dead_code)]
    pub total: Option<u64>,
    #[allow(dead_code)]
    pub error: Option<String>,
}

impl DownloadJob {
    #[allow(dead_code)]
    pub fn progress_fraction(&self) -> f64 {
        match (self.total, self.status) {
            (_, DownloadStatus::Done) => 1.0,
            (Some(total), _) if total > 0 => (self.downloaded as f64 / total as f64).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }
}

/// Keep letters (incl. accents), digits, spaces, `-`, `(`, `)`. Preserve a trailing `.pdf`.
pub fn clean_pdf_title(title: &str) -> String {
    let t = title.trim();
    let (stem, had_pdf) = if t.len() >= 4 && t.to_ascii_lowercase().ends_with(".pdf") {
        (&t[..t.len() - 4], true)
    } else {
        (t, false)
    };
    let stem: String = stem
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '(' | ')'))
        .collect();
    let stem = stem.split_whitespace().collect::<Vec<_>>().join(" ");
    if stem.is_empty() {
        "document.pdf".into()
    } else if had_pdf {
        format!("{stem}.pdf")
    } else {
        stem
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_punctuation_keeps_accents() {
        assert_eq!(
            clean_pdf_title("01 - Les Légendaires II. Les légendaires Origines"),
            "01 - Les Légendaires II Les légendaires Origines"
        );
        assert_eq!(
            clean_pdf_title("22. World Without : Les Éveillés.pdf"),
            "22 World Without Les Éveillés.pdf"
        );
        assert_eq!(
            clean_pdf_title(
                "01 - Les Légendaires \u{FFFD} II. Les Légendaires Origines - Danaël.pdf"
            ),
            "01 - Les Légendaires II Les Légendaires Origines - Danaël.pdf"
        );
    }
}
