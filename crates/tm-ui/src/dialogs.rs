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
    pub on_highlight: Box<dyn Fn(bool)>,
    pub on_sparklines: Box<dyn Fn(bool)>,
}

pub fn show_preferences(
    parent: &impl IsA<gtk::Widget>,
    current: &Settings,
    privileged_enabled: bool,
    cb: PrefCallbacks,
) -> adw::PreferencesDialog {
    let dialog = adw::PreferencesDialog::builder()
        .title("Preferences")
        .content_width(520)
        .content_height(560)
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
            ThemeKind::Latte => 2,
            ThemeKind::System => 3,
        })
        .build();
    let on_theme = cb.on_theme;
    theme_row.connect_selected_notify(move |r| {
        let kind = match r.selected() {
            1 => ThemeKind::Gray,
            2 => ThemeKind::Latte,
            3 => ThemeKind::System,
            _ => ThemeKind::Mocha,
        };
        on_theme(kind);
    });
    appearance.add(&theme_row);
    let highlight_row = adw::SwitchRow::builder()
        .title("Highlight resource usage")
        .subtitle("Tint CPU and memory cells by usage")
        .active(current.highlight_usage)
        .build();
    let on_highlight = cb.on_highlight;
    highlight_row.connect_active_notify(move |r| on_highlight(r.is_active()));
    appearance.add(&highlight_row);
    let spark_row = adw::SwitchRow::builder()
        .title("Show sidebar sparklines")
        .active(current.sidebar_sparklines)
        .build();
    let on_sparklines = cb.on_sparklines;
    spark_row.connect_active_notify(move |r| on_sparklines(r.is_active()));
    appearance.add(&spark_row);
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

/// Two-column property list used by detail dialogs: label (140 px) left,
/// selectable value right, 28 px rows separated by hairlines.
struct PropertyList {
    root: gtk::Box,
    rows: std::cell::Cell<usize>,
}

impl PropertyList {
    fn group(title: &str) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let label = gtk::Label::new(Some(title));
        label.set_xalign(0.0);
        label.add_css_class("prop-group-title");
        root.append(&label);
        Self {
            root,
            rows: std::cell::Cell::new(0),
        }
    }

    fn add(&self, label: &str, value: &str, mono: bool) {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, space::L);
        row.add_css_class("prop-row");
        if self.rows.get() == 0 {
            row.add_css_class("first");
        }
        self.rows.set(self.rows.get() + 1);
        let l = gtk::Label::new(Some(label));
        l.set_xalign(0.0);
        l.set_valign(gtk::Align::Center);
        l.set_size_request(140, -1);
        l.add_css_class("prop-label");
        let v = gtk::Label::new(Some(value));
        v.set_xalign(0.0);
        v.set_valign(gtk::Align::Center);
        v.set_hexpand(true);
        v.set_selectable(true);
        // Selectable labels select all text when they receive focus; clear that
        // initial selection so "Name" is not highlighted when the dialog opens (M2).
        v.connect_has_focus_notify(|l| {
            if l.has_focus() {
                let l = l.clone();
                gtk::glib::idle_add_local_once(move || l.select_region(0, 0));
            }
        });
        v.connect_map(|l| l.select_region(0, 0));
        v.set_wrap(true);
        v.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        v.add_css_class("prop-value");
        if mono {
            v.add_css_class("mono");
        }
        if value == NA {
            v.add_css_class("muted");
        }
        row.append(&l);
        row.append(&v);
        self.root.append(&row);
    }

    fn widget(&self) -> &gtk::Box {
        &self.root
    }
}

fn detail_shell(
    title: &str,
    subtitle: &str,
    width: i32,
    height: i32,
    content: &gtk::Box,
) -> adw::Dialog {
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(width)
        .content_height(height)
        .build();
    dialog.add_css_class("detail-dialog");

    let header = adw::HeaderBar::new();
    header.add_css_class("dialog-header");
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
    titles.set_valign(gtk::Align::Center);
    let t = gtk::Label::new(Some(title));
    t.add_css_class("dialog-title");
    t.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let sub = gtk::Label::new(Some(subtitle));
    sub.add_css_class("dialog-subtitle");
    titles.append(&t);
    titles.append(&sub);
    header.set_title_widget(Some(&titles));

    content.add_css_class("prop-list");
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .overlay_scrolling(false)
        .child(content)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&scroll));
    dialog.set_child(Some(&view));
    dialog
}

pub fn show_process_details(
    parent: &impl IsA<gtk::Widget>,
    d: &ProcessDetails,
    units: UnitPrefs,
    on_end: Option<Box<dyn Fn()>>,
) -> adw::Dialog {
    let content = gtk::Box::new(gtk::Orientation::Vertical, space::L);

    let overview = PropertyList::group("Overview");
    overview.add("Name", &d.name, false);
    overview.add("PID", &d.pid.to_string(), true);
    overview.add("Parent PID", &d.ppid.to_string(), true);
    overview.add("User", d.user.as_deref().unwrap_or(NA), false);
    overview.add("State", d.state.as_deref().unwrap_or(NA), false);
    overview.add(
        "Threads",
        &d.threads.map_or_else(|| NA.to_owned(), |t| t.to_string()),
        false,
    );
    overview.add("Started", d.start_time.as_deref().unwrap_or(NA), false);
    overview.add(
        "Priority (nice)",
        &d.nice
            .map_or_else(|| NA.to_owned(), crate::actions::priority_text),
        false,
    );
    if let Some(n) = d.open_fds {
        overview.add("Open files", &n.to_string(), false);
    }
    content.append(overview.widget());

    let res = PropertyList::group("Resources");
    res.add("CPU", &format::opt_percent_detail(d.cpu_pct), false);
    res.add(
        "Memory",
        &d.mem_bytes
            .map_or_else(|| NA.to_owned(), |b| format::bytes_with(b, units.mem)),
        false,
    );
    res.add(
        "Swap",
        &d.swap_bytes
            .map_or_else(|| NA.to_owned(), |b| format::bytes_with(b, units.mem)),
        false,
    );
    res.add(
        "Disk I/O",
        &d.disk_bps.map_or_else(|| NA.to_owned(), format::disk_rate),
        false,
    );
    res.add("GPU", &format::opt_percent_detail(d.gpu_pct), false);
    res.add(
        "GPU memory",
        &d.gpu_mem_bytes
            .map_or_else(|| NA.to_owned(), |b| format::bytes_with(b, units.mem)),
        false,
    );
    content.append(res.widget());

    let paths = PropertyList::group("Command and paths");
    paths.add("Executable", d.exe.as_deref().unwrap_or(NA), true);
    paths.add("Working directory", d.cwd.as_deref().unwrap_or(NA), true);
    paths.add("Command line", d.cmdline.as_deref().unwrap_or(NA), true);
    paths.add("Control group", d.cgroup.as_deref().unwrap_or(NA), true);
    paths.add("Unit", d.unit.as_deref().unwrap_or(NA), true);
    content.append(paths.widget());

    let subtitle = match d.user.as_deref() {
        Some(u) => format!("PID {} · {}", d.pid, u),
        None => format!("PID {}", d.pid),
    };
    let dialog = detail_shell(&d.name, &subtitle, 560, 600, &content);
    // Footer: "End process" (danger) left, "Close" right.
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, space::S);
    footer.add_css_class("dialog-footer");
    let end = gtk::Button::with_label("End process");
    end.add_css_class("action");
    end.add_css_class("danger");
    end.set_sensitive(d.pid > 0 && on_end.is_some());
    let close = gtk::Button::with_label("Close");
    close.add_css_class("action");
    close.set_hexpand(true);
    close.set_halign(gtk::Align::End);
    footer.append(&end);
    footer.append(&close);
    if let Some(tv) = dialog.child().and_downcast::<adw::ToolbarView>() {
        tv.add_bottom_bar(&footer);
    }
    {
        let dlg = dialog.clone();
        close.connect_clicked(move |_| {
            dlg.close();
        });
    }
    if let Some(cb) = on_end {
        let dlg = dialog.clone();
        end.connect_clicked(move |_| {
            dlg.close();
            cb();
        });
    }
    dialog.present(Some(parent));
    dialog
}

pub fn show_service_details(
    parent: &impl IsA<gtk::Widget>,
    s: &ServiceData,
    units: UnitPrefs,
) -> adw::Dialog {
    let content = gtk::Box::new(gtk::Orientation::Vertical, space::L);
    let group = PropertyList::group("Unit");
    group.add("Name", &s.name, true);
    group.add(
        "Description",
        if s.description.is_empty() {
            NA
        } else {
            &s.description
        },
        false,
    );
    group.add("Scope", if s.system { "System" } else { "User" }, false);
    group.add("State", &format!("{} ({})", s.active, s.sub), false);
    group.add(
        "Startup",
        if s.unit_file.is_empty() {
            NA
        } else {
            &s.unit_file
        },
        false,
    );
    group.add("PID", &format::opt_pid(s.pid), true);
    group.add(
        "Memory",
        &s.mem_bytes
            .map_or_else(|| NA.to_owned(), |b| format::bytes_with(b, units.mem)),
        false,
    );
    content.append(group.widget());

    let subtitle = format!("{} · {}", if s.system { "System" } else { "User" }, s.sub);
    let dialog = detail_shell(&s.name, &subtitle, 480, 460, &content);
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
