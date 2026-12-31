//! Zuordnung von app_id zu Name und Icon aus .desktop-Dateien.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// Name und Icon einer Anwendung.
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

/// Sucht die .desktop-Datei zu einer app_id in den XDG-Datenverzeichnissen
/// (Benutzerverzeichnis, XDG_DATA_DIRS, Flatpak-Exports) und liefert Name und
/// Icon. Ergebnisse werden zwischengespeichert.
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
        c.insert(app_id.to_string(), found.clone());
    }
    found
}

/// Leert den Cache, z. B. nach Installation einer Anwendung.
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
    dirs
}

fn lookup(app_id: &str, dirs: &[PathBuf]) -> Option<AppMeta> {
    let candidates = [
        format!("{app_id}.desktop"),
        format!(
            "{}.desktop",
            app_id.strip_suffix(".desktop").unwrap_or(app_id)
        ),
    ];
    for dir in dirs {
        for file in &candidates {
            let path = dir.join(file);
            if let Ok(text) = fs::read_to_string(&path) {
                if let Some(meta) = parse_desktop(app_id, &text) {
                    return Some(meta);
                }
            }
        }
        // Snap: snap.<name>.<app> -> <name>_<app>.desktop
        if let Some(rest) = app_id.strip_prefix("snap.") {
            let file = format!("{}.desktop", rest.replace('.', "_"));
            if let Ok(text) = fs::read_to_string(dir.join(file)) {
                if let Some(meta) = parse_desktop(app_id, &text) {
                    return Some(meta);
                }
            }
        }
    }
    None
}

/// Liest Name und Icon aus der Gruppe [Desktop Entry].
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
