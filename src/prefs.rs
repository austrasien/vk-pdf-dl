use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::download::PARALLEL_DEFAULT;
use crate::i18n::Lang;
use crate::vk::SearchEngine;

const DEFAULT_BOARD_ID: &str = "203785966";
const DEFAULT_QUERY: &str = "tintin";

/// User settings persisted to `$XDG_CONFIG_HOME/vk-pdf-dl/config.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Prefs {
    /// `fr` or `en`.
    pub lang: String,
    /// `bing`, `brave`, or `google`.
    pub search_engine: String,
    /// Parallel downloads, 1–10.
    pub parallel: usize,
    pub board_id: String,
    pub download_dir: String,
    #[serde(default)]
    pub query: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            lang: "fr".into(),
            search_engine: "bing".into(),
            parallel: PARALLEL_DEFAULT,
            board_id: DEFAULT_BOARD_ID.into(),
            download_dir: default_download_dir().display().to_string(),
            query: Some(DEFAULT_QUERY.into()),
        }
    }
}

impl Prefs {
    /// Read the config file, falling back to defaults on any error.
    pub fn load() -> Self {
        let Some(path) = config_file() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = config_file() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }

    pub fn lang(&self) -> Lang {
        match self.lang.as_str() {
            "en" => Lang::En,
            _ => Lang::Fr,
        }
    }

    pub fn set_lang(&mut self, lang: Lang) {
        self.lang = match lang {
            Lang::Fr => "fr",
            Lang::En => "en",
        }
        .into();
    }

    pub fn search_engine(&self) -> SearchEngine {
        match self.search_engine.as_str() {
            "brave" => SearchEngine::Brave,
            "google" => SearchEngine::Google,
            _ => SearchEngine::Bing,
        }
    }

    pub fn set_search_engine(&mut self, engine: SearchEngine) {
        self.search_engine = match engine {
            SearchEngine::Bing => "bing",
            SearchEngine::Brave => "brave",
            SearchEngine::Google => "google",
        }
        .into();
    }

    pub fn parallel(&self) -> usize {
        self.parallel.clamp(1, crate::download::PARALLEL_MAX)
    }

    pub fn download_dir(&self) -> PathBuf {
        if self.download_dir.trim().is_empty() {
            default_download_dir()
        } else {
            PathBuf::from(&self.download_dir)
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("vk-pdf-dl"));
        }
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config").join("vk-pdf-dl"))
}

fn config_file() -> Option<PathBuf> {
    Some(config_dir()?.join("config.json"))
}

/// Separate from `config.json` so the session cookie isn't mixed into prefs dumps.
pub fn vk_cookies_file() -> Option<PathBuf> {
    Some(config_dir()?.join("vk-cookies.txt"))
}

/// Cookie header value for authenticated VK downloads (`remixsid=…`).
/// Prefers `VK_PDF_DL_COOKIES`, then `vk-cookies.txt`.
pub fn load_vk_cookies() -> Option<String> {
    if let Ok(env) = std::env::var("VK_PDF_DL_COOKIES") {
        let t = env.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    let path = vk_cookies_file()?;
    let text = std::fs::read_to_string(path).ok()?;
    let t = text.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

pub fn save_vk_cookies(value: &str) {
    let Some(path) = vk_cookies_file() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let trimmed = value.trim();
    // Never persist the UI mask / placeholders.
    if trimmed.is_empty() || trimmed.contains('•') {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let _ = std::fs::write(&path, format!("{trimmed}\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

fn default_download_dir() -> PathBuf {
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("download")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_onboarding_board_and_tintin() {
        let prefs = Prefs::default();
        assert_eq!(prefs.board_id, DEFAULT_BOARD_ID);
        assert_eq!(prefs.query.as_deref(), Some(DEFAULT_QUERY));
    }

    #[test]
    fn round_trips_through_json() {
        let mut prefs = Prefs::default();
        prefs.set_lang(Lang::En);
        prefs.set_search_engine(SearchEngine::Google);
        prefs.parallel = 7;
        prefs.query = Some("schtroumpfs".into());

        let text = serde_json::to_string(&prefs).expect("serialize");
        let back: Prefs = serde_json::from_str(&text).expect("deserialize");

        assert_eq!(back.lang(), Lang::En);
        assert_eq!(back.search_engine(), SearchEngine::Google);
        assert_eq!(back.parallel(), 7);
        assert_eq!(back.query.as_deref(), Some("schtroumpfs"));
    }

    #[test]
    fn clamps_parallel_and_tolerates_unknown_values() {
        let json = r#"{"lang":"kl","search_engine":"bing","parallel":99,
                       "board_id":"1","download_dir":""}"#;
        let prefs: Prefs = serde_json::from_str(json).expect("deserialize");
        assert_eq!(prefs.lang(), Lang::Fr);
        assert_eq!(prefs.search_engine(), SearchEngine::Bing);
        assert_eq!(prefs.parallel(), crate::download::PARALLEL_MAX);
        assert_eq!(prefs.download_dir(), default_download_dir());
        assert!(prefs.query.is_none());
    }
}
