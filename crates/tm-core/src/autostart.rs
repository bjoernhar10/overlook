//! Autostart discovery and toggling for XDG autostart entries and systemd user units.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::ActionError;
use crate::model::{AutostartEntry, AutostartSource, ServiceScope};

/// Lists XDG autostart entries (`~/.config/autostart` and `/etc/xdg/autostart`)
/// plus enabled `systemd --user` units.
pub fn list() -> Vec<AutostartEntry> {
    let user_dir = xdg_user_autostart_dir();
    let system_dirs = xdg_system_autostart_dirs();
    let mut entries = list_xdg_in(user_dir.as_deref(), &system_dirs);

    if let Ok(units) = crate::systemd::list(ServiceScope::User) {
        for u in units {
            if u.unit_file_state == "enabled" || u.unit_file_state == "enabled-runtime" {
                entries.push(AutostartEntry {
                    id: format!("systemd-user:{}", u.name),
                    name: u.name.clone(),
                    comment: (!u.description.is_empty()).then_some(u.description),
                    exec: None,
                    icon: None,
                    source: AutostartSource::SystemdUser,
                    enabled: true,
                    hidden: false,
                    only_show_in: Vec::new(),
                    not_show_in: Vec::new(),
                    path: None,
                });
            }
        }
    }

    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    entries
}

/// Enables or disables an autostart entry by its `id`.
///
/// - For `xdg:<file.desktop>`: writes or updates a user-level override in
///   `~/.config/autostart/<file.desktop>`. System files in `/etc/xdg/autostart`
///   are never modified.
/// - For `systemd-user:<unit>`: enables or disables the unit via the systemd
///   user D-Bus connection.
pub fn set_enabled(id: &str, enabled: bool) -> Result<(), ActionError> {
    if let Some(filename) = id.strip_prefix("xdg:") {
        let user_dir = xdg_user_autostart_dir().ok_or_else(|| {
            ActionError::Other("Could not determine user config directory".into())
        })?;
        let system_dirs = xdg_system_autostart_dirs();
        return set_xdg_enabled_in(&user_dir, &system_dirs, filename, enabled);
    }
    if let Some(unit) = id.strip_prefix("systemd-user:") {
        return if enabled {
            crate::systemd::enable(ServiceScope::User, unit)
        } else {
            crate::systemd::disable(ServiceScope::User, unit)
        };
    }
    Err(ActionError::NotFound)
}

/// Lists XDG autostart entries from explicit user and system directories (for tests).
pub fn list_xdg_in(user_dir: Option<&Path>, system_dirs: &[PathBuf]) -> Vec<AutostartEntry> {
    let mut by_file: BTreeMap<String, AutostartEntry> = BTreeMap::new();

    for dir in system_dirs.iter().rev() {
        for path in desktop_files_in(dir) {
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(entry) = parse_desktop_file(&path, fname, AutostartSource::XdgSystem) {
                by_file.insert(fname.to_string(), entry);
            }
        }
    }

    if let Some(dir) = user_dir {
        for path in desktop_files_in(dir) {
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(entry) = parse_desktop_file(&path, fname, AutostartSource::XdgUser) {
                by_file.insert(fname.to_string(), entry);
            }
        }
    }

    let mut out: Vec<AutostartEntry> = by_file.into_values().collect();
    out.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// Toggles an XDG autostart entry by writing a user-level override in `user_dir`.
/// System directories are never modified.
pub fn set_xdg_enabled_in(
    user_dir: &Path,
    system_dirs: &[PathBuf],
    filename: &str,
    enabled: bool,
) -> Result<(), ActionError> {
    if !valid_desktop_filename(filename) {
        return Err(ActionError::Other("invalid desktop file name".into()));
    }
    let user_path = user_dir.join(filename);
    let source_path = if user_path.exists() {
        user_path.clone()
    } else if let Some(sys_path) = system_dirs
        .iter()
        .map(|d| d.join(filename))
        .find(|p| p.exists())
    {
        sys_path
    } else {
        return Err(ActionError::NotFound);
    };

    let original =
        fs::read_to_string(&source_path).map_err(|e| ActionError::Other(e.to_string()))?;
    let updated = rewrite_desktop_enabled(&original, enabled);

    fs::create_dir_all(user_dir).map_err(|e| ActionError::Other(e.to_string()))?;
    fs::write(&user_path, updated).map_err(|e| ActionError::Other(e.to_string()))?;
    Ok(())
}

fn xdg_user_autostart_dir() -> Option<PathBuf> {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("autostart"));
        }
    }
    let home = env::var("HOME").ok()?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".config/autostart"))
}

fn xdg_system_autostart_dirs() -> Vec<PathBuf> {
    let raw = env::var("XDG_CONFIG_DIRS").unwrap_or_else(|_| "/etc/xdg".to_string());
    let mut dirs: Vec<PathBuf> = raw
        .split(':')
        .filter(|s| !s.is_empty())
        .map(|s| PathBuf::from(s).join("autostart"))
        .collect();
    if dirs.is_empty() {
        dirs.push(PathBuf::from("/etc/xdg/autostart"));
    }
    dirs
}

fn desktop_files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("desktop"))
        .collect();
    files.sort();
    files
}

fn valid_desktop_filename(name: &str) -> bool {
    !name.is_empty()
        && name.ends_with(".desktop")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
}

fn parse_desktop_file(
    path: &Path,
    filename: &str,
    source: AutostartSource,
) -> Option<AutostartEntry> {
    let text = fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut name: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut icon: Option<String> = None;
    let mut hidden = false;
    let mut gnome_enabled = true;
    let mut only_show_in = Vec::new();
    let mut not_show_in = Vec::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        match k {
            "Name" => name = Some(v.to_string()),
            "Comment" => comment = Some(v.to_string()),
            "Exec" => exec = Some(v.to_string()),
            "Icon" => icon = Some(v.to_string()),
            "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
            "X-GNOME-Autostart-enabled" => gnome_enabled = !v.eq_ignore_ascii_case("false"),
            "OnlyShowIn" => only_show_in = split_semicolon(v),
            "NotShowIn" => not_show_in = split_semicolon(v),
            _ => {}
        }
    }

    let fallback_name = filename.strip_suffix(".desktop").unwrap_or(filename);
    Some(AutostartEntry {
        id: format!("xdg:{filename}"),
        name: name.unwrap_or_else(|| fallback_name.to_string()),
        comment,
        exec,
        icon,
        source,
        enabled: !hidden && gnome_enabled,
        hidden,
        only_show_in,
        not_show_in,
        path: Some(path.to_path_buf()),
    })
}

fn split_semicolon(v: &str) -> Vec<String> {
    v.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn rewrite_desktop_enabled(text: &str, enabled: bool) -> String {
    let hidden_val = if enabled { "false" } else { "true" };
    let gnome_val = if enabled { "true" } else { "false" };
    let mut out = Vec::new();
    let mut in_entry = false;
    let mut saw_entry = false;
    let mut wrote_hidden = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_entry && !wrote_hidden {
                out.push(format!("Hidden={hidden_val}"));
                wrote_hidden = true;
            }
            in_entry = trimmed == "[Desktop Entry]";
            if in_entry {
                saw_entry = true;
            }
            out.push(line.to_string());
            continue;
        }
        if in_entry {
            if let Some((k, _)) = trimmed.split_once('=') {
                let k = k.trim();
                if k == "Hidden" {
                    out.push(format!("Hidden={hidden_val}"));
                    wrote_hidden = true;
                    continue;
                }
                if k == "X-GNOME-Autostart-enabled" {
                    out.push(format!("X-GNOME-Autostart-enabled={gnome_val}"));
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }

    if !saw_entry {
        out.push("[Desktop Entry]".to_string());
        out.push("Type=Application".to_string());
        out.push(format!("Hidden={hidden_val}"));
    } else if in_entry && !wrote_hidden {
        out.push(format!("Hidden={hidden_val}"));
    }

    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dirs(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("overlook-autostart-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let user_dir = base.join("user");
        let sys_dir = base.join("system");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&sys_dir).unwrap();
        (base, user_dir, sys_dir)
    }

    #[test]
    fn xdg_list_override_and_toggle_never_modifies_system_dir() {
        let (base, user_dir, sys_dir) = temp_dirs("xdg");
        let sys_content = "\
[Desktop Entry]
Type=Application
Name=System Applet
Comment=Background helper
Exec=/usr/bin/sys-applet
OnlyShowIn=KDE;GNOME;
";
        let sys_file = sys_dir.join("sys-applet.desktop");
        fs::write(&sys_file, sys_content).unwrap();

        let user_content = "\
[Desktop Entry]
Type=Application
Name=User App
Exec=/usr/bin/user-app
X-GNOME-Autostart-enabled=false
NotShowIn=XFCE;
";
        fs::write(user_dir.join("user-app.desktop"), user_content).unwrap();

        let list = list_xdg_in(Some(&user_dir), std::slice::from_ref(&sys_dir));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "xdg:sys-applet.desktop");
        assert!(list[0].enabled);
        assert_eq!(list[0].source, AutostartSource::XdgSystem);
        assert_eq!(list[0].only_show_in, vec!["KDE", "GNOME"]);

        assert_eq!(list[1].id, "xdg:user-app.desktop");
        assert!(!list[1].enabled);
        assert_eq!(list[1].source, AutostartSource::XdgUser);
        assert_eq!(list[1].not_show_in, vec!["XFCE"]);

        set_xdg_enabled_in(
            &user_dir,
            std::slice::from_ref(&sys_dir),
            "sys-applet.desktop",
            false,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&sys_file).unwrap(), sys_content);
        assert!(user_dir.join("sys-applet.desktop").exists());

        let list2 = list_xdg_in(Some(&user_dir), std::slice::from_ref(&sys_dir));
        let sys_after = list2
            .iter()
            .find(|e| e.id == "xdg:sys-applet.desktop")
            .unwrap();
        assert!(!sys_after.enabled);
        assert!(sys_after.hidden);
        assert_eq!(sys_after.source, AutostartSource::XdgUser);

        set_xdg_enabled_in(
            &user_dir,
            std::slice::from_ref(&sys_dir),
            "user-app.desktop",
            true,
        )
        .unwrap();
        let list3 = list_xdg_in(Some(&user_dir), std::slice::from_ref(&sys_dir));
        let user_after = list3
            .iter()
            .find(|e| e.id == "xdg:user-app.desktop")
            .unwrap();
        assert!(user_after.enabled);

        assert!(set_xdg_enabled_in(
            &user_dir,
            std::slice::from_ref(&sys_dir),
            "../evil.desktop",
            false
        )
        .is_err());
        assert_eq!(
            set_xdg_enabled_in(&user_dir, &[sys_dir], "missing.desktop", false),
            Err(ActionError::NotFound)
        );

        let _ = fs::remove_dir_all(&base);
    }
}
