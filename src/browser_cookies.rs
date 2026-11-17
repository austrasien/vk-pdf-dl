//! Auto-discover a VK session cookie (`remixsid`) from local browsers.
//!
//! Supports Chromium-family profiles on Linux (Brave, Chrome, Chromium, Edge, …)
//! with OS-encrypted cookie DBs, and Firefox-family plaintext `cookies.sqlite`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aes::Aes128;
use cbc::Decryptor;
use cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use pbkdf2::pbkdf2_hmac;
use rusqlite::Connection;
use sha1::Sha1;

type Aes128CbcDec = Decryptor<Aes128>;

/// Cookie header suitable for VK downloads, if a logged-in browser session exists.
///
/// On each call (including every app launch): env override → fresh browser scan →
/// previously saved / manually pasted file.
pub fn discover_vk_cookie_header() -> Option<String> {
    if let Ok(env) = std::env::var("VK_PDF_DL_COOKIES") {
        let t = env.trim();
        if cookie_looks_usable(t) {
            return Some(normalize_cookie_header(t));
        }
    }
    if let Some(from_browser) = refresh_from_browsers() {
        return Some(from_browser);
    }
    if let Some(c) = crate::prefs::load_vk_cookies() {
        if cookie_looks_usable(&c) {
            return Some(normalize_cookie_header(&c));
        }
    }
    None
}

/// Re-scan local browsers and overwrite the cached cookie file.
/// Use when VK rejected the session (`vk_login_required`) or the user signed in mid-session.
pub fn refresh_from_browsers() -> Option<String> {
    // Env override still wins — never clobber an explicit session.
    if let Ok(env) = std::env::var("VK_PDF_DL_COOKIES") {
        let t = env.trim();
        if cookie_looks_usable(t) {
            return Some(normalize_cookie_header(t));
        }
    }

    let mut best: Option<(i64, String)> = None;
    for hit in discover_all() {
        let score = hit.last_access;
        let better = best
            .as_ref()
            .map(|(s, _)| score >= *s)
            .unwrap_or(true);
        if better {
            best = Some((score, hit.cookie_header));
        }
    }

    best.map(|(_, header)| {
        crate::prefs::save_vk_cookies(&header);
        header
    })
}

struct CookieHit {
    cookie_header: String,
    last_access: i64,
    #[allow(dead_code)]
    source: String,
}

fn discover_all() -> Vec<CookieHit> {
    let mut out = Vec::new();
    out.extend(discover_chromium_family());
    out.extend(discover_firefox_family());
    out
}

fn cookie_looks_usable(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.contains('•') || t.contains("auto depuis") || t.contains("auto from") {
        return false;
    }
    if let Some(rest) = t.strip_prefix("remixsid=") {
        let token = rest.split(';').next().unwrap_or("").trim();
        return token.len() >= 16;
    }
    // Bare remixsid value (no `key=`). Allow URL-safe / base64-ish chars.
    !t.contains('=')
        && t.len() >= 16
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+' | '/'))
}

fn normalize_cookie_header(s: &str) -> String {
    let t = s.trim();
    if t.contains('=') {
        t.to_string()
    } else {
        format!("remixsid={t}")
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn discover_chromium_family() -> Vec<CookieHit> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let mut dbs = Vec::new();

    // (label, cookies db path, libsecret application id)
    let candidates: &[(&str, PathBuf, &str)] = &[
        (
            "Brave Origin",
            home.join(".config/BraveSoftware/Brave-Origin/Default/Cookies"),
            "brave",
        ),
        (
            "Brave",
            home.join(".config/BraveSoftware/Brave-Browser/Default/Cookies"),
            "brave",
        ),
        (
            "Chromium",
            home.join(".config/chromium/Default/Cookies"),
            "chromium",
        ),
        (
            "Chrome",
            home.join(".config/google-chrome/Default/Cookies"),
            "chrome",
        ),
        (
            "Edge",
            home.join(".config/microsoft-edge/Default/Cookies"),
            "microsoft-edge",
        ),
        (
            "Vivaldi",
            home.join(".config/vivaldi/Default/Cookies"),
            "vivaldi",
        ),
    ];

    for (label, path, app) in candidates {
        if path.is_file() {
            dbs.push((label.to_string(), path.clone(), (*app).to_string()));
        }
    }

    // Extra profiles (Profile 1, …)
    for root_name in [
        "BraveSoftware/Brave-Origin",
        "BraveSoftware/Brave-Browser",
        "chromium",
        "google-chrome",
        "microsoft-edge",
        "vivaldi",
    ] {
        let root = home.join(".config").join(root_name);
        if let Ok(entries) = fs::read_dir(root) {
            for ent in entries.flatten() {
                let cookies = ent.path().join("Cookies");
                if cookies.is_file() {
                    let app = if root_name.contains("Brave") {
                        "brave"
                    } else if root_name.contains("chrome") {
                        "chrome"
                    } else if root_name.contains("edge") {
                        "microsoft-edge"
                    } else if root_name.contains("vivaldi") {
                        "vivaldi"
                    } else {
                        "chromium"
                    };
                    let label = format!("{root_name}/{}", ent.file_name().to_string_lossy());
                    if !dbs.iter().any(|(_, p, _)| p == &cookies) {
                        dbs.push((label, cookies, app.to_string()));
                    }
                }
            }
        }
    }

    let mut hits = Vec::new();
    for (label, path, app) in dbs {
        if let Some(hit) = read_chromium_vk_cookies(&path, &app, &label) {
            hits.push(hit);
        }
    }
    hits
}

fn read_chromium_vk_cookies(db_path: &Path, secret_app: &str, label: &str) -> Option<CookieHit> {
    let tmp = copy_db_to_temp(db_path)?;
    let conn = Connection::open_with_flags(
        &tmp,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;

    let keys = chromium_os_crypt_keys(secret_app);
    if keys.is_empty() {
        let _ = fs::remove_file(&tmp);
        return None;
    }

    // Pull the full VK session surface Brave actually sends — remixsid alone is not
    // enough for /doc… (VK 302s to login.vk.ru). Prefer one host's coherent set.
    // `p` / `sui` live on login.vk.ru: VK's `role=fast` re-login needs them to
    // refresh a stale remixsid, otherwise it drops the session and lands on `/`.
    let mut stmt = conn
        .prepare(
            "SELECT host_key, name, encrypted_value, COALESCE(last_access_utc, 0)
             FROM cookies
             WHERE (host_key LIKE '%vk.ru%' OR host_key LIKE '%vk.com%')
               AND (host_key NOT LIKE '%login.%' OR name IN ('p', 'sui'))
               AND host_key NOT LIKE '%id.vk%'
               AND host_key NOT LIKE '%bid.vk%'
               AND host_key NOT LIKE 'dev.vk%'
               AND (
                    name LIKE 'remix%'
                 OR name IN ('httoken', 'p', 'sui')
               )
             ORDER BY last_access_utc DESC",
        )
        .ok()?;

    // host_key -> rows; we'll merge vk.ru / .vk.ru (and vk.com) into one bucket.
    let mut by_host: std::collections::HashMap<String, Vec<(String, Vec<u8>, i64)>> =
        std::collections::HashMap::new();

    let rows = stmt
        .query_map([], |row| {
            let host: String = row.get(0)?;
            let name: String = row.get(1)?;
            let enc: Vec<u8> = row.get(2)?;
            let access: i64 = row.get(3)?;
            Ok((host, name, enc, access))
        })
        .ok()?;

    for row in rows.flatten() {
        let (host, name, enc, access) = row;
        if !is_useful_vk_cookie_name(&name) {
            continue;
        }
        by_host.entry(host).or_default().push((name, enc, access));
    }

    // Merge into site buckets so host-only `vk.ru` cookies (remixnsid) join `.vk.ru`.
    let mut buckets: std::collections::HashMap<String, Vec<(String, Vec<u8>, i64)>> =
        std::collections::HashMap::new();
    for (host, rows) in by_host {
        let bucket = if host.ends_with("vk.ru") {
            "vk.ru"
        } else if host.ends_with("vk.com") {
            "vk.com"
        } else {
            continue;
        };
        buckets.entry(bucket.into()).or_default().extend(rows);
    }

    let mut best: Option<(i64, String, std::collections::HashMap<String, String>)> = None;
    for (bucket, rows) in buckets {
        let mut rows = rows;
        rows.sort_by(|a, b| b.2.cmp(&a.2));
        let mut map = std::collections::HashMap::new();
        let mut best_access = 0i64;
        for (name, enc, access) in rows {
            best_access = best_access.max(access);
            if map.contains_key(&name) {
                continue;
            }
            let mut plain = None;
            for key in &keys {
                if let Some(p) = decrypt_chromium_value(key, &enc) {
                    plain = Some(p);
                    break;
                }
            }
            if let Some(plain) = plain {
                if !plain.is_empty() {
                    map.insert(name, plain);
                }
            }
        }
        let Some(sid) = map.get("remixsid") else {
            continue;
        };
        if sid.len() < 10 {
            continue;
        }
        // Prefer freshest bucket; tie-break toward vk.ru (Brave Origin default).
        let score = best_access + i64::from(bucket == "vk.ru");
        let better = best
            .as_ref()
            .map(|(s, _, _)| score >= *s)
            .unwrap_or(true);
        if better {
            best = Some((score, bucket, map));
        }
    }

    let Some((last_access, host, map)) = best else {
        let _ = fs::remove_file(&tmp);
        return None;
    };

    let mut names: Vec<String> = map.keys().cloned().collect();
    names.sort_by(|a, b| match (a.as_str() == "remixsid", b.as_str() == "remixsid") {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.cmp(b),
    });
    let parts: Vec<String> = names
        .iter()
        .filter_map(|n| map.get(n).map(|v| format!("{n}={v}")))
        .collect();

    let _ = fs::remove_file(&tmp);
    Some(CookieHit {
        cookie_header: parts.join("; "),
        last_access,
        source: format!("{label}/{host}"),
    })
}

fn is_useful_vk_cookie_name(name: &str) -> bool {
    matches!(
        name,
        "remixsid"
            | "remixnsid"
            | "remixstid"
            | "remixstlid"
            | "remixlgck"
            | "remixlang"
            | "remixdt"
            | "remixuas"
            | "remixua"
            | "remixuacck"
            | "remixgp"
            | "remixsuc"
            | "remixdmgr"
            | "remixsf"
            | "remixseenads"
            | "httoken"
            | "p"
            | "sui"
    )
}

fn libsecret_all_passwords(app: &str) -> Vec<Vec<u8>> {
    ensure_session_bus_env();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // First arg must be the secret-tool subcommand (`lookup`).
    let attempts: &[&[&str]] = &[
        &["lookup", "application", app],
        &["lookup", "application", "brave"],
        &["lookup", "application", "chromium"],
        &["lookup", "application", "chrome"],
        &[
            "lookup",
            "xdg:schema",
            "chrome_libsecret_os_crypt_password_v2",
            "application",
            app,
        ],
        &[
            "lookup",
            "xdg:schema",
            "chrome_libsecret_os_crypt_password_v2",
            "application",
            "brave",
        ],
        &["lookup", "service", "Brave Safe Storage", "account", "Brave"],
        &[
            "lookup",
            "service",
            "Chromium Safe Storage",
            "account",
            "Chromium",
        ],
        &["lookup", "service", "Chrome Safe Storage", "account", "Chrome"],
    ];
    for args in attempts {
        if let Ok(outp) = Command::new("secret-tool").args(*args).output() {
            if !outp.status.success() {
                continue;
            }
            let t = trim_ascii_ws(&outp.stdout);
            if !t.is_empty() && seen.insert(t.to_vec()) {
                out.push(t.to_vec());
            }
        }
    }
    out
}

/// `bash -lc` / some agent shells omit this; secret-tool then returns empty.
fn ensure_session_bus_env() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
        return;
    }
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        let sock = PathBuf::from(&runtime).join("bus");
        if sock.exists() {
            std::env::set_var(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", sock.display()),
            );
        }
    }
}

fn trim_ascii_ws(b: &[u8]) -> &[u8] {
    let start = b
        .iter()
        .position(|c| !c.is_ascii_whitespace())
        .unwrap_or(b.len());
    let end = b
        .iter()
        .rposition(|c| !c.is_ascii_whitespace())
        .map(|i| i + 1)
        .unwrap_or(start);
    &b[start..end]
}

fn chromium_os_crypt_keys(secret_app: &str) -> Vec<Vec<u8>> {
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for password in libsecret_all_passwords(secret_app) {
        let mut key = vec![0u8; 16];
        pbkdf2_hmac::<Sha1>(&password, b"saltysalt", 1, &mut key);
        if seen.insert(key.clone()) {
            keys.push(key);
        }
    }
    let mut peanuts = vec![0u8; 16];
    pbkdf2_hmac::<Sha1>(b"peanuts", b"saltysalt", 1, &mut peanuts);
    if seen.insert(peanuts.clone()) {
        keys.push(peanuts);
    }
    keys
}

fn decrypt_chromium_value(key: &[u8], encrypted: &[u8]) -> Option<String> {
    if encrypted.len() < 4 {
        return None;
    }
    let prefix = &encrypted[..3];
    if prefix != b"v10" && prefix != b"v11" {
        // Occasionally leftover plaintext
        if let Ok(s) = std::str::from_utf8(encrypted) {
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
        return None;
    }
    let ciphertext = &encrypted[3..];
    let iv = [b' '; 16];
    let mut buf = ciphertext.to_vec();
    let plain = Aes128CbcDec::new_from_slices(key, &iv)
        .ok()?
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .ok()?;

    // Newer Chromium may prepend SHA-256(host_key) (32 raw bytes) before the
    // cookie value. That prefix is not UTF-8, so try the tail when needed.
    cookie_plaintext_from_decrypted(plain)
}

fn cookie_plaintext_from_decrypted(plain: &[u8]) -> Option<String> {
    // Prefer a clean UTF-8 cookie value. Chromium may prepend SHA-256(host_key)
    // (32 bytes, often non-text / NULs) — in that case use the tail.
    let mut candidates: Vec<&[u8]> = Vec::with_capacity(2);
    if plain.len() > 32 {
        candidates.push(&plain[32..]);
    }
    candidates.push(plain);

    for c in candidates {
        if let Ok(s) = std::str::from_utf8(c) {
            let t = s.trim();
            // Reject embedded NULs (typical of an unstripped host-hash prefix).
            if t.is_empty() || t.as_bytes().contains(&0) {
                continue;
            }
            return Some(t.to_string());
        }
    }
    None
}

fn discover_firefox_family() -> Vec<CookieHit> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let mut roots = vec![
        home.join(".mozilla/firefox"),
        home.join(".librewolf"),
        home.join(".zen"),
        home.join(".floorp"),
        home.join(".waterfox"),
    ];
    // Flatpak Firefox
    roots.push(home.join(".var/app/org.mozilla.firefox/.mozilla/firefox"));

    let mut hits = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for ent in entries.flatten() {
            let cookies = ent.path().join("cookies.sqlite");
            if cookies.is_file() {
                if let Some(hit) = read_firefox_vk_cookies(&cookies) {
                    hits.push(hit);
                }
            }
        }
    }
    hits
}

fn read_firefox_vk_cookies(db_path: &Path) -> Option<CookieHit> {
    let tmp = copy_db_to_temp(db_path)?;
    let conn = Connection::open_with_flags(
        &tmp,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;

    let mut stmt = conn
        .prepare(
            "SELECT host, name, value, COALESCE(lastAccessed, 0)
             FROM moz_cookies
             WHERE (host LIKE '%vk.ru%' OR host LIKE '%vk.com%')
               AND (
                    (name IN ('remixsid','remixnsid','remixstid','remixstlid','remixlgck','remixlang','remixdt')
                     AND host NOT LIKE '%login.%')
                 OR (name IN ('p','sui') AND host LIKE '%login.vk.%')
               )
             ORDER BY lastAccessed DESC",
        )
        .ok()?;

    let mut values: std::collections::HashMap<String, (String, i64)> =
        std::collections::HashMap::new();
    let mut best_access = 0i64;
    let rows = stmt
        .query_map([], |row| {
            let host: String = row.get(0)?;
            let name: String = row.get(1)?;
            let value: String = row.get(2)?;
            let access: i64 = row.get(3)?;
            Ok((host, name, value, access))
        })
        .ok()?;

    for row in rows.flatten() {
        let (_host, name, value, access) = row;
        if value.is_empty() || values.contains_key(&name) {
            continue;
        }
        best_access = best_access.max(access);
        values.insert(name, (value, access));
    }

    let remix = values.get("remixsid")?.0.clone();
    if remix.len() < 10 {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    let mut parts = vec![format!("remixsid={remix}")];
    for k in [
        "remixnsid",
        "remixstid",
        "remixstlid",
        "remixlgck",
        "remixlang",
        "remixdt",
        "p",
        "sui",
    ] {
        if let Some((v, _)) = values.get(k) {
            parts.push(format!("{k}={v}"));
        }
    }
    let _ = fs::remove_file(&tmp);
    Some(CookieHit {
        cookie_header: parts.join("; "),
        last_access: best_access,
        source: db_path.display().to_string(),
    })
}

fn copy_db_to_temp(path: &Path) -> Option<PathBuf> {
    let dir = std::env::temp_dir();
    let tmp = dir.join(format!(
        "vk-pdf-dl-cookies-{}-{}.sqlite",
        std::process::id(),
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("db")
            .replace('/', "_")
    ));
    let _ = fs::remove_file(&tmp);

    // Prefer SQLite Backup API so WAL pages are merged (Brave often keeps
    // cookies only in the WAL while the browser is open).
    if let Ok(src) = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        if let Ok(mut dst) = Connection::open(&tmp) {
            if let Ok(backup) = rusqlite::backup::Backup::new(&src, &mut dst) {
                if backup
                    .run_to_completion(128, std::time::Duration::from_millis(10), None)
                    .is_ok()
                {
                    return Some(tmp);
                }
            }
        }
        let _ = fs::remove_file(&tmp);
    }

    // Fallback: file copy + WAL/SHM sidecars.
    fs::copy(path, &tmp).ok()?;
    let wal2 = PathBuf::from(format!("{}-wal", path.display()));
    if wal2.exists() {
        let _ = fs::copy(&wal2, PathBuf::from(format!("{}-wal", tmp.display())));
    }
    let shm2 = PathBuf::from(format!("{}-shm", path.display()));
    if shm2.exists() {
        let _ = fs::copy(&shm2, PathBuf::from(format!("{}-shm", tmp.display())));
    }
    Some(tmp)
}

/// Safe diagnostics for `--diagnose-cookies` (never prints cookie values).
pub fn diagnose_cookies() -> String {
    let mut lines = Vec::new();
    let passwords = libsecret_all_passwords("brave");
    let lens: Vec<String> = passwords.iter().map(|p| p.len().to_string()).collect();
    lines.push(format!(
        "secret-tool passwords found: {} (lens=[{}])",
        passwords.len(),
        lens.join(",")
    ));

    if let Some(home) = home_dir() {
        let brave = home.join(".config/BraveSoftware/Brave-Origin/Default/Cookies");
        lines.push(format!(
            "Brave Origin Cookies DB: {}",
            if brave.is_file() {
                "present"
            } else {
                "missing"
            }
        ));
        if brave.is_file() {
            match diagnose_chromium_db(&brave, "brave") {
                Ok(s) => lines.push(s),
                Err(e) => lines.push(format!("Brave Origin diagnose error: {e}")),
            }
        }
    }

    let hit = refresh_from_browsers();
    lines.push(format!(
        "discover result: {}",
        match &hit {
            Some(h) => {
                let keys: Vec<&str> = h
                    .split(';')
                    .filter_map(|p| p.trim().split_once('=').map(|(k, _)| k.trim()))
                    .collect();
                format!(
                    "OK header_len={} n_keys={} keys=[{}]",
                    h.len(),
                    keys.len(),
                    keys.join(",")
                )
            }
            None => "FAILED (no remixsid)".into(),
        }
    ));
    if let Some(path) = crate::prefs::vk_cookies_file() {
        lines.push(format!(
            "cache {}: {}",
            path.display(),
            if path.is_file() { "written" } else { "absent" }
        ));
    }
    lines.join("\n")
}

fn diagnose_chromium_db(db_path: &Path, secret_app: &str) -> Result<String, String> {
    let tmp = copy_db_to_temp(db_path).ok_or("copy/backup failed")?;
    let conn = Connection::open_with_flags(
        &tmp,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())?;

    let keys = chromium_os_crypt_keys(secret_app);
    if keys.is_empty() {
        let _ = fs::remove_file(&tmp);
        return Err("no os_crypt keys".into());
    }

    let mut stmt = conn
        .prepare(
            "SELECT host_key, length(encrypted_value), encrypted_value
             FROM cookies
             WHERE name='remixsid' AND (host_key LIKE '%vk.ru%' OR host_key LIKE '%vk.com%')
             ORDER BY last_access_utc DESC",
        )
        .map_err(|e| e.to_string())?;

    let mut parts = Vec::new();
    let rows = stmt
        .query_map([], |row| {
            let host: String = row.get(0)?;
            let enc_len: i64 = row.get(1)?;
            let enc: Vec<u8> = row.get(2)?;
            Ok((host, enc_len, enc))
        })
        .map_err(|e| e.to_string())?;

    let mut n = 0;
    let mut ok = 0;
    for row in rows.flatten() {
        let (host, enc_len, enc) = row;
        n += 1;
        let prefix = if enc.len() >= 3 {
            String::from_utf8_lossy(&enc[..3]).into_owned()
        } else {
            "?".into()
        };
        let mut dec = None;
        for key in &keys {
            if let Some(v) = decrypt_chromium_value(key, &enc) {
                dec = Some(v);
                break;
            }
        }
        if let Some(v) = dec {
            ok += 1;
            parts.push(format!(
                "  row host={host} enc_len={enc_len} prefix={prefix} decrypt=OK token_len={}",
                v.len()
            ));
        } else {
            parts.push(format!(
                "  row host={host} enc_len={enc_len} prefix={prefix} decrypt=FAIL"
            ));
        }
    }
    let _ = fs::remove_file(&tmp);
    Ok(format!(
        "remixsid rows={n} decrypted_ok={ok} keys_tried={}\n{}",
        keys.len(),
        parts.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_accepts_bare_remixsid() {
        assert_eq!(normalize_cookie_header("abc123"), "remixsid=abc123");
        assert_eq!(
            normalize_cookie_header("remixsid=abc123; remixlang=3"),
            "remixsid=abc123; remixlang=3"
        );
    }

    #[test]
    fn rejects_ui_mask() {
        assert!(!cookie_looks_usable("•••• (auto depuis navigateur)"));
        assert!(!cookie_looks_usable("short"));
        assert!(cookie_looks_usable("remixsid=abcdefghijklmnopqrstuvwxyz0123"));
    }

    #[test]
    fn strips_chromium_host_sha_prefix() {
        let mut plain = vec![0u8; 32]; // fake sha256(host)
        plain.extend_from_slice(b"abcdefghijklmnopqrstuvwxyz0123456789");
        let s = cookie_plaintext_from_decrypted(&plain).expect("tail utf-8");
        assert_eq!(s, "abcdefghijklmnopqrstuvwxyz0123456789");
    }
}
