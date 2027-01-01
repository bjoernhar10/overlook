//! Dialogs: Preferences, Process Details, Service Details, and Keyboard Shortcuts.

use adw::prelude::*;

use crate::actions::ProcessDetails;
use crate::format::{self, UnitPrefs, NA};
use crate::row::ServiceData;
use crate::settings::{GraphWindow, MemUnit, NetUnit, Settings, ThemeKind, UpdateInterval};
use crate::theme::space;

/// Callbacks fired live when the user changes a preference.
pub struct PrefCallbacks {
    pub on_theme: Box<dyn Fn(ThemeKind)>,
    pub on_interval: Box<dyn Fn(UpdateInterval)>,
    pub on_window: Box<dyn Fn(GraphWindow)>,
    pub on_mem_unit: Box<dyn Fn(MemUnit)>,
    pub on_net_unit: Box<dyn Fn(NetUnit)>,
    pub on_privileged: Box<dyn Fn(bool)>,
}

pub fn show_preferences(
    parent: &impl IsA<gtk::Widget>,
    current: &Settings,
    privileged_enabled: bool,
    cb: PrefCallbacks,
) -> adw::PreferencesDialog {
    let dialog = adw::PreferencesDialog::builder()
        .title("Preferences")
        .content_width(480)
        .content_height(520)
        .build();

    let page = adw::PreferencesPage::new();

    // Appearance
    let appearance = adw::PreferencesGroup::builder().title("Appearance").build();
    let theme_labels: Vec<&str> = ThemeKind::ALL.iter().map(|t| t.label()).collect();
    let themes = gtk::StringList::new(&theme_labels);
    let theme_row = adw::ComboRow::builder()
        .title("Theme")
        .subtitle("Applied immediately without restart")
        .model(&themes)
        .selected(match current.theme {
            ThemeKind::Mocha => 0,
            ThemeKind::Gray => 1,
        })
        .build();
    let on_theme = cb.on_theme;
    theme_row.connect_selected_notify(move |r| {
        let kind = match r.selected() {
            1 => ThemeKind::Gray,
            _ => ThemeKind::Mocha,
        };
        on_theme(kind);
    });
    appearance.add(&theme_row);
    page.add(&appearance);

    // Monitoring
    let monitoring = adw::PreferencesGroup::builder().title("Monitoring").build();

    let interval_labels: Vec<&str> = UpdateInterval::ALL.iter().map(|i| i.label()).collect();
    let intervals = gtk::StringList::new(&interval_labels);
    let interval_row = adw::ComboRow::builder()
        .title("Update interval")
        .model(&intervals)
        .selected(match current.update_interval {
            UpdateInterval::Ms500 => 0,
            UpdateInterval::Sec1 => 1,
            UpdateInterval::Sec2 => 2,
            UpdateInterval::Sec5 => 3,
        })
        .build();
    let on_interval = cb.on_interval;
    interval_row.connect_selected_notify(move |r| {
        let iv = match r.selected() {
            0 => UpdateInterval::Ms500,
            2 => UpdateInterval::Sec2,
            3 => UpdateInterval::Sec5,
            _ => UpdateInterval::Sec1,
        };
        on_interval(iv);
    });
    monitoring.add(&interval_row);

    let window_labels: Vec<&str> = GraphWindow::ALL.iter().map(|w| w.long_label()).collect();
    let windows = gtk::StringList::new(&window_labels);
    let window_row = adw::ComboRow::builder()
        .title("Default graph window")
        .model(&windows)
        .selected(match current.graph_window {
            GraphWindow::Min1 => 0,
            GraphWindow::Min5 => 1,
            GraphWindow::Min15 => 2,
        })
        .build();
    let on_window = cb.on_window;
    window_row.connect_selected_notify(move |r| {
        let w = match r.selected() {
            1 => GraphWindow::Min5,
            2 => GraphWindow::Min15,
            _ => GraphWindow::Min1,
        };
        on_window(w);
    });
    monitoring.add(&window_row);
    page.add(&monitoring);

    // Units
    let units = adw::PreferencesGroup::builder().title("Units").build();

    let mem_labels: Vec<&str> = MemUnit::ALL.iter().map(|u| u.label()).collect();
    let mem_list = gtk::StringList::new(&mem_labels);
    let mem_row = adw::ComboRow::builder()
        .title("Memory units")
        .model(&mem_list)
        .selected(match current.mem_unit {
            MemUnit::Iec => 0,
            MemUnit::Si => 1,
        })
        .build();
    let on_mem = cb.on_mem_unit;
    mem_row.connect_selected_notify(move |r| {
        let u = match r.selected() {
            1 => MemUnit::Si,
            _ => MemUnit::Iec,
        };
        on_mem(u);
    });
    units.add(&mem_row);

    let net_labels: Vec<&str> = NetUnit::ALL.iter().map(|u| u.label()).collect();
    let net_list = gtk::StringList::new(&net_labels);
    let net_row = adw::ComboRow::builder()
        .title("Network units")
        .model(&net_list)
        .selected(match current.net_unit {
            NetUnit::Bits => 0,
            NetUnit::Bytes => 1,
        })
        .build();
    let on_net = cb.on_net_unit;
    net_row.connect_selected_notify(move |r| {
        let u = match r.selected() {
            1 => NetUnit::Bytes,
            _ => NetUnit::Bits,
        };
        on_net(u);
    });
    units.add(&net_row);
    page.add(&units);

    // Permissions
    let perms = adw::PreferencesGroup::builder()
        .title("Permissions")
        .build();
    let priv_row = adw::SwitchRow::builder()
        .title("Read other users' processes")
        .subtitle("Uses polkit elevation to read memory and disk I/O of other users")
        .active(privileged_enabled)
        .build();
    let on_priv = cb.on_privileged;
    priv_row.connect_active_notify(move |r| {
        on_priv(r.is_active());
    });
    perms.add(&priv_row);
    page.add(&perms);

    dialog.add(&page);
    dialog.present(Some(parent));
    dialog
}

fn detail_row(title: &str, value: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(value)
        .subtitle_selectable(true)
        .build();
    row.add_css_class("property");
    row
}

pub fn show_process_details(
    parent: &impl IsA<gtk::Widget>,
    d: &ProcessDetails,
    units: UnitPrefs,
) -> adw::Dialog {
    let dialog = adw::Dialog::builder()
        .title(format!("{} (PID {})", d.name, d.pid))
        .content_width(500)
        .content_height(560)
        .build();

    let header = adw::HeaderBar::new();
    let page = adw::PreferencesPage::new();

    let overview = adw::PreferencesGroup::builder().title("Overview").build();
    overview.add(&detail_row("Name", &d.name));
    overview.add(&detail_row("PID", &d.pid.to_string()));
    overview.add(&detail_row("Parent PID", &d.ppid.to_string()));
    overview.add(&detail_row("User", d.user.as_deref().unwrap_or(NA)));
    overview.add(&detail_row("State", d.state.as_deref().unwrap_or(NA)));
    overview.add(&detail_row(
        "Threads",
        &d.threads.map_or_else(|| NA.to_owned(), |t| t.to_string()),
    ));
    overview.add(&detail_row(
        "Started",
        d.start_time.as_deref().unwrap_or(NA),
    ));
    page.add(&overview);

    let res = adw::PreferencesGroup::builder().title("Resources").build();
    res.add(&detail_row("CPU", &format::opt_percent_detail(d.cpu_pct)));
    let mem_text = match (d.pss_bytes, d.rss_bytes) {
        (Some(pss), Some(rss)) => format!(
            "{} PSS · {} RSS",
            format::bytes_with(pss, units.mem),
            format::bytes_with(rss, units.mem)
        ),
        (Some(pss), None) => format!("{} PSS", format::bytes_with(pss, units.mem)),
        (None, Some(rss)) => format!("{} RSS", format::bytes_with(rss, units.mem)),
        (None, None) => format::bytes_with(d.mem_bytes, units.mem),
    };
    res.add(&detail_row("Memory", &mem_text));
    res.add(&detail_row(
        "Swap",
        &format::bytes_with(d.swap_bytes, units.mem),
    ));
    res.add(&detail_row(
        "Disk I/O",
        &d.disk_bps.map_or_else(|| NA.to_owned(), format::disk_rate),
    ));
    res.add(&detail_row("GPU", &format::opt_percent_detail(d.gpu_pct)));
    res.add(&detail_row(
        "GPU memory",
        &d.gpu_mem_bytes
            .map_or_else(|| NA.to_owned(), |b| format::bytes_with(b, units.mem)),
    ));
    page.add(&res);

    let paths = adw::PreferencesGroup::builder()
        .title("Command and paths")
        .build();
    paths.add(&detail_row("Executable", d.exe.as_deref().unwrap_or(NA)));
    paths.add(&detail_row(
        "Working directory",
        d.cwd.as_deref().unwrap_or(NA),
    ));
    paths.add(&detail_row(
        "Command line",
        d.cmdline.as_deref().unwrap_or(NA),
    ));
    page.add(&paths);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&page));
    dialog.set_child(Some(&view));
    dialog.present(Some(parent));
    dialog
}

pub fn show_service_details(
    parent: &impl IsA<gtk::Widget>,
    s: &ServiceData,
    units: UnitPrefs,
) -> adw::Dialog {
    let dialog = adw::Dialog::builder()
        .title(&s.name)
        .content_width(460)
        .content_height(420)
        .build();

    let header = adw::HeaderBar::new();
    let page = adw::PreferencesPage::new();

    let group = adw::PreferencesGroup::builder().title("Unit").build();
    group.add(&detail_row("Name", &s.name));
    group.add(&detail_row(
        "Description",
        if s.description.is_empty() {
            NA
        } else {
            &s.description
        },
    ));
    group.add(&detail_row(
        "Scope",
        if s.system { "System" } else { "User" },
    ));
    group.add(&detail_row("State", &format!("{} ({})", s.active, s.sub)));
    group.add(&detail_row(
        "Startup",
        if s.unit_file.is_empty() {
            NA
        } else {
            &s.unit_file
        },
    ));
    group.add(&detail_row("PID", &format::opt_pid(s.pid)));
    group.add(&detail_row(
        "Memory",
        &s.mem_bytes
            .map_or_else(|| NA.to_owned(), |b| format::bytes_with(b, units.mem)),
    ));
    page.add(&group);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&page));
    dialog.set_child(Some(&view));
    dialog.present(Some(parent));
    dialog
}

pub fn show_shortcuts(parent: &impl IsA<gtk::Widget>) -> adw::Dialog {
    let dialog = adw::Dialog::builder()
        .title("Keyboard shortcuts")
        .content_width(420)
        .content_height(420)
        .build();

    let header = adw::HeaderBar::new();
    let page = adw::PreferencesPage::new();

    let nav = adw::PreferencesGroup::builder().title("Navigation").build();
    for (title, keys) in [
        ("Performance tab", "Ctrl+1"),
        ("Processes tab", "Ctrl+2"),
        ("Services tab", "Ctrl+3"),
        ("Search", "Ctrl+F"),
        ("Close search", "Esc"),
    ] {
        nav.add(&shortcut_row(title, keys));
    }
    page.add(&nav);

    let actions = adw::PreferencesGroup::builder().title("Actions").build();
    for (title, keys) in [
        ("End selected process", "Delete"),
        ("Force end selected process", "Shift+Delete"),
        ("Reload services", "F5"),
        ("Preferences", "Ctrl+,"),
        ("Keyboard shortcuts", "F1"),
        ("Quit", "Ctrl+Q"),
    ] {
        actions.add(&shortcut_row(title, keys));
    }
    page.add(&actions);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&page));
    dialog.set_child(Some(&view));
    dialog.present(Some(parent));
    dialog
}

fn shortcut_row(title: &str, keys: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).build();
    let chip = gtk::Label::new(Some(keys));
    chip.add_css_class("keycap");
    chip.set_valign(gtk::Align::Center);
    let wrap = gtk::Box::new(gtk::Orientation::Horizontal, space::XS);
    wrap.append(&chip);
    row.add_suffix(&wrap);
    row
}
