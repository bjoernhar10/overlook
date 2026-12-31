//! Overlook — GTK4/libadwaita system monitor for Linux.
//!
//! Built with Relm4 as the application shell, delegating to three views:
//! Performance, Processes, and Services.

mod actions;
mod apps;
mod devices;
mod format;
mod graph;
mod history;
mod performance;
mod row;
mod services;
mod theme;

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use relm4::{ComponentParts, ComponentSender, RelmApp, SimpleComponent};
use tm_core::{Sampler, Snapshot};

use crate::apps::AppsView;
use crate::history::HistoryStore;
use crate::performance::PerformanceView;
use crate::services::ServicesView;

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
}

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Tab::Performance => "performance",
            Tab::Processes => "processes",
            Tab::Services => "services",
        }
    }
}

#[derive(Debug)]
enum Msg {
    Poll,
    Switch(Tab),
    SelectDevice,
    ToggleSearch,
    CloseSearch,
    ReloadServices,
    TogglePrivilegedReads(bool),
    About,
    CaptureScreenshots,
}

struct App {
    rx: Receiver<Snapshot>,
    history: HistoryStore,
    last_snapshot: Option<Snapshot>,
    services_loaded: bool,
    tab: Tab,
    search_open: bool,
    window: adw::ApplicationWindow,
    toast_overlay: adw::ToastOverlay,
    stack: gtk::Stack,
    search_revealer: gtk::Revealer,
    search_stack: gtk::Stack,
    search_btn: gtk::ToggleButton,
    perf_search: gtk::SearchEntry,
    tab_btns: [gtk::ToggleButton; 3],
    priv_action: gio::SimpleAction,
    perf: Rc<PerformanceView>,
    apps: Rc<AppsView>,
    services: Rc<ServicesView>,
    screenshot_dir: Option<PathBuf>,
}

impl App {
    fn show_toast(&self, text: &str) {
        let toast = adw::Toast::new(text);
        toast.set_timeout(3);
        self.toast_overlay.add_toast(toast);
    }

    fn set_search_open(&mut self, open: bool) {
        self.search_open = open;
        self.search_revealer.set_reveal_child(open);
        if self.search_btn.is_active() != open {
            self.search_btn.set_active(open);
        }
        if open {
            self.focus_active_search();
        }
    }

    fn focus_active_search(&self) {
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
        }
    }

    fn capture_screenshots(&self, sender: ComponentSender<Self>) {
        let Some(dir) = self.screenshot_dir.clone() else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        let window = self.window.clone();
        let stack = self.stack.clone();
        let perf = self.perf.clone();
        let tab_btns = self.tab_btns.clone();
        let services = self.services.clone();
        let gpu_id = self
            .last_snapshot
            .as_ref()
            .and_then(|s| s.gpus.first().map(|g| g.id.clone()))
            .unwrap_or_else(|| "gpu:0000:03:00.0".to_owned());

        let mut all = Vec::new();
        if std::env::var_os("TM_SCREENSHOT_ALL").is_some() {
            if let Some(snap) = self.last_snapshot.as_ref() {
                for d in devices::devices(snap, &self.history) {
                    let name = match d.kind {
                        devices::DeviceKind::Cpu => "cpu".to_owned(),
                        devices::DeviceKind::Mem => "memory".to_owned(),
                        devices::DeviceKind::Gpu => "gpu".to_owned(),
                        devices::DeviceKind::Fan => "fan".to_owned(),
                        devices::DeviceKind::Disk | devices::DeviceKind::Net => {
                            d.title.to_lowercase().replace(' ', "-")
                        }
                    };
                    all.push((name, Tab::Performance, Some(d.id)));
                }
            }
            all.push(("processes".to_owned(), Tab::Processes, None));
            all.push(("services".to_owned(), Tab::Services, None));
        }
        glib::spawn_future_local(async move {
            let shots: Vec<(String, Tab, Option<String>)> = if all.is_empty() {
                vec![
                    (
                        "01-performance-cpu".into(),
                        Tab::Performance,
                        Some("cpu".into()),
                    ),
                    ("02-performance-gpu".into(), Tab::Performance, Some(gpu_id)),
                    ("03-processes".into(), Tab::Processes, None),
                    ("04-services".into(), Tab::Services, None),
                ]
            } else {
                all
            };
            for (name, tab, device) in shots {
                stack.set_visible_child_name(tab.name());
                for (i, btn) in tab_btns.iter().enumerate() {
                    let active = matches!(
                        (i, tab),
                        (0, Tab::Performance) | (1, Tab::Processes) | (2, Tab::Services)
                    );
                    btn.set_active(active);
                }
                if tab == Tab::Services {
                    services.reload();
                }
                if let Some(ref id) = device {
                    perf.select(id);
                    sender.input(Msg::SelectDevice);
                }
                glib::timeout_future(Duration::from_millis(500)).await;
                let path = dir.join(format!("{name}.png"));
                save_widget_png(&window, &path);
            }
            window.close();
        });
    }
}

fn save_widget_png(widget: &impl IsA<gtk::Widget>, path: &std::path::Path) {
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    // Capture the complete window surface, including its decoration.
    let native = match widget.native() {
        Some(n) => n,
        None => return,
    };
    let (w, h) = native
        .surface()
        .filter(|_| std::env::var_os("TM_SCREENSHOT_SIZE").is_some())
        .map(|s| (s.width(), s.height()))
        .unwrap_or((widget.width().max(1), widget.height().max(1)));
    let w = w.max(1);
    let h = h.max(1);
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(w), f64::from(h));
    let Some(node) = snapshot.to_node() else {
        return;
    };
    let Some(renderer) = native.renderer() else {
        return;
    };
    let bounds = gtk::graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
    let texture = renderer.render_texture(&node, Some(&bounds));
    let _ = texture.save_to_png(path);
}

impl SimpleComponent for App {
    type Init = Options;
    type Input = Msg;
    type Output = ();
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        let size = std::env::var("TM_SCREENSHOT_SIZE").ok().and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse::<i32>().ok()?, h.parse::<i32>().ok()?))
        });
        let (width, height) = size.unwrap_or((1280, 820));
        adw::ApplicationWindow::builder()
            .title(APP_NAME)
            .default_width(width)
            .default_height(height)
            .build()
    }

    fn init(
        opts: Self::Init,
        window: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        theme::install();

        window.add_css_class("overlook");
        window.set_size_request(760, 500);

        let toast_overlay = adw::ToastOverlay::new();
        let make_toast = {
            let overlay = toast_overlay.clone();
            move |text: String| {
                let toast = adw::Toast::new(&text);
                toast.set_timeout(3);
                overlay.add_toast(toast);
            }
        };

        let perf = PerformanceView::new();
        {
            let s = sender.clone();
            perf.set_on_select(move |_| s.input(Msg::SelectDevice));
        }
        let apps = AppsView::new(&window, make_toast.clone());
        let services = ServicesView::new(make_toast);

        // Header bar: tab buttons left, search & menu right.
        let header = adw::HeaderBar::new();
        header.add_css_class("top-bar");
        header.set_show_title(false);

        let tabs_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        tabs_box.add_css_class("tab-strip");
        let btn_perf = gtk::ToggleButton::with_label("Performance");
        let btn_apps = gtk::ToggleButton::with_label("Processes");
        let btn_srv = gtk::ToggleButton::with_label("Services");
        btn_apps.set_group(Some(&btn_perf));
        btn_srv.set_group(Some(&btn_perf));
        btn_perf.set_active(true);
        for (btn, tab) in [
            (&btn_perf, Tab::Performance),
            (&btn_apps, Tab::Processes),
            (&btn_srv, Tab::Services),
        ] {
            btn.add_css_class("tab-btn");
            let s = sender.clone();
            btn.connect_toggled(move |b| {
                if b.is_active() {
                    s.input(Msg::Switch(tab));
                }
            });
            tabs_box.append(btn);
        }
        let brand = gtk::Label::new(Some(APP_NAME));
        brand.add_css_class("app-name");
        brand.set_valign(gtk::Align::Center);
        header.pack_start(&brand);
        header.pack_start(&tabs_box);

        let search_btn = gtk::ToggleButton::new();
        search_btn.set_icon_name("system-search-symbolic");
        search_btn.set_tooltip_text(Some("Search (Ctrl+F)"));
        search_btn.add_css_class("search-btn");
        search_btn.update_property(&[gtk::accessible::Property::Label("Search")]);
        {
            let s = sender.clone();
            search_btn.connect_clicked(move |_| s.input(Msg::ToggleSearch));
        }

        let menu = gio::Menu::new();
        menu.append(Some("Reload services"), Some("win.reload-services"));
        menu.append(
            Some("Read other users' processes"),
            Some("win.privileged-reads"),
        );
        menu.append(Some("About Overlook"), Some("win.about"));
        let menu_btn = gtk::MenuButton::new();
        menu_btn.set_icon_name("open-menu-symbolic");
        menu_btn.set_tooltip_text(Some("Menu"));
        menu_btn.set_menu_model(Some(&menu));
        menu_btn.update_property(&[gtk::accessible::Property::Label("Menu")]);
        header.pack_end(&menu_btn);
        header.pack_end(&search_btn);

        // Window actions for the menu.
        let reload_action = gio::SimpleAction::new("reload-services", None);
        {
            let s = sender.clone();
            reload_action.connect_activate(move |_, _| s.input(Msg::ReloadServices));
        }
        window.add_action(&reload_action);

        let priv_action = gio::SimpleAction::new_stateful(
            "privileged-reads",
            None,
            &actions::privileged_reads_enabled().to_variant(),
        );
        {
            let s = sender.clone();
            priv_action.connect_change_state(move |_, value| {
                if let Some(enable) = value.and_then(|v| v.get::<bool>()) {
                    s.input(Msg::TogglePrivilegedReads(enable));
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

        let about_action = gio::SimpleAction::new("about", None);
        {
            let s = sender.clone();
            about_action.connect_activate(move |_, _| s.input(Msg::About));
        }
        window.add_action(&about_action);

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
        stack.set_visible_child_name(Tab::Performance.name());

        let mock = actions::use_mock_sampler();
        let rx = if mock {
            Sampler::spawn_mock(Duration::from_secs(1))
        } else {
            Sampler::spawn(Duration::from_secs(1))
        };

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&header);
        if mock {
            let banner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            banner.add_css_class("demo-banner");
            let label = gtk::Label::new(Some("Sample data active (TM_MOCK=1)"));
            label.set_xalign(0.0);
            banner.append(&label);
            content.append(&banner);
        }
        content.append(&search_revealer);
        content.append(&stack);

        toast_overlay.set_child(Some(&content));
        window.set_content(Some(&toast_overlay));

        // Keyboard shortcuts: Ctrl+F search, Escape close, Ctrl+1..3 tabs, F5 reload services.
        let keys = gtk::EventControllerKey::new();
        {
            let s = sender.clone();
            keys.connect_key_pressed(move |_, key, _, mods| {
                if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                    match key {
                        gdk::Key::f | gdk::Key::F => {
                            s.input(Msg::ToggleSearch);
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::_1 => {
                            s.input(Msg::Switch(Tab::Performance));
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::_2 => {
                            s.input(Msg::Switch(Tab::Processes));
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::_3 => {
                            s.input(Msg::Switch(Tab::Services));
                            return glib::Propagation::Stop;
                        }
                        _ => {}
                    }
                }
                if key == gdk::Key::Escape {
                    s.input(Msg::CloseSearch);
                    return glib::Propagation::Proceed;
                }
                if key == gdk::Key::F5 {
                    s.input(Msg::ReloadServices);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        window.add_controller(keys);

        let model = Self {
            rx,
            history: HistoryStore::default(),
            last_snapshot: None,
            services_loaded: false,
            tab: Tab::Performance,
            search_open: false,
            window: window.clone(),
            toast_overlay,
            stack,
            search_revealer,
            search_stack,
            search_btn,
            perf_search,
            tab_btns: [btn_perf, btn_apps, btn_srv],
            priv_action,
            perf,
            apps,
            services,
            screenshot_dir: opts.screenshot_dir.clone(),
        };

        // Drain the sampler channel on the main loop.
        {
            let s = sender.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                s.input(Msg::Poll);
                glib::ControlFlow::Continue
            });
        }

        if opts.screenshot_dir.is_some() {
            let s = sender.clone();
            let delay = Duration::from_secs(opts.screenshot_after.max(1));
            glib::timeout_add_local_once(delay, move || {
                s.input(Msg::CaptureScreenshots);
            });
        }

        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            Msg::Poll => {
                let mut latest = None;
                while let Ok(snap) = self.rx.try_recv() {
                    devices::record(&mut self.history, &snap);
                    latest = Some(snap);
                }
                if let Some(snap) = latest {
                    self.perf.update(&snap, &self.history);
                    self.apps.update(&snap.processes);
                    self.last_snapshot = Some(snap);
                }
            }
            Msg::SelectDevice => {
                if let Some(ref snap) = self.last_snapshot {
                    self.perf.show_selected(snap, &self.history);
                }
            }
            Msg::Switch(tab) => {
                self.tab = tab;
                self.stack.set_visible_child_name(tab.name());
                self.search_stack.set_visible_child_name(tab.name());
                let idx = match tab {
                    Tab::Performance => 0,
                    Tab::Processes => 1,
                    Tab::Services => 2,
                };
                if !self.tab_btns[idx].is_active() {
                    self.tab_btns[idx].set_active(true);
                }
                if tab == Tab::Services && !self.services_loaded {
                    self.services_loaded = true;
                    self.services.reload();
                }
                if self.search_open {
                    self.focus_active_search();
                }
            }
            Msg::ToggleSearch => {
                let next = !self.search_open;
                self.set_search_open(next);
            }
            Msg::CloseSearch => {
                if self.search_open {
                    self.set_search_open(false);
                }
            }
            Msg::ReloadServices => {
                self.services_loaded = true;
                self.services.reload();
                self.show_toast("Reloading services");
            }
            Msg::TogglePrivilegedReads(enable) => {
                self.apps.set_privileged_reads(enable);
                self.priv_action
                    .set_state(&actions::privileged_reads_enabled().to_variant());
            }
            Msg::About => {
                let about = adw::AboutDialog::builder()
                    .application_name(APP_NAME)
                    .version(env!("CARGO_PKG_VERSION"))
                    .comments("Minimal system monitor for Linux")
                    .license_type(gtk::License::MitX11)
                    .build();
                about.present(Some(&self.window));
            }
            Msg::CaptureScreenshots => {
                self.capture_screenshots(sender);
            }
        }
    }
}

fn main() {
    let opts = match parse_args() {
        Ok(Some(opts)) => opts,
        Ok(None) => return,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(2);
        }
    };
    let app = RelmApp::new(APP_ID).with_args(vec![std::env::args()
        .next()
        .unwrap_or_else(|| "overlook".into())]);
    app.run::<App>(opts);
}
