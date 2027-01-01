//! Mapping from `app_id` to application name and icon via XDG `.desktop` files.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_CACHE_ENTRIES: usize = 1024;

/// Display name and icon name of an application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppMeta {
    pub app_id: String,
    pub name: String,
    pub icon: Option<String>,
}

fn cache() -> &'static Mutex<HashMap<String, Option<AppMeta>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<AppMeta>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Searches XDG, Flatpak, and Snap application directories for a `.desktop`
/// file matching `app_id`. Results are cached in a bounded map.
pub fn resolve(app_id: &str) -> Option<AppMeta> {
    if app_id.is_empty() || app_id.contains('/') {
        return None;
    }
    if let Ok(c) = cache().lock() {
        if let Some(hit) = c.get(app_id) {
            return hit.clone();
        }
    }
    let found = lookup(app_id, &application_dirs());
    if let Ok(mut c) = cache().lock() {
        if c.len() >= MAX_CACHE_ENTRIES {
            c.clear();
        }
        c.insert(app_id.to_string(), found.clone());
    }
    found
}

/// Clears the resolution cache, e.g. after installing an application.
pub fn clear_cache() {
    if let Ok(mut c) = cache().lock() {
        c.clear();
    }
}

fn application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg).join("applications"));
    } else if let Some(h) = &home {
        dirs.push(h.join(".local/share/applications"));
    }
    if let Some(h) = &home {
        dirs.push(h.join(".local/share/flatpak/exports/share/applications"));
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for d in data_dirs.split(':').filter(|d| !d.is_empty()) {
        dirs.push(PathBuf::from(d).join("applications"));
    }
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs.push(PathBuf::from("/var/lib/snapd/desktop/applications"));
    dirs
}

fn lookup(app_id: &str, dirs: &[PathBuf]) -> Option<AppMeta> {
    let base = app_id.split('@').next().unwrap_or(app_id);
    let stripped = base.strip_suffix(".desktop").unwrap_or(base);
    let lower = stripped.to_ascii_lowercase();
    let mut candidates = vec![format!("{stripped}.desktop")];
    if lower != stripped {
        candidates.push(format!("{lower}.desktop"));
    }
    // Snap: snap.<name>.<app> -> <name>_<app>.desktop
    if let Some(rest) = stripped.strip_prefix("snap.") {
        candidates.push(format!("{}.desktop", rest.replace('.', "_")));
    }

    for dir in dirs {
        for file in &candidates {
            let path = dir.join(file);
            if let Ok(text) = fs::read_to_string(&path) {
                if let Some(meta) = parse_desktop(app_id, &text) {
                    return Some(meta);
                }
            }
        }
    }
    None
}

/// Reads `Name` and `Icon` from the `[Desktop Entry]` group.
pub(crate) fn parse_desktop(app_id: &str, text: &str) -> Option<AppMeta> {
    let mut in_entry = false;
    let mut name = None;
    let mut icon = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "Name" if name.is_none() => name = Some(v.trim().to_string()),
                "Icon" if icon.is_none() => icon = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    Some(AppMeta {
        app_id: app_id.to_string(),
        name: name?,
        icon: icon.filter(|i| !i.is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_resolves_flatpak_snap_and_template_ids() {
        let dir = std::env::temp_dir().join(format!("overlook-apps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(
            dir.join("org.mozilla.firefox.desktop"),
            "[Desktop Entry]\nName=Firefox\nIcon=firefox\n",
        )
        .unwrap();
        fs::write(
            dir.join("code_code.desktop"),
            "[Desktop Entry]\nName=Visual Studio Code\nIcon=code\n",
        )
        .unwrap();
        fs::write(
            dir.join("konsole.desktop"),
            "[Desktop Entry]\nName=Konsole\nIcon=utilities-terminal\n",
        )
        .unwrap();

        let dirs = vec![dir.clone()];
        let fp = lookup("org.mozilla.firefox", &dirs).unwrap();
        assert_eq!(fp.name, "Firefox");
        assert_eq!(fp.icon.as_deref(), Some("firefox"));

        let snap = lookup("snap.code.code", &dirs).unwrap();
        assert_eq!(snap.name, "Visual Studio Code");

        let tmpl = lookup("Konsole@1234", &dirs).unwrap();
        assert_eq!(tmpl.name, "Konsole");

        let _ = fs::remove_dir_all(&dir);
    }
}
