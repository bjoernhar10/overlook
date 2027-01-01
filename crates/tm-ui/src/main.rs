//! Overlook — GTK4/libadwaita system monitor for Linux.
//!
//! Built with Relm4 as the application shell, delegating to three views:
//! Performance, Processes, and Services.

mod actions;
mod apps;
mod devices;
mod dialogs;
mod empty;
mod format;
mod graph;
mod history;
mod mini;
mod mock_tweaks;
mod performance;
mod row;
mod services;
mod settings;
mod startup;
mod theme;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use relm4::{ComponentParts, ComponentSender, RelmApp, SimpleComponent};
use tm_core::{HistoryWindow, Sampler, Snapshot};

use crate::apps::AppsView;
use crate::devices::ViewOpts;
use crate::format::UnitPrefs;
use crate::history::HistoryStore;
use crate::mini::MiniView;
use crate::performance::PerformanceView;
use crate::services::ServicesView;
use crate::settings::ProcColumns;
use crate::settings::{GraphWindow, MemUnit, NetUnit, Settings, ThemeKind, UpdateInterval};
use crate::startup::StartupView;

const APP_ID: &str = "io.github.bjoernhar10.overlook";
const APP_NAME: &str = "Overlook";

#[derive(Clone, Debug)]
struct Options {
    screenshot_dir: Option<PathBuf>,
    screenshot_after: u64,
}

fn parse_args() -> Result<Option<Options>, String> {
    let mut screenshot_dir = None;
    let mut screenshot_after = 3u64;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "{APP_NAME} {}
Usage: overlook [--help | --version] [--screenshot-dir DIR] [--screenshot-after SECONDS]",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--screenshot-dir" => {
                let p = it
                    .next()
                    .ok_or_else(|| "--screenshot-dir requires a directory path".to_owned())?;
                screenshot_dir = Some(PathBuf::from(p));
            }
            "--screenshot-after" => {
                let s = it
                    .next()
                    .ok_or_else(|| "--screenshot-after requires a number of seconds".to_owned())?;
                screenshot_after = s
                    .parse::<u64>()
                    .map_err(|_| "--screenshot-after must be a non-negative integer".to_owned())?;
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown option: {other}"));
            }
            _ => {}
        }
    }
    Ok(Some(Options {
        screenshot_dir,
        screenshot_after,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Performance,
    Processes,
    Services,
    Startup,
}

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Tab::Performance => "performance",
            Tab::Processes => "processes",
            Tab::Services => "services",
            Tab::Startup => "startup",
        }
    }
}

#[derive(Debug)]
enum Msg {
    Poll,
    Switch(Tab),
    SelectDevice,
    SetWindow(GraphWindow),
    SetTheme(ThemeKind),
    SetInterval(UpdateInterval),
    SetMemUnit(MemUnit),
    SetNetUnit(NetUnit),
    ToggleSearch,
    CloseSearch,
    ReloadServices,
    TogglePrivilegedReads(bool),
    SetHighlight(bool),
    SetSparklines(bool),
    SystemThemeChanged,
    OpenDevice(String),
    EndProcess(bool),
    Preferences,
    Shortcuts,
    Columns(ProcColumns),
    Table(apps::TableState),
    ToggleMini,
    LeaveMini,
    MiniClosed((i32, i32)),
    About,
    Quit,
    CaptureScreenshots,
}

struct App {
    rx: Receiver<Snapshot>,
    sampler: Sampler,
    history: HistoryStore,
    last_snapshot: Option<Snapshot>,
    services_loaded: bool,
    startup_loaded: bool,
    settings: Settings,
    tab: Tab,
    search_open: bool,
    window: adw::ApplicationWindow,
    toast_overlay: adw::ToastOverlay,
    stack: gtk::Stack,
    search_revealer: gtk::Revealer,
    search_stack: gtk::Stack,
    search_btn: gtk::ToggleButton,
    perf_search: gtk::SearchEntry,
    tab_btns: [gtk::ToggleButton; 4],
    priv_action: gio::SimpleAction,
    perf: Rc<PerformanceView>,
    apps: Rc<AppsView>,
    services: Rc<ServicesView>,
    startup: Rc<StartupView>,
    screenshot_dir: Option<PathBuf>,
    mini: Option<Rc<MiniView>>,
    mini_active: bool,
    sender: ComponentSender<Self>,
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(mini) = self.mini.as_ref() {
            mini.window.destroy();
        }
    }
}

impl App {
    /// Reloads the device history from the backend's 15-minute ring buffer.
    /// The full 15 minutes are loaded so sidebar sparklines (1 min) and every
    /// graph window can be sliced from the same data by timestamp.
    fn reload_history(&mut self) {
        let mut samples = self.sampler.history(HistoryWindow::M15);
        mock_tweaks::apply_history(&mut samples);
        devices::load_history(&mut self.history, &samples);
    }

    fn ensure_mini(&mut self) -> Option<Rc<MiniView>> {
        if self.mini.is_none() {
            let app = self
                .window
                .application()
                .and_then(|a| a.downcast::<adw::Application>().ok());
            let mini = MiniView::new(app.as_ref(), self.settings.mini_size);
            let s = self.sender.clone();
            mini.set_on_close(move |size| s.input(Msg::MiniClosed(size)));
            let s = self.sender.clone();
            mini.set_on_expand(move || s.input(Msg::LeaveMini));
            let s = self.sender.clone();
            mini.set_on_device(move |id| s.input(Msg::OpenDevice(id)));
            self.mini = Some(mini);
        }
        self.mini.clone()
    }

    fn enter_mini(&mut self) {
        let Some(mini) = self.ensure_mini() else {
            return;
        };
        if let Some(snap) = self.last_snapshot.as_ref() {
            mini.update(&devices::devices(snap, &self.history, self.view_opts()));
        }
        self.mini_active = true;
        mini.present();
        self.window.set_visible(false);
    }

    fn leave_mini(&mut self) {
        if let Some(mini) = self.mini.as_ref() {
            self.settings.mini_size = mini.size();
            self.settings.save();
            mini.hide();
        }
        self.mini_active = false;
        self.window.present();
    }

    fn view_opts(&self) -> ViewOpts {
        ViewOpts {
            theme: theme::current_theme(),
            window: self.settings.graph_window,
            interval: self.settings.update_interval,
            units: UnitPrefs {
                mem: self.settings.mem_unit,
                net: self.settings.net_unit,
            },
            sparklines: self.settings.sidebar_sparklines,
        }
    }

    fn unit_prefs(&self) -> UnitPrefs {
        UnitPrefs {
            mem: self.settings.mem_unit,
            net: self.settings.net_unit,
        }
    }

    fn refresh_views(&self) {
        let units = self.unit_prefs();
        self.apps.set_units(units);
        self.services.set_units(units);
        if let Some(snap) = self.last_snapshot.as_ref() {
            self.perf.update(snap, &self.history, self.view_opts());
        }
    }

    fn toast(&self, text: String) {
        let t = adw::Toast::new(&text);
        t.set_timeout(3);
        self.toast_overlay.add_toast(t);
    }

    fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.stack.set_visible_child_name(tab.name());
        self.search_stack.set_visible_child_name(tab.name());
        let idx = match tab {
            Tab::Performance => 0,
            Tab::Processes => 1,
            Tab::Services => 2,
            Tab::Startup => 3,
        };
        if !self.tab_btns[idx].is_active() {
            self.tab_btns[idx].set_active(true);
        }
        if tab == Tab::Startup && !self.startup_loaded {
            self.startup_loaded = true;
            self.startup.reload();
        }
        if tab == Tab::Services && !self.services_loaded {
            self.services_loaded = true;
            self.services.reload();
        }
        if self.search_open {
            self.focus_search();
        }
    }

    fn focus_search(&self) {
        match self.tab {
            Tab::Performance => {
                self.perf_search.grab_focus();
            }
            Tab::Processes => {
                self.apps.search.grab_focus();
            }
            Tab::Services => {
                self.services.search.grab_focus();
            }
            Tab::Startup => {
                self.startup.search.grab_focus();
            }
        }
    }

    fn set_search_open(&mut self, open: bool) {
        self.search_open = open;
        self.search_revealer.set_reveal_child(open);
        if self.search_btn.is_active() != open {
            self.search_btn.set_active(open);
        }
        if open {
            self.focus_search();
        } else {
            self.perf_search.set_text("");
            self.apps.search.set_text("");
            self.services.search.set_text("");
            self.startup.search.set_text("");
        }
    }

    fn open_preferences(&self) -> adw::PreferencesDialog {
        let s1 = self.sender.clone();
        let s2 = self.sender.clone();
        let s3 = self.sender.clone();
        let s4 = self.sender.clone();
        let s5 = self.sender.clone();
        let s6 = self.sender.clone();
        let s7 = self.sender.clone();
        let s8 = self.sender.clone();
        dialogs::show_preferences(
            &self.window,
            &self.settings,
            actions::privileged_reads_enabled(),
            dialogs::PrefCallbacks {
                on_theme: Box::new(move |t| s1.input(Msg::SetTheme(t))),
                on_interval: Box::new(move |iv| s2.input(Msg::SetInterval(iv))),
                on_window: Box::new(move |w| s3.input(Msg::SetWindow(w))),
                on_mem_unit: Box::new(move |u| s4.input(Msg::SetMemUnit(u))),
                on_net_unit: Box::new(move |u| s5.input(Msg::SetNetUnit(u))),
                on_privileged: Box::new(move |v| s6.input(Msg::TogglePrivilegedReads(v))),
                on_highlight: Box::new(move |v| s7.input(Msg::SetHighlight(v))),
                on_sparklines: Box::new(move |v| s8.input(Msg::SetSparklines(v))),
            },
        )
    }

    fn show_about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name(APP_NAME)
            .version(env!("CARGO_PKG_VERSION"))
            .license_type(gtk::License::MitX11)
            .website("https://github.com/bjoernhar10/overlook")
            .comments(if tm_core::is_flatpak() {
                "System monitor for Linux — performance, processes, and services.\nRunning as Flatpak."
            } else {
                "System monitor for Linux — performance, processes, and services."
            })
            .build();
        about.present(Some(&self.window));
    }

    fn capture_screenshots(&mut self) {
        let Some(dir) = self.screenshot_dir.clone() else {
            return;
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("screenshot-dir: {e}");
            self.window.close();
            return;
        }
        let mut plan: Vec<(String, Tab, Option<String>, Option<&'static str>)> = Vec::new();
        for id in self.perf.device_ids() {
            let safe: String = id
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            plan.push((format!("perf-{safe}.png"), Tab::Performance, Some(id), None));
        }
        plan.push(("processes.png".into(), Tab::Processes, None, None));
        plan.push(("services.png".into(), Tab::Services, None, None));
        plan.push(("startup.png".into(), Tab::Startup, None, None));
        plan.push((
            "preferences.png".into(),
            Tab::Performance,
            Some("cpu".into()),
            Some("prefs"),
        ));
        plan.push((
            "column-chooser.png".into(),
            Tab::Processes,
            None,
            Some("columns"),
        ));
        plan.push((
            "context-menu.png".into(),
            Tab::Processes,
            None,
            Some("context"),
        ));
        plan.push(("mini-view.png".into(), Tab::Performance, None, Some("mini")));
        plan.push((
            "process-details.png".into(),
            Tab::Processes,
            None,
            Some("proc-details"),
        ));

        let window = self.window.clone();
        let perf = self.perf.clone();
        let apps = self.apps.clone();
        let sender = self.sender.clone();
        self.services_loaded = true;
        self.services.reload();
        let first_pid = apps.first_pid();
        let mini_slot = Rc::new(RefCell::new(self.ensure_mini()));

        glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_millis(450)).await;
            for (file, tab, dev, overlay) in plan {
                sender.input(Msg::Switch(tab));
                if let Some(id) = dev.as_deref() {
                    perf.select(id);
                    sender.input(Msg::SelectDevice);
                }
                glib::timeout_future(Duration::from_millis(260)).await;
                if overlay == Some("prefs") {
                    sender.input(Msg::Preferences);
                    glib::timeout_future(Duration::from_millis(260)).await;
                } else if overlay == Some("proc-details") {
                    if let Some(pid) = first_pid {
                        apps.show_details_for_pid(pid);
                        glib::timeout_future(Duration::from_millis(260)).await;
                    }
                } else if overlay == Some("columns") {
                    apps.show_column_chooser();
                    glib::timeout_future(Duration::from_millis(260)).await;
                } else if overlay == Some("context") {
                    apps.select_first_process();
                    glib::timeout_future(Duration::from_millis(120)).await;
                    apps.show_context_menu_at(420, 260);
                    glib::timeout_future(Duration::from_millis(300)).await;
                } else if overlay == Some("mini") {
                    sender.input(Msg::ToggleMini);
                    glib::timeout_future(Duration::from_millis(500)).await;
                }
                let path = dir.join(&file);
                let rendered = if overlay == Some("mini") {
                    match mini_slot.borrow().as_ref() {
                        Some(mini) => render_mini_png(&mini.window, &path),
                        None => Err("mini view not created".to_owned()),
                    }
                } else {
                    render_widget_png(&window, &path)
                };
                if let Err(e) = rendered {
                    eprintln!("screenshot {file}: {e}");
                }
                if overlay == Some("columns") || overlay == Some("context") {
                    apps.hide_popovers();
                }
                if let Some(id) = dev.as_deref() {
                    let extra = if id == "cpu"
                        && overlay.is_none()
                        && crate::mock_tweaks::has_expanded_cpus()
                    {
                        Some(("perf-cpu-64.png".to_owned(), false))
                    } else if id.starts_with("gpu:") && overlay.is_none() {
                        Some((
                            format!("{}-engines.png", file.trim_end_matches(".png")),
                            true,
                        ))
                    } else {
                        None
                    };
                    if let Some((extra_file, engines)) = extra {
                        if perf.scroll_to_grid_for_screenshot(engines) {
                            glib::timeout_future(Duration::from_millis(260)).await;
                            if let Err(e) = render_widget_png(&window, &dir.join(&extra_file)) {
                                eprintln!("screenshot {extra_file}: {e}");
                            }
                        }
                        perf.reset_screenshot_scroll();
                        glib::timeout_future(Duration::from_millis(100)).await;
                    }
                }
                if overlay == Some("mini") {
                    sender.input(Msg::LeaveMini);
                    glib::timeout_future(Duration::from_millis(200)).await;
                }
                if overlay.is_some() {
                    // Close modal dialog via Escape key or closing visible dialog.
                    if let Some(d) = window.visible_dialog() {
                        d.force_close();
                        glib::timeout_future(Duration::from_millis(120)).await;
                    }
                }
            }
            window.close();
        });
    }
}

fn render_mini_png(window: &adw::Window, path: &std::path::Path) -> Result<(), String> {
    let (w, h) = crate::mini::full_window_size(window);
    render_png(window, path, w.max(1), h.max(1))
}

fn render_widget_png(widget: &impl IsA<gtk::Widget>, path: &std::path::Path) -> Result<(), String> {
    let w = widget.width().max(1);
    let h = widget.height().max(1);
    render_png(widget, path, w, h)
}

fn render_png(
    widget: &impl IsA<gtk::Widget>,
    path: &std::path::Path,
    w: i32,
    h: i32,
) -> Result<(), String> {
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(w), f64::from(h));
    let node = snapshot
        .to_node()
        .ok_or_else(|| "empty render node".to_owned())?;
    let native = widget
        .native()
        .ok_or_else(|| "widget has no native".to_owned())?;
    let renderer = native
        .renderer()
        .ok_or_else(|| "native has no GSK renderer".to_owned())?;
    let rect = gtk::graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
    let texture = renderer.render_texture(&node, Some(&rect));
    texture
        .save_to_png(path)
        .map_err(|e| format!("save_to_png failed: {e}"))
}

impl SimpleComponent for App {
    type Init = Options;
    type Input = Msg;
    type Output = ();
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        let style = adw::StyleManager::default();
        style.set_color_scheme(adw::ColorScheme::ForceDark);
        let win = adw::ApplicationWindow::builder()
            .title(APP_NAME)
            .default_width(1280)
            .default_height(800)
            .build();
        win.set_size_request(900, 600);
        win.add_css_class("overlook");
        win
    }

    fn init(
        opts: Self::Init,
        window: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let settings = Settings::load();
        theme::apply_choice(settings.theme, settings.last_dark_theme);
        {
            let s = sender.clone();
            adw::StyleManager::default()
                .connect_dark_notify(move |_| s.input(Msg::SystemThemeChanged));
        }

        let toast_overlay = adw::ToastOverlay::new();
        let to_toast = {
            let overlay = toast_overlay.clone();
            move |msg: String| {
                let t = adw::Toast::new(&msg);
                t.set_timeout(3);
                overlay.add_toast(t);
            }
        };

        let perf = PerformanceView::new(settings.graph_window);
        {
            let s = sender.clone();
            perf.set_on_select(move || s.input(Msg::SelectDevice));
        }
        {
            let s = sender.clone();
            perf.set_on_window_change(move |w| s.input(Msg::SetWindow(w)));
        }
        let apps = AppsView::new(&window, to_toast.clone());
        let services = ServicesView::new(&window, to_toast.clone());
        let startup = StartupView::new(to_toast.clone());
        let initial_units = UnitPrefs {
            mem: settings.mem_unit,
            net: settings.net_unit,
        };
        apps.set_units(initial_units);
        services.set_units(initial_units);
        apps.set_columns_initial(settings.proc_columns);
        apps.set_highlight(settings.highlight_usage);
        apps.apply_table_state(&apps::TableState {
            order: settings.proc_column_order.clone(),
            widths: settings.proc_column_widths.clone(),
            sort: settings.proc_sort.0.clone(),
            sort_desc: settings.proc_sort.1,
        });
        {
            let s = sender.clone();
            apps.set_on_columns_changed(move |cols| s.input(Msg::Columns(cols)));
            let s = sender.clone();
            apps.set_on_table_changed(move |state| s.input(Msg::Table(state)));
            let s = sender.clone();
            apps.set_on_table_changed(move |state| s.input(Msg::Table(state)));
        }

        // Header bar.
        let header = adw::HeaderBar::new();
        header.add_css_class("top-bar");
        header.set_show_title(false);

        let title = gtk::Label::new(Some(APP_NAME));
        title.add_css_class("app-name");
        header.pack_start(&title);

        let tab_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        tab_box.add_css_class("tab-strip");
        let make_tab = |label: &str, group: Option<&gtk::ToggleButton>, tab: Tab| {
            let b = gtk::ToggleButton::with_label(label);
            b.add_css_class("tab-btn");
            if let Some(g) = group {
                b.set_group(Some(g));
            }
            let s = sender.clone();
            b.connect_toggled(move |btn| {
                if btn.is_active() {
                    s.input(Msg::Switch(tab));
                }
            });
            b
        };
        let b_perf = make_tab("Performance", None, Tab::Performance);
        let b_proc = make_tab("Processes", Some(&b_perf), Tab::Processes);
        let b_svc = make_tab("Services", Some(&b_perf), Tab::Services);
        let b_start = make_tab("Startup", Some(&b_perf), Tab::Startup);
        b_perf.set_active(true);
        tab_box.append(&b_perf);
        tab_box.append(&b_proc);
        tab_box.append(&b_svc);
        tab_box.append(&b_start);
        header.pack_start(&tab_box);

        let search_btn = gtk::ToggleButton::new();
        search_btn.set_icon_name("system-search-symbolic");
        search_btn.set_tooltip_text(Some("Search (Ctrl+F)"));
        search_btn.add_css_class("search-btn");
        {
            let s = sender.clone();
            search_btn.connect_toggled(move |_| s.input(Msg::ToggleSearch));
        }

        let menu = gio::Menu::new();
        menu.append(Some("Mini view"), Some("win.mini-view"));
        menu.append(Some("Preferences"), Some("win.preferences"));
        menu.append(Some("Keyboard shortcuts"), Some("win.shortcuts"));
        let sec_priv = gio::Menu::new();
        sec_priv.append(
            Some("Read other users' processes"),
            Some("win.privileged-reads"),
        );
        menu.append_section(None, &sec_priv);
        let sec_about = gio::Menu::new();
        sec_about.append(Some("About Overlook"), Some("win.about"));
        menu.append_section(None, &sec_about);

        let menu_btn = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .tooltip_text("Menu")
            .build();
        header.pack_end(&menu_btn);
        header.pack_end(&search_btn);

        let priv_action = gio::SimpleAction::new_stateful(
            "privileged-reads",
            None,
            &actions::privileged_reads_enabled().to_variant(),
        );
        {
            let s = sender.clone();
            priv_action.connect_change_state(move |_, val| {
                if let Some(v) = val.and_then(glib::Variant::get::<bool>) {
                    s.input(Msg::TogglePrivilegedReads(v));
                }
            });
        }
        window.add_action(&priv_action);
        {
            let act = priv_action.clone();
            apps.set_on_privileged_changed(move |enabled| {
                act.set_state(&enabled.to_variant());
            });
        }

        let add_win_action = |name: &str, msg: fn() -> Msg| {
            let act = gio::SimpleAction::new(name, None);
            let s = sender.clone();
            act.connect_activate(move |_, _| s.input(msg()));
            window.add_action(&act);
        };
        add_win_action("preferences", || Msg::Preferences);
        add_win_action("shortcuts", || Msg::Shortcuts);
        add_win_action("about", || Msg::About);
        add_win_action("mini-view", || Msg::ToggleMini);

        // Search bar (Ctrl+F), swaps to the active tab's search field.
        let perf_search = gtk::SearchEntry::new();
        perf_search.set_placeholder_text(Some("Search devices"));
        perf_search.set_hexpand(true);
        {
            let p = Rc::downgrade(&perf);
            perf_search.connect_search_changed(move |e| {
                if let Some(p) = p.upgrade() {
                    p.set_search(&e.text());
                }
            });
        }

        let search_stack = gtk::Stack::new();
        search_stack.add_named(&perf_search, Some(Tab::Performance.name()));
        search_stack.add_named(&apps.search, Some(Tab::Processes.name()));
        search_stack.add_named(&services.search, Some(Tab::Services.name()));
        search_stack.add_named(&startup.search, Some(Tab::Startup.name()));
        search_stack.set_visible_child_name(Tab::Performance.name());

        let search_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        search_bar.add_css_class("search-bar");
        search_bar.append(&search_stack);

        let search_revealer = gtk::Revealer::new();
        search_revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        search_revealer.set_transition_duration(120);
        search_revealer.set_child(Some(&search_bar));

        // Main stack.
        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(120);
        stack.set_vexpand(true);
        stack.set_hexpand(true);
        stack.add_named(&perf.root, Some(Tab::Performance.name()));
        stack.add_named(&apps.root, Some(Tab::Processes.name()));
        stack.add_named(&services.root, Some(Tab::Services.name()));
        stack.add_named(&startup.root, Some(Tab::Startup.name()));
        stack.set_visible_child_name(Tab::Performance.name());

        let mock = actions::use_mock_sampler();
        let (sampler, rx) = actions::start_sampler(settings.update_interval.duration());

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&header);
        if mock {
            // P2: small badge in the header bar instead of a full-width banner.
            let badge = gtk::Label::new(Some("Sample data"));
            badge.add_css_class("demo-badge");
            badge.set_tooltip_text(Some("Sample data active (TM_MOCK=1)"));
            badge.set_valign(gtk::Align::Center);
            header.pack_end(&badge);
        }
        content.append(&search_revealer);
        content.append(&stack);

        toast_overlay.set_child(Some(&content));
        window.set_content(Some(&toast_overlay));

        {
            let keys = gtk::EventControllerKey::new();
            let a = apps.clone();
            keys.connect_key_pressed(move |_, key, _, _| {
                if matches!(key, gtk::gdk::Key::Control_L | gtk::gdk::Key::Control_R) {
                    a.set_ctrl_held(true);
                }
                glib::Propagation::Proceed
            });
            let a = apps.clone();
            keys.connect_key_released(move |_, key, _, _| {
                if matches!(key, gtk::gdk::Key::Control_L | gtk::gdk::Key::Control_R) {
                    a.set_ctrl_held(false);
                }
            });
            window.add_controller(keys);
        }
        // Keyboard shortcuts.
        let keys = gtk::EventControllerKey::new();
        {
            let s = sender.clone();
            keys.connect_key_pressed(move |_, key, _, mods| {
                let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
                match key {
                    gdk::Key::f | gdk::Key::F if ctrl => {
                        s.input(Msg::ToggleSearch);
                        glib::Propagation::Stop
                    }
                    gdk::Key::_1 if ctrl => {
                        s.input(Msg::Switch(Tab::Performance));
                        glib::Propagation::Stop
                    }
                    gdk::Key::_2 if ctrl => {
                        s.input(Msg::Switch(Tab::Processes));
                        glib::Propagation::Stop
                    }
                    gdk::Key::_3 if ctrl => {
                        s.input(Msg::Switch(Tab::Services));
                        glib::Propagation::Stop
                    }
                    gdk::Key::_4 if ctrl => {
                        s.input(Msg::Switch(Tab::Startup));
                        glib::Propagation::Stop
                    }
                    gdk::Key::m | gdk::Key::M if ctrl => {
                        s.input(Msg::ToggleMini);
                        glib::Propagation::Stop
                    }
                    gdk::Key::comma if ctrl => {
                        s.input(Msg::Preferences);
                        glib::Propagation::Stop
                    }
                    gdk::Key::q | gdk::Key::Q if ctrl => {
                        s.input(Msg::Quit);
                        glib::Propagation::Stop
                    }
                    gdk::Key::F1 => {
                        s.input(Msg::Shortcuts);
                        glib::Propagation::Stop
                    }
                    gdk::Key::question if ctrl => {
                        s.input(Msg::Shortcuts);
                        glib::Propagation::Stop
                    }
                    gdk::Key::Delete => {
                        s.input(Msg::EndProcess(shift));
                        glib::Propagation::Stop
                    }
                    gdk::Key::Escape => {
                        s.input(Msg::CloseSearch);
                        glib::Propagation::Stop
                    }
                    gdk::Key::F5 => {
                        s.input(Msg::ReloadServices);
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
        }
        window.add_controller(keys);

        {
            let s = sender.clone();
            glib::timeout_add_local(Duration::from_millis(200), move || {
                s.input(Msg::Poll);
                glib::ControlFlow::Continue
            });
        }

        if opts.screenshot_dir.is_some() {
            let s = sender.clone();
            let after = opts.screenshot_after;
            glib::timeout_add_local_once(Duration::from_secs(after), move || {
                s.input(Msg::CaptureScreenshots);
            });
        }

        let model = App {
            rx,
            sampler,
            history: HistoryStore::default(),
            last_snapshot: None,
            services_loaded: false,
            startup_loaded: false,
            settings,
            tab: Tab::Performance,
            search_open: false,
            window,
            toast_overlay,
            stack,
            search_revealer,
            search_stack,
            search_btn,
            perf_search,
            tab_btns: [b_perf, b_proc, b_svc, b_start],
            priv_action,
            perf,
            apps,
            services,
            startup,
            screenshot_dir: opts.screenshot_dir,
            mini: None,
            mini_active: false,
            sender,
        };
        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, msg: Self::Input, _sender: ComponentSender<Self>) {
        match msg {
            Msg::Poll => {
                self.perf.apply_width(self.window.width());
                let mut latest = None;
                while let Ok(s) = self.rx.try_recv() {
                    latest = Some(s);
                }
                if let Some(mut s) = latest {
                    mock_tweaks::apply_snapshot(&mut s);
                    self.reload_history();
                    self.perf.update(&s, &self.history, self.view_opts());
                    self.apps.set_mem_total(s.mem.total_bytes);
                    self.apps.update(&s.processes);
                    if let Some(mini) = self.mini.as_ref() {
                        if mini.is_visible() {
                            mini.update(&devices::devices(&s, &self.history, self.view_opts()));
                        }
                    }
                    self.last_snapshot = Some(s);
                }
            }
            Msg::Switch(tab) => self.set_tab(tab),
            Msg::SelectDevice => {
                if let Some(s) = self.last_snapshot.as_ref() {
                    self.perf.update(s, &self.history, self.view_opts());
                }
            }
            Msg::SetWindow(w) => {
                self.settings.graph_window = w;
                self.settings.save();
                self.perf.set_window(w);
                // Seed the graphs from the backend history for the new window.
                let _ = self.sampler.history(history::backend_window(w));
                self.reload_history();
                self.refresh_views();
            }
            Msg::SystemThemeChanged => {
                if self.settings.theme == ThemeKind::System {
                    theme::apply_choice(self.settings.theme, self.settings.last_dark_theme);
                    self.refresh_views();
                }
            }
            Msg::SetTheme(t) => {
                self.settings.theme = t;
                if matches!(t, ThemeKind::Mocha | ThemeKind::Gray) {
                    self.settings.last_dark_theme = t;
                }
                self.settings.save();
                theme::apply_choice(t, self.settings.last_dark_theme);
                self.refresh_views();
                if let (Some(mini), Some(snap)) = (self.mini.as_ref(), self.last_snapshot.as_ref())
                {
                    mini.update(&devices::devices(snap, &self.history, self.view_opts()));
                    mini.window.queue_draw();
                }
            }
            Msg::SetInterval(iv) => {
                if self.settings.update_interval != iv {
                    self.settings.update_interval = iv;
                    self.settings.save();
                    actions::set_sampler_interval(&self.sampler, iv.duration());
                    self.refresh_views();
                }
            }
            Msg::SetMemUnit(u) => {
                self.settings.mem_unit = u;
                self.settings.save();
                self.refresh_views();
            }
            Msg::SetNetUnit(u) => {
                self.settings.net_unit = u;
                self.settings.save();
                self.refresh_views();
            }
            Msg::ToggleSearch => {
                let want = self.search_btn.is_active();
                if want == self.search_open {
                    self.set_search_open(!self.search_open);
                } else {
                    self.set_search_open(want);
                }
            }
            Msg::CloseSearch => {
                if self.search_open {
                    self.set_search_open(false);
                }
            }
            Msg::ReloadServices => {
                if self.tab == Tab::Services {
                    self.services.reload();
                    self.toast("Services reloaded".into());
                } else if self.tab == Tab::Startup {
                    self.startup.reload();
                }
            }
            Msg::TogglePrivilegedReads(enable) => {
                self.priv_action.set_state(&enable.to_variant());
                self.apps.set_privileged_reads(enable);
            }
            Msg::SetHighlight(v) => {
                self.settings.highlight_usage = v;
                self.settings.save();
                self.apps.set_highlight(v);
            }
            Msg::SetSparklines(v) => {
                self.settings.sidebar_sparklines = v;
                self.settings.save();
                self.refresh_views();
            }
            Msg::EndProcess(force) => {
                if self.tab == Tab::Processes {
                    if force {
                        self.apps.end_selected_kill();
                    } else {
                        self.apps.end_selected_term();
                    }
                }
            }
            Msg::Preferences => {
                let _ = self.open_preferences();
            }
            Msg::Shortcuts => {
                let _ = dialogs::show_shortcuts(&self.window);
            }
            Msg::About => self.show_about(),
            Msg::Table(state) => {
                self.settings.proc_column_order = state.order;
                self.settings.proc_column_widths = state.widths;
                self.settings.proc_sort = (state.sort, state.sort_desc);
                self.settings.save();
            }
            Msg::Columns(cols) => {
                self.settings.proc_columns = cols;
                self.settings.save();
            }
            Msg::ToggleMini => {
                if self.mini_active {
                    self.leave_mini();
                } else {
                    self.enter_mini();
                }
            }
            Msg::LeaveMini => self.leave_mini(),
            Msg::OpenDevice(id) => {
                self.set_tab(Tab::Performance);
                self.perf.select(&id);
            }
            Msg::MiniClosed(size) => {
                self.settings.mini_size = size;
                self.settings.save();
                if self.mini_active {
                    self.mini_active = false;
                    self.window.present();
                }
            }
            Msg::Quit => {
                if let Some(mini) = self.mini.as_ref() {
                    self.settings.mini_size = mini.size();
                    self.settings.save();
                }
                self.window.close();
            }
            Msg::CaptureScreenshots => self.capture_screenshots(),
        }
    }
}

fn main() {
    let opts = match parse_args() {
        Ok(Some(o)) => o,
        Ok(None) => return,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };
    let app = RelmApp::new(APP_ID).with_args(vec![APP_NAME.into()]);
    app.run::<App>(opts);
}
