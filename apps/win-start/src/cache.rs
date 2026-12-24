//! Cross-process disk cache for the Start menu.
//!
//! `win-start` used to redo the whole Start-menu scan and every Shell icon
//! extraction in each fresh process, so a cold open spent seconds swapping
//! placeholder tiles for real icons. These helpers persist the scanned app
//! list and extracted PNG icons under `%LOCALAPPDATA%\win-shell-rs\start-cache`
//! so a warm (logon-prewarmed or restarted) process can paint the complete
//! menu on its first frame.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::library::StartApp;

const APPS_HEADER: &str = "WINSTART-APPS-V1";
const APPS_FILE: &str = "apps-v1.tsv";
const ICONS_DIR: &str = "icons";
const MAX_CACHED_APPS: usize = 10_000;

/// Disk cache root, or `None` when the cache is disabled for this process.
///
/// Isolated tests that override `WIN_SHELL_START_MENU_DIRS` opt out by default
/// so fixture scans never leak into the real user cache; tests can still point
/// `WIN_SHELL_START_CACHE_DIR` at a temp directory explicitly.
pub fn cache_root() -> Option<PathBuf> {
    if let Ok(value) = env::var("WIN_SHELL_START_CACHE_DIR") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let Ok(value) = env::var("WIN_SHELL_START_CACHE_DISABLE") {
        let normalized = value.trim().to_ascii_lowercase();
        if matches!(normalized.as_str(), "1" | "true" | "yes" | "on") {
            return None;
        }
    }
    if env::var("WIN_SHELL_START_MENU_DIRS")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
    {
        return None;
    }
    let local = env::var("LOCALAPPDATA").ok()?;
    Some(
        PathBuf::from(local)
            .join("win-shell-rs")
            .join("start-cache"),
    )
}

pub fn load_app_list_cache() -> Option<Vec<StartApp>> {
    let root = cache_root()?;
    load_app_list_cache_from(&root)
}

pub fn save_app_list_cache(apps: &[StartApp]) {
    if let Some(root) = cache_root() {
        save_app_list_cache_to(&root, apps);
    }
}

pub fn load_app_list_cache_from(root: &Path) -> Option<Vec<StartApp>> {
    let text = fs::read_to_string(root.join(APPS_FILE)).ok()?;
    let mut lines = text.lines();
    if lines.next()? != APPS_HEADER {
        return None;
    }
    let count: usize = lines.next()?.trim().parse().ok()?;
    if count == 0 || count > MAX_CACHED_APPS {
        return None;
    }
    let mut apps = Vec::with_capacity(count);
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split('\t');
        let name = unescape_field(fields.next()?);
        let path = PathBuf::from(unescape_field(fields.next()?));
        let package = unescape_field(fields.next()?);
        if fields.next().is_some() || name.is_empty() {
            return None;
        }
        let package_id = (!package.is_empty()).then_some(package);
        apps.push(StartApp {
            name,
            path,
            package_id,
        });
    }
    if apps.len() != count {
        return None;
    }
    Some(apps)
}

pub fn save_app_list_cache_to(root: &Path, apps: &[StartApp]) {
    if apps.is_empty() || apps.len() > MAX_CACHED_APPS {
        return;
    }
    let mut text = String::with_capacity(64 + apps.len() * 96);
    text.push_str(APPS_HEADER);
    text.push('\n');
    text.push_str(&apps.len().to_string());
    text.push('\n');
    for app in apps {
        let package = app.package_id.as_deref().unwrap_or("");
        text.push_str(&escape_field(&app.name));
        text.push('\t');
        text.push_str(&escape_field(&app.path.to_string_lossy()));
        text.push('\t');
        text.push_str(&escape_field(package));
        text.push('\n');
    }
    write_atomic(&root.join(APPS_FILE), text.as_bytes());
}

fn escape_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Stable cache token for one icon request. It folds in the requested pixel
/// size, the logical icon path (shortcut or `uwp|...` pin key), the resolved
/// icon source, and both files' size/mtime. A shortcut retarget or app update
/// therefore misses the cache automatically instead of pinning a stale icon.
pub fn icon_cache_key(path: &Path, size: u32, source: &Path) -> String {
    let mut hash = FNV_OFFSET;
    fnv_bytes(&mut hash, b"win-start-icon-v1");
    fnv_u32(&mut hash, size);
    fnv_str(&mut hash, &path.to_string_lossy());
    fnv_str(&mut hash, &source.to_string_lossy());
    fnv_meta(&mut hash, path);
    if source != path {
        fnv_meta(&mut hash, source);
    }
    format!("{hash:016x}-{size}")
}

pub fn load_icon_cache(key: &str) -> Option<Vec<u8>> {
    let root = cache_root()?;
    load_icon_cache_from(&root, key)
}

pub fn store_icon_cache(key: &str, bytes: &[u8]) {
    if let Some(root) = cache_root() {
        store_icon_cache_in(&root, key, bytes);
    }
}

pub fn load_icon_cache_from(root: &Path, key: &str) -> Option<Vec<u8>> {
    let bytes = fs::read(icon_cache_path(root, key)).ok()?;
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(bytes)
    } else {
        None
    }
}

pub fn store_icon_cache_in(root: &Path, key: &str, bytes: &[u8]) {
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return;
    }
    let path = icon_cache_path(root, key);
    if path.exists() {
        return;
    }
    write_atomic(&path, bytes);
}

fn icon_cache_path(root: &Path, key: &str) -> PathBuf {
    let safe: String = key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect();
    root.join(ICONS_DIR).join(format!("{safe}.png"))
}

fn write_atomic(path: &Path, bytes: &[u8]) {
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "cache".to_string());
    let tmp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    if fs::write(&tmp, bytes).is_err() {
        let _ = fs::remove_file(&tmp);
        return;
    }
    // A racing process may have finished the same cache entry first; keep its
    // file and drop our temp copy rather than failing the rename on Windows.
    if path.exists() || fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv_bytes(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn fnv_u32(hash: &mut u64, value: u32) {
    fnv_bytes(hash, &value.to_le_bytes());
}

fn fnv_str(hash: &mut u64, value: &str) {
    fnv_u32(hash, value.len() as u32);
    fnv_bytes(hash, value.as_bytes());
}

fn fnv_meta(hash: &mut u64, path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        fnv_u32(hash, meta.len() as u32);
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        fnv_bytes(hash, &modified.to_le_bytes());
    } else {
        fnv_u32(hash, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "win-start-cache-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn app_list_cache_round_trips_names_paths_and_package_ids() {
        let root = temp_root("apps");
        let apps = vec![
            StartApp {
                name: "记事本\tTab\\Slash".into(),
                path: PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu\Notepad.lnk"),
                package_id: None,
            },
            StartApp::packaged("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", "计算器"),
        ];
        save_app_list_cache_to(&root, &apps);
        let loaded = load_app_list_cache_from(&root).expect("cache should load");
        assert_eq!(loaded, apps);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn app_list_cache_rejects_truncated_or_foreign_files() {
        let root = temp_root("badapps");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(APPS_FILE), "NOT-A-CACHE\n1\n").unwrap();
        assert!(load_app_list_cache_from(&root).is_none());
        fs::write(
            root.join(APPS_FILE),
            format!("{APPS_HEADER}\n2\nOnlyName\tC:\\\\x.exe\t\n"),
        )
        .unwrap();
        assert!(load_app_list_cache_from(&root).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn icon_cache_round_trips_and_rejects_non_png_payloads() {
        let root = temp_root("icons");
        let png = b"\x89PNG\r\n\x1a\nfake-png-payload";
        let key = "0123456789abcdef-32";
        store_icon_cache_in(&root, key, png);
        assert_eq!(load_icon_cache_from(&root, key).as_deref(), Some(&png[..]));

        let bad_key = "bad-key";
        let bad_path = icon_cache_path(&root, bad_key);
        fs::create_dir_all(bad_path.parent().unwrap()).unwrap();
        fs::write(&bad_path, b"not a png").unwrap();
        assert!(load_icon_cache_from(&root, bad_key).is_none());
        store_icon_cache_in(&root, "ignored", b"still not a png");
        assert!(!icon_cache_path(&root, "ignored").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn icon_cache_key_tracks_size_source_and_file_updates() {
        let root = temp_root("keys");
        fs::create_dir_all(&root).unwrap();
        let shortcut = root.join("App.lnk");
        let source = root.join("App.exe");
        fs::write(&shortcut, b"shortcut").unwrap();
        fs::write(&source, b"v1").unwrap();
        let base = icon_cache_key(&shortcut, 32, &source);
        assert_ne!(base, icon_cache_key(&shortcut, 48, &source));
        assert_ne!(base, icon_cache_key(&shortcut, 32, &root.join("Other.exe")));
        // Rewriting the resolved executable must invalidate the cached PNG.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&source, b"version-two").unwrap();
        assert_ne!(base, icon_cache_key(&shortcut, 32, &source));
        let _ = fs::remove_dir_all(&root);
    }
}
