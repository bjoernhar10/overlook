//! tm-ui: GTK4-Oberfläche von Overlook.
//!
//! Aufruf: tm-ui [--screenshot-dir VERZEICHNIS] [--screenshot-after SEKUNDEN]
//! Im Screenshot-Modus werden alle Ansichten als PNG gespeichert und das
//! Programm beendet sich danach.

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

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use relm4::prelude::*;
use tm_core::{Sampler, Snapshot};

use apps::AppsView;
use history::HistoryStore;
use performance::PerformanceView;
use services::ServicesView;

const APP_ID: &str = "io.github.bjoernhar10.Overlook";

#[derive(Clone, Debug)]
struct Options {
    screenshot_dir: Option<PathBuf>,
    screenshot_after: u64,
}

fn parse_args() -> Options {
    parse_args_from(
        std::env::args_os()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned()),
    )
}

const HELP: &str =
    "Verwendung: overlook [--help | --version] [--screenshot-dir VERZEICHNIS] [--screenshot-after SEKUNDEN]";

fn early_output<I: IntoIterator<Item = String>>(args: I) -> Option<String> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                return Some(format!("Overlook {}", env!("CARGO_PKG_VERSION")));
            }
            "--help" | "-h" => return Some(HELP.to_owned()),
            "--screenshot-dir" | "--screenshot-after" => {
                args.next();
            }
            _ => {}
        }
    }
    None
}

fn parse_args_from<I: IntoIterator<Item = String>>(args: I) -> Options {
    let mut opts = Options {
        screenshot_dir: None,
        screenshot_after: 62,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--screenshot-dir" => opts.screenshot_dir = args.next().map(PathBuf::from),
            "--screenshot-after" => {
                if let Some(v) = args.next().and_then(|v| v.parse().ok()) {
                    opts.screenshot_after = v;
                }
            }
            _ => {}
        }
    }
    opts
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Performance,
    Apps,
    Services,
}

impl Tab {
    fn stack_name(self) -> &'static str {
        match self {
            Tab::Performance => "performance",
            Tab::Apps => "apps",
            Tab::Services => "services",
        }
    }
}

#[derive(Debug)]
enum Msg {
    Snapshot(Box<Snapshot>),
    Tab(Tab),
    ToggleSearch,
    ReloadServices,
    About,
    Screenshots,
}

struct App {
    opts: Options,
    history: HistoryStore,
    perf: Rc<PerformanceView>,
    apps: Rc<AppsView>,
    services: Rc<ServicesView>,
    stack: gtk::Stack,
    tabs: Vec<(Tab, gtk::ToggleButton)>,
    search_bar: gtk::SearchBar,
    search_slot: gtk::Box,
    perf_search: gtk::SearchEntry,
    tab: Tab,
    ticks: Cell<u64>,
    window: adw::ApplicationWindow,
    shot_started: Cell<bool>,
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.connect_parsing_error(|_, section, error| {
        eprintln!("CSS-Fehler in {}: {}", section.to_str(), error);
    });
    provider.load_from_string(&theme::css());
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
}

impl SimpleComponent for App {
    type Init = Options;
    type Input = Msg;
    type Output = ();
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        adw::ApplicationWindow::builder()
            .title("Overlook")
            .default_width(1360)
            .default_height(860)
            .build()
    }

    fn init(
        opts: Self::Init,
        window: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        gtk::Window::set_default_icon_name(APP_ID);
        window.set_icon_name(Some(APP_ID));
        load_css();

        let header = adw::HeaderBar::new();
        let title = gtk::Label::new(Some("Overlook"));
        title.add_css_class("app-title");
        header.pack_start(&title);

        let tabs_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        tabs_box.add_css_class("tabs");
        tabs_box.set_overflow(gtk::Overflow::Hidden);
        let t_perf = gtk::ToggleButton::with_label("Leistung");
        let t_apps = gtk::ToggleButton::with_label("Apps");
        let t_services = gtk::ToggleButton::with_label("Dienste");
        t_apps.set_group(Some(&t_perf));
        t_services.set_group(Some(&t_perf));
        t_perf.set_active(true);
        tabs_box.append(&t_perf);
        tabs_box.append(&t_apps);
        tabs_box.append(&t_services);
        header.set_title_widget(Some(&tabs_box));
        let tabs = vec![
            (Tab::Performance, t_perf.clone()),
            (Tab::Apps, t_apps.clone()),
            (Tab::Services, t_services.clone()),
        ];

        let search_btn = gtk::ToggleButton::new();
        search_btn.set_icon_name("system-search-symbolic");
        search_btn.add_css_class("icon-button");
        search_btn.set_tooltip_text(Some("Suchen"));

        let menu = gio::Menu::new();
        menu.append(Some("Dienste neu laden"), Some("win.reload-services"));
        menu.append(Some("Über Overlook"), Some("win.about"));
        let menu_btn = gtk::MenuButton::new();
        menu_btn.set_icon_name("open-menu-symbolic");
        menu_btn.add_css_class("icon-button");
        menu_btn.set_menu_model(Some(&menu));
        menu_btn.set_tooltip_text(Some("Menü"));
        header.pack_end(&menu_btn);
        header.pack_end(&search_btn);

        let toast_overlay = adw::ToastOverlay::new();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);

        let perf = PerformanceView::new();
        let o1 = toast_overlay.clone();
        let o2 = toast_overlay.clone();
        let apps = AppsView::new(&window, move |msg| o1.add_toast(adw::Toast::new(&msg)));
        let services = ServicesView::new(move |msg| o2.add_toast(adw::Toast::new(&msg)));

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(120);
        stack.add_named(&perf.root, Some("performance"));
        stack.add_named(&apps.root, Some("apps"));
        stack.add_named(&services.root, Some("services"));
        stack.set_vexpand(true);

        let perf_search = gtk::SearchEntry::new();
        perf_search.set_placeholder_text(Some("Geräte suchen"));
        {
            let perf = Rc::downgrade(&perf);
            perf_search.connect_search_changed(move |e| {
                if let Some(p) = perf.upgrade() {
                    p.set_search(&e.text());
                }
            });
        }

        let search_bar = gtk::SearchBar::new();
        let search_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        search_bar.set_child(Some(&search_slot));
        search_bar.set_key_capture_widget(Some(&window));
        search_bar.connect_entry(&perf_search);

        content.append(&search_bar);
        content.append(&stack);
        toast_overlay.set_child(Some(&content));

        let root_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root_box.append(&header);
        root_box.append(&toast_overlay);
        window.set_content(Some(&root_box));

        for (tab, btn) in &tabs {
            let s = sender.clone();
            let tab = *tab;
            btn.connect_toggled(move |b| {
                if b.is_active() {
                    s.input(Msg::Tab(tab));
                }
            });
        }
        {
            let s = sender.clone();
            search_btn.connect_toggled(move |_| s.input(Msg::ToggleSearch));
        }
        {
            let b = search_btn.clone();
            search_bar.connect_search_mode_enabled_notify(move |sb| {
                if b.is_active() != sb.is_search_mode() {
                    b.set_active(sb.is_search_mode());
                }
            });
        }

        let reload = gio::SimpleAction::new("reload-services", None);
        {
            let s = sender.clone();
            reload.connect_activate(move |_, _| s.input(Msg::ReloadServices));
        }
        window.add_action(&reload);
        let about = gio::SimpleAction::new("about", None);
        {
            let s = sender.clone();
            about.connect_activate(move |_, _| s.input(Msg::About));
        }
        window.add_action(&about);

        {
            let tx = sender.input_sender().clone();
            std::thread::spawn(move || {
                let rx = if actions::use_mock_sampler() {
                    Sampler::spawn_mock(Duration::from_secs(1))
                } else {
                    Sampler::spawn(Duration::from_secs(1))
                };
                while let Ok(snapshot) = rx.recv() {
                    if tx.send(Msg::Snapshot(Box::new(snapshot))).is_err() {
                        break;
                    }
                }
            });
        }

        if opts.screenshot_dir.is_some() {
            let s = sender.clone();
            glib::timeout_add_seconds_local_once(opts.screenshot_after as u32, move || {
                s.input(Msg::Screenshots)
            });
        }

        let app = App {
            opts,
            history: HistoryStore::default(),
            perf,
            apps,
            services,
            stack,
            tabs,
            search_bar,
            search_slot,
            perf_search,
            tab: Tab::Performance,
            ticks: Cell::new(0),
            window: window.clone(),
            shot_started: Cell::new(false),
        };

        app.place_search();

        ComponentParts {
            model: app,
            widgets: (),
        }
    }

    fn update(&mut self, msg: Self::Input, _sender: ComponentSender<Self>) {
        match msg {
            Msg::Snapshot(snapshot) => {
                devices::record(&mut self.history, &snapshot);
                self.perf.update(&snapshot, &self.history);
                self.apps.update(&snapshot.processes);
                self.ticks.set(self.ticks.get() + 1);
            }
            Msg::Tab(tab) => {
                self.tab = tab;
                self.stack.set_visible_child_name(tab.stack_name());
                if tab == Tab::Services {
                    self.services.reload();
                }
                self.place_search();
            }
            Msg::ToggleSearch => {
                let show = !self.search_bar.is_search_mode();
                self.search_bar.set_search_mode(show);
            }
            Msg::About => {
                let about = adw::AboutDialog::builder()
                    .application_name("Overlook")
                    .application_icon(APP_ID)
                    .version(env!("CARGO_PKG_VERSION"))
                    .license_type(gtk::License::Gpl30)
                    .comments("Leistung, Apps und Dienste im Blick.")
                    .build();
                about.present(Some(&self.window));
            }
            Msg::ReloadServices => self.services.reload(),
            Msg::Screenshots => self.screenshots(),
        }
    }
}

impl App {
    fn place_search(&self) {
        while let Some(child) = self.search_slot.first_child() {
            self.search_slot.remove(&child);
        }
        let entry: gtk::Editable = match self.tab {
            Tab::Performance => self.perf_search.clone().upcast(),
            Tab::Apps => self.apps.search.clone().upcast(),
            Tab::Services => self.services.search.clone().upcast(),
        };
        entry.set_hexpand(true);
        self.search_slot.append(&entry);
        self.search_bar.connect_entry(&entry);
    }

    fn screenshots(&self) {
        if self.shot_started.get() {
            return;
        }
        self.shot_started.set(true);
        // Die Detailansicht folgt der Auswahl erst mit dem nächsten Snapshot,
        // daher wird nach dem Umschalten kurz gewartet.
        let window = self.window.clone();
        let dir = self.opts.screenshot_dir.clone().unwrap_or_default();
        let stack = self.stack.clone();
        let perf = self.perf.clone();
        let tabs = self.tabs.clone();
        let steps: Vec<(Tab, &'static str, Option<&'static str>)> = vec![
            (Tab::Performance, "01-leistung-cpu", Some("cpu")),
            (
                Tab::Performance,
                "02-leistung-gpu",
                Some("gpu:0000:03:00.0"),
            ),
            (Tab::Apps, "03-apps", None),
            (Tab::Services, "04-dienste", None),
        ];
        glib::spawn_future_local(async move {
            for (tab, name, device) in steps {
                if let Some((_, btn)) = tabs.iter().find(|(t, _)| *t == tab) {
                    btn.set_active(true);
                }
                stack.set_visible_child_name(tab.stack_name());
                if let Some(d) = device {
                    perf.select(d);
                }
                glib::timeout_future(Duration::from_millis(1600)).await;
                let widget = window.clone().upcast::<gtk::Widget>();
                let paintable = gtk::WidgetPaintable::new(Some(&widget));
                let snapshot = gtk::Snapshot::new();
                paintable.snapshot(
                    &snapshot,
                    f64::from(widget.width()),
                    f64::from(widget.height()),
                );
                let Some(node) = snapshot.to_node() else {
                    continue;
                };
                let Some(renderer) = widget.native().and_then(|n| n.renderer()) else {
                    continue;
                };
                let texture = renderer.render_texture(&node, None);
                let path = dir.join(format!("{name}.png"));
                match texture.save_to_png(&path) {
                    Ok(()) => println!("Screenshot: {}", path.display()),
                    Err(e) => eprintln!("Screenshot {name}: {e}"),
                }
            }
            std::process::exit(0);
        });
    }
}

fn main() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let Some(output) = early_output(args) {
        println!("{output}");
        std::process::exit(0);
    }
    let opts = parse_args();
    // GTK darf die eigenen Optionen nicht sehen.
    let app = RelmApp::new(APP_ID);
    let argv0 = std::env::args_os()
        .next()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    app.with_args(vec![argv0]).run::<App>(opts);
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn version_and_help_arguments() {
        for flag in ["--version", "-V"] {
            assert_eq!(
                early_output(args(&[flag])),
                Some(format!("Overlook {}", env!("CARGO_PKG_VERSION")))
            );
        }
        for flag in ["--help", "-h"] {
            assert_eq!(early_output(args(&[flag])).as_deref(), Some(HELP));
        }
        assert_eq!(early_output(args(&[])), None);
        assert_eq!(early_output(args(&["--screenshot-dir", "--help"])), None);
        assert_eq!(early_output(args(&["--unknown"])), None);
    }

    #[test]
    fn screenshot_arguments() {
        let defaults = parse_args_from(args(&[]));
        assert_eq!(defaults.screenshot_dir, None);
        assert_eq!(defaults.screenshot_after, 62);
        let opts = parse_args_from(args(&[
            "--screenshot-dir",
            "shots",
            "--screenshot-after",
            "3",
            "--unknown",
        ]));
        assert_eq!(opts.screenshot_dir, Some(PathBuf::from("shots")));
        assert_eq!(opts.screenshot_after, 3);
    }
}
