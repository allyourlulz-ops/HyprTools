//! The dashboard window.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use anyhow::Result;

use htlx_core::config::Config;
use htlx_core::{ipc, module, paths, ModuleInfo, MODULES};
use htlx_hypr::{binds, Hypr, Monitor};
use htlx_utils::doctor::{self, Check};
use htlx_utils::fancyzones::{self, ResolvedLayout, ZoneRect};
use crate::fields::{self, Kind};

/// Everything the UI needs to stay in step with the configuration file.
struct State {
    config: Config,
    /// Currently selected module id.
    selected: String,
    /// True while the Setup page is shown instead of a module's settings.
    setup: bool,
    /// Set while the UI is writing widgets, so change handlers do not loop.
    updating: bool,
}

type Shared = Rc<RefCell<State>>;

pub fn run() -> Result<()> {
    let app = adw::Application::builder()
        .application_id("io.github.htlx.settings")
        .build();

    app.connect_activate(|app| {
        if let Err(err) = build(app) {
            eprintln!("htlx-settings: {err:#}");
            app.quit();
        }
    });

    // No command-line arguments: the dashboard takes none.
    app.run();
    Ok(())
}

fn build(app: &adw::Application) -> Result<()> {
    let config = Config::load();
    install_css();
    let state: Shared = Rc::new(RefCell::new(State {
        selected: MODULES
            .iter()
            .find(|module| config.enabled(module.id))
            .or_else(|| MODULES.first())
            .map(|module| module.id.to_string())
            .unwrap_or_default(),
        config,
        setup: false,
        updating: false,
    }));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("HTLX")
        .default_width(1040)
        .default_height(720)
        .build();

    let header = adw::HeaderBar::new();
    let title = adw::WindowTitle::new("HTLX", "HyprToys for Linux");
    title.set_tooltip_text(Some(&format!("Configuration: {}", config_location())));
    header.set_title_widget(Some(&title));

    let keybinds_button = gtk::Button::builder()
        .label("Install keybinds")
        .tooltip_text("Write the Hyprland keybind fragment and source it")
        .build();
    header.pack_end(&keybinds_button);

    let toast_overlay = adw::ToastOverlay::new();

    // ---- left: module list
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search utilities")
        .margin_top(10)
        .margin_bottom(6)
        .margin_start(10)
        .margin_end(10)
        .build();

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    list.add_css_class("navigation-sidebar");

    for info in MODULES {
        list.append(&module_row(&state, info));
    }

    let list_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&list)
        .build();

    let setup_button = gtk::Button::new();
    setup_button.add_css_class("flat");
    setup_button.set_margin_top(6);
    setup_button.set_margin_bottom(10);
    setup_button.set_margin_start(10);
    setup_button.set_margin_end(10);
    let setup_content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let setup_icon = gtk::Image::from_icon_name("preferences-system-symbolic");
    let setup_label = gtk::Label::new(Some("Setup"));
    setup_label.set_xalign(0.0);
    setup_label.set_hexpand(true);
    setup_content.append(&setup_icon);
    setup_content.append(&setup_label);
    setup_button.set_child(Some(&setup_content));

    let left = gtk::Box::new(gtk::Orientation::Vertical, 0);
    left.set_width_request(320);
    left.append(&search);
    left.append(&list_scroller);
    left.append(&setup_button);

    // ---- right: details
    let detail = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let detail_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&detail)
        .build();

    let split = gtk::Paned::new(gtk::Orientation::Horizontal);
    split.set_start_child(Some(&left));
    split.set_end_child(Some(&detail_scroller));
    split.set_position(320);
    split.set_vexpand(true);

    toast_overlay.set_child(Some(&split));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&toast_overlay));
    window.set_content(Some(&toolbar));

    // ---- wiring

    // Select the module that was active before, so the first view is useful.
    {
        let state = state.borrow();
        if let Some((index, _)) = MODULES
            .iter()
            .enumerate()
            .find(|(_, module)| module.id == state.selected)
        {
            if let Some(row) = list.row_at_index(index as i32) {
                list.select_row(Some(&row));
            }
        }
    }

    {
        let state = state.clone();
        let detail = detail.clone();
        let toast_overlay = toast_overlay.clone();
        list.connect_row_selected(move |_, row| {
            let Some(row) = row else {
                return;
            };
            let index = row.index() as usize;
            let Some(info) = MODULES.get(index) else {
                return;
            };
            {
                let mut state = state.borrow_mut();
                state.setup = false;
                state.selected = info.id.to_string();
            }
            rebuild_detail(&state, info, &detail, &toast_overlay);
        });
    }

    {
        let state = state.clone();
        let detail = detail.clone();
        let list = list.clone();
        setup_button.connect_clicked(move |_| {
            state.borrow_mut().setup = true;
            list.unselect_all();
            rebuild_setup(&state, &detail);
        });
    }

    {
        let list = list.clone();
        search.connect_search_changed(move |entry| {
            let needle = entry.text().to_lowercase();
            let mut index = 0i32;
            let mut row = list.row_at_index(0);
            while let Some(current) = row {
                let next = list.row_at_index(index + 1);
                let matches = needle.is_empty()
                    || MODULES
                        .get(index as usize)
                        .map(|module| {
                            module.id.contains(&needle)
                                || module.title.to_lowercase().contains(&needle)
                                || module.summary.to_lowercase().contains(&needle)
                        })
                        .unwrap_or(false);
                current.set_visible(matches);
                index += 1;
                row = next;
            }
        });
    }

    {
        let state = state.clone();
        let toast_overlay = toast_overlay.clone();
        keybinds_button.connect_clicked(move |_| {
            let config = state.borrow().config.clone();
            match binds::install(&config) {
                Ok(report) => {
                    toast(
                        &toast_overlay,
                        &format!(
                            "{} keybind(s) written to {}",
                            report.binds,
                            report.snippet.display()
                        ),
                    );
                }
                Err(err) => toast(&toast_overlay, &format!("Could not install keybinds: {err}")),
            }
        });
    }

    // First paint.
    {
        let state = state.clone();
        let toast_overlay = toast_overlay.clone();
        let id = state.borrow().selected.clone();
        if let Some(info) = module::find(&id) {
            rebuild_detail(&state, info, &detail, &toast_overlay);
        }
    }

    window.present();
    Ok(())
}

fn module_row(state: &Shared, info: &'static ModuleInfo) -> gtk::ListBoxRow {
    let enabled = state.borrow().config.enabled(info.id);

    let row = gtk::ListBoxRow::new();
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.set_margin_start(10);
    content.set_margin_end(10);

    let icon = gtk::Image::from_icon_name(info.icon);
    icon.set_pixel_size(20);
    content.append(&icon);

    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    let name = gtk::Label::new(Some(info.title));
    name.set_xalign(0.0);
    let summary = gtk::Label::new(Some(&short_summary(info)));
    summary.set_xalign(0.0);
    summary.add_css_class("dim-label");
    summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&name);
    text.append(&summary);
    content.append(&text);

    if enabled {
        let dot = gtk::Label::new(Some("●"));
        dot.add_css_class("accent");
        dot.set_tooltip_text(Some("Enabled"));
        content.append(&dot);
    }

    row.set_child(Some(&content));
    row
}

fn short_summary(info: &ModuleInfo) -> String {
    let mut summary = info.summary.to_string();
    if !info.default_shortcut.is_empty() {
        summary.push_str("  ·  ");
        summary.push_str(info.default_shortcut);
    }
    if info.maturity != htlx_core::Maturity::Stable {
        summary.push_str("  ·  ");
        summary.push_str(info.maturity.as_str());
    }
    summary
}

fn rebuild_detail(state: &Shared, info: &'static ModuleInfo, container: &gtk::Box, toasts: &adw::ToastOverlay) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }

    let page = settings_page(state, info, toasts);

    // FancyZones carries a second page for assigning layouts to monitors.
    if info.id == "fancy-zones" {
        let stack = adw::ViewStack::new();
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        stack.set_vexpand(true);
        stack.add_titled(&page, Some("settings"), "Settings");
        stack.add_titled(&monitor_layouts_page(state, toasts), Some("layouts"), "Layouts");

        let switcher = adw::ViewSwitcher::new();
        switcher.set_stack(Some(&stack));
        switcher.set_policy(adw::ViewSwitcherPolicy::Wide);
        switcher.set_halign(gtk::Align::Center);
        switcher.set_margin_top(10);
        switcher.set_margin_bottom(6);

        container.append(&switcher);
        container.append(&stack);
    } else {
        container.append(&page);
    }
}

fn rebuild_setup(state: &Shared, container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    container.append(&setup_page(state));
}

/// The Setup page: what the enabled utilities need, as `htlx doctor` checks it.
fn setup_page(state: &Shared) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_top(18);
    page.set_margin_bottom(18);
    page.set_margin_start(18);
    page.set_margin_end(18);

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let heading = gtk::Label::new(Some("Setup checks"));
    heading.set_xalign(0.0);
    heading.set_hexpand(true);
    heading.add_css_class("title-2");
    header.append(&heading);

    let refresh = gtk::Button::with_label("Refresh");
    refresh.set_valign(gtk::Align::Center);
    header.append(&refresh);
    page.append(&header);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.add_css_class("boxed-list");
    page.append(&list);

    let ready = gtk::Label::new(Some("Everything the enabled utilities need is ready."));
    ready.set_xalign(0.0);
    ready.add_css_class("dim-label");
    page.append(&ready);

    fill_checks(&list, &ready, &state.borrow().config);

    {
        let state = state.clone();
        let list = list.clone();
        let ready = ready.clone();
        refresh.connect_clicked(move |_| {
            let config = state.borrow().config.clone();
            fill_checks(&list, &ready, &config);
        });
    }

    page
}

/// Re-run the checks and show the result; nothing is written anywhere.
fn fill_checks(list: &gtk::ListBox, ready: &gtk::Label, config: &Config) {
    while let Some(row) = list.first_child() {
        list.remove(&row);
    }
    let checks = doctor::checks(config);
    for check in &checks {
        list.append(&check_row(check));
    }
    ready.set_visible(checks.iter().all(Check::passed));
}

fn check_row(check: &Check) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(false);
    row.set_selectable(false);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.set_margin_start(12);
    content.set_margin_end(12);

    let dot = gtk::Label::new(Some("●"));
    dot.set_valign(gtk::Align::Start);
    dot.add_css_class(if check.passed() { "accent" } else { "error" });
    content.append(&dot);

    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let name = gtk::Label::new(Some(&check.name));
    name.set_xalign(0.0);
    name.add_css_class("heading");
    text.append(&name);
    content.append(&text);

    match &check.fix {
        None => {
            let ok = gtk::Label::new(Some("ok"));
            ok.add_css_class("dim-label");
            ok.set_valign(gtk::Align::Center);
            content.append(&ok);
        }
        Some(fix) => {
            let fix_label = gtk::Label::new(Some(fix));
            fix_label.set_xalign(0.0);
            fix_label.set_wrap(true);
            fix_label.add_css_class("dim-label");
            text.append(&fix_label);

            let copy = gtk::Button::with_label("Copy");
            copy.set_valign(gtk::Align::Center);
            // Copy the command the hint names, not the whole sentence.
            let command = first_command(fix).unwrap_or_else(|| fix.clone());
            copy.set_tooltip_text(Some(&command));
            copy.connect_clicked(move |_| {
                if let Some(display) = gtk::gdk::Display::default() {
                    display.clipboard().set_text(&command);
                }
            });
            content.append(&copy);
        }
    }

    row.set_child(Some(&content));
    row
}

fn settings_page(state: &Shared, info: &'static ModuleInfo, toasts: &adw::ToastOverlay) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();

    // ---- header block
    let about = adw::PreferencesGroup::new();
    let heading = adw::ActionRow::builder()
        .title(info.title)
        .subtitle(info.summary)
        .build();
    let badge = gtk::Label::new(Some(info.maturity.as_str()));
    badge.add_css_class("dim-label");
    heading.add_suffix(&badge);
    about.add(&heading);

    let enable = adw::SwitchRow::builder()
        .title("Enabled")
        .subtitle(if info.maturity == htlx_core::Maturity::Stable {
            "Available from its shortcut and from the command line."
        } else {
            "This utility is not finished: read the notes below before relying on it."
        })
        .active(state.borrow().config.enabled(info.id))
        .build();
    {
        let state = state.clone();
        let toasts = toasts.clone();
        let id = info.id;
        enable.connect_active_notify(move |row| {
            let mut state = state.borrow_mut();
            if state.updating {
                return;
            }
            let active = row.is_active();
            state.config.set_enabled(id, active);
            if let Err(err) = persist(&mut state) {
                toast(&toasts, &format!("Could not save: {err}"));
            }
        });
    }
    about.add(&enable);

    if !info.needs.is_empty() {
        let needs = adw::ActionRow::builder()
            .title("Needs")
            .subtitle(info.needs.join(", "))
            .build();
        about.add(&needs);
    }
    if !info.default_shortcut.is_empty() {
        let default_row = adw::ActionRow::builder()
            .title("Default shortcut")
            .subtitle(info.default_shortcut)
            .build();
        about.add(&default_row);
    }
    page.add(&about);

    // ---- shortcut
    let shortcut_group = adw::PreferencesGroup::new();
    shortcut_group.set_title("Shortcut");

    let shortcut_row = adw::ActionRow::builder()
        .title("Keybinding")
        .subtitle("Hyprland notation: MODS, KEY. Leave empty to unbind.")
        .build();
    let shortcut_entry = gtk::Entry::builder()
        .text(state.borrow().config.shortcut(info.id))
        .placeholder_text("SUPER SHIFT, K")
        .valign(gtk::Align::Center)
        .width_chars(18)
        .build();
    shortcut_row.add_suffix(&shortcut_entry);
    shortcut_group.add(&shortcut_row);
    {
        let state = state.clone();
        let toasts = toasts.clone();
        let id = info.id;
        let entry = shortcut_entry.clone();
        shortcut_entry.connect_activate(move |_| {
            let text = entry.text().to_string();
            if !text.trim().is_empty() && binds::parse_shortcut(&text).is_none() {
                toast(&toasts, "That is not a shortcut: use `MODS, KEY`, for example `SUPER SHIFT, K`");
                return;
            }
            let mut state = state.borrow_mut();
            state.config.set_shortcut(id, &text);
            match persist(&mut state) {
                Ok(()) => toast(&toasts, &format!("{id} bound to {text}")),
                Err(err) => toast(&toasts, &format!("Could not save: {err}")),
            }
        });
    }
    page.add(&shortcut_group);

    // ---- options
    let schema = fields::for_module(info.id);
    if !schema.is_empty() {
        let options = adw::PreferencesGroup::new();
        options.set_title("Options");
        for field in schema {
            options.add(&option_row(state, info, field, toasts));
        }
        page.add(&options);
    }

    // ---- actions
    let actions = adw::PreferencesGroup::new();
    actions.set_title("Actions");
    let run_row = adw::ActionRow::builder()
        .title("Open")
        .subtitle(format!("htlx {}", info.action))
        .build();
    let open = gtk::Button::builder()
        .label("Run")
        .valign(gtk::Align::Center)
        .build();
    {
        let action = info.action;
        open.connect_clicked(move |_| {
            let _ = std::process::Command::new(utility_binary())
                .arg(action)
                .spawn();
        });
    }
    run_row.add_suffix(&open);
    actions.add(&run_row);

    let help_row = adw::ActionRow::builder()
        .title("Documentation")
        .subtitle("docs/MODULES.md in the HTLX source")
        .build();
    actions.add(&help_row);
    page.add(&actions);

    page
}

fn option_row(
    state: &Shared,
    info: &'static ModuleInfo,
    field: &fields::Field,
    toasts: &adw::ToastOverlay,
) -> adw::PreferencesRow {
    let module = state.borrow().config.module(info.id);
    let current = fields::current(&module, field);

    match field.kind {
        Kind::Bool { .. } => {
            let row = adw::SwitchRow::builder()
                .title(field.label)
                .subtitle(field.help)
                .active(current == "true")
                .build();
            let state = state.clone();
            let toasts = toasts.clone();
            let key = field.key;
            let id = info.id;
            row.connect_active_notify(move |switch| {
                let mut state = state.borrow_mut();
                if state.updating {
                    return;
                }
                state
                    .config
                    .set_option(id, key, toml::Value::Boolean(switch.is_active()));
                if let Err(err) = persist(&mut state) {
                    toast(&toasts, &format!("Could not save: {err}"));
                }
            });
            row.upcast()
        }
        Kind::Int { .. } | Kind::Float { .. } => {
            let (min, max, is_float) = match field.kind {
                Kind::Float { min, max, .. } => (min, max, true),
                Kind::Int { min, max, .. } => (min as f64, max as f64, false),
                _ => (0.0, 0.0, false),
            };
            let row = adw::ActionRow::builder()
                .title(field.label)
                .subtitle(field.help)
                .build();
            let spin = gtk::SpinButton::with_range(min, max, if is_float { 0.5 } else { 1.0 });
            spin.set_digits(if is_float { 2 } else { 0 });
            spin.set_value(current.parse::<f64>().unwrap_or(min));
            spin.set_valign(gtk::Align::Center);
            row.add_suffix(&spin);

            let state = state.clone();
            let toasts = toasts.clone();
            let key = field.key;
            let id = info.id;
            let kind = field.kind;
            spin.connect_value_changed(move |spin| {
                if !spin.is_sensitive() {
                    return;
                }
                let mut state = state.borrow_mut();
                if state.updating {
                    return;
                }
                let value = spin.value();
                let stored = match kind {
                    Kind::Float { .. } => toml::Value::Float(value),
                    _ => toml::Value::Integer(value.round() as i64),
                };
                state.config.set_option(id, key, stored);
                if let Err(err) = persist(&mut state) {
                    toast(&toasts, &format!("Could not save: {err}"));
                }
            });
            row.upcast()
        }
        Kind::Choice { options, .. } => {
            let row = adw::ActionRow::builder()
                .title(field.label)
                .subtitle(field.help)
                .build();

            // A value the schema does not know — a custom FancyZones layout, for
            // instance — is shown as its own entry rather than silently
            // displaying (and later overwriting) the first option.
            let mut choices: Vec<String> = options.iter().map(|option| option.to_string()).collect();
            if !choices.iter().any(|option| *option == current) {
                choices.insert(0, current.clone());
            }
            let dropdown = {
                let labels: Vec<&str> = choices.iter().map(String::as_str).collect();
                gtk::DropDown::from_strings(&labels)
            };
            let position = choices
                .iter()
                .position(|option| *option == current)
                .unwrap_or(0);
            dropdown.set_selected(position as u32);
            dropdown.set_valign(gtk::Align::Center);
            row.add_suffix(&dropdown);

            let state = state.clone();
            let toasts = toasts.clone();
            let key = field.key;
            let id = info.id;
            dropdown.connect_selected_notify(move |dropdown| {
                let mut state = state.borrow_mut();
                if state.updating {
                    return;
                }
                let Some(choice) = choices.get(dropdown.selected() as usize) else {
                    return;
                };
                state
                    .config
                    .set_option(id, key, toml::Value::String(choice.clone()));
                if let Err(err) = persist(&mut state) {
                    toast(&toasts, &format!("Could not save: {err}"));
                }
            });
            row.upcast()
        }
        Kind::Text { .. } => {
            let row = adw::ActionRow::builder()
                .title(field.label)
                .subtitle(field.help)
                .build();
            let entry = gtk::Entry::builder()
                .text(&current)
                .valign(gtk::Align::Center)
                .width_chars(26)
                .build();
            row.add_suffix(&entry);

            let state = state.clone();
            let toasts = toasts.clone();
            let key = field.key;
            let id = info.id;
            entry.connect_activate(move |entry| {
                let mut state = state.borrow_mut();
                if state.updating {
                    return;
                }
                state.config.set_option(
                    id,
                    key,
                    fields::to_value(
                        &fields::Field {
                            key,
                            label: "",
                            help: "",
                            kind: Kind::Text { default: "" },
                        },
                        &entry.text(),
                    ),
                );
                if let Err(err) = persist(&mut state) {
                    toast(&toasts, &format!("Could not save: {err}"));
                }
            });
            row.upcast()
        }
        Kind::List { .. } => {
            let row = adw::ActionRow::builder()
                .title(field.label)
                .subtitle(format!("{} — {}", field.help, current))
                .build();
            row.upcast()
        }
    }
}

/// Style the per-monitor page's selection bar with the theme's accent.
fn install_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        ".htlx-accent-bar {\n\
             background-color: @accent_bg_color;\n\
             border-radius: 2px;\n\
         }",
    );
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// The layouts the per-monitor page offers: the built-in ones first, then the
/// custom ones the editor saved.
fn layout_choices(config: &Config) -> Vec<ResolvedLayout> {
    let mut choices: Vec<ResolvedLayout> = fancyzones::LAYOUTS
        .iter()
        .map(ResolvedLayout::from_builtin)
        .collect();
    choices.extend(fancyzones::custom_layouts(config));
    choices
}

/// The dim second line of a monitor row: its resolution and the layout it uses.
fn monitor_detail(config: &Config, monitor: &Monitor) -> String {
    let layout = fancyzones::active_layout(config, Some(&monitor.name));
    format!("{} × {}  ·  {}", monitor.width, monitor.height, layout.id)
}

/// The monitors Hyprland is driving right now; disabled outputs are left out.
fn active_monitors() -> Vec<Monitor> {
    let Ok(hypr) = Hypr::connect() else {
        return Vec::new();
    };
    hypr.monitors()
        .map(|monitors| {
            monitors
                .into_iter()
                .filter(|monitor| !monitor.disabled)
                .collect()
        })
        .unwrap_or_default()
}

/// Store `layout` as the layout for `monitor` only, leaving the module default
/// and every other monitor's choice as they are.
fn set_monitor_layout(config: &mut Config, monitor: &str, layout: &str) {
    let mut layouts = config
        .module("fancy-zones")
        .options
        .get("layouts")
        .and_then(|value| value.as_table())
        .cloned()
        .unwrap_or_default();
    layouts.insert(monitor.to_string(), toml::Value::String(layout.to_string()));
    config.set_option("fancy-zones", "layouts", toml::Value::Table(layouts));
}

/// A 16:9 frame that fits inside `width × height`, centred with a small margin.
fn preview_frame(width: f64, height: f64) -> (f64, f64, f64, f64) {
    let margin = 8.0;
    let max_w = (width - margin * 2.0).max(1.0);
    let max_h = (height - margin * 2.0).max(1.0);
    let (w, h) = if max_w * 9.0 <= max_h * 16.0 {
        (max_w, max_w * 9.0 / 16.0)
    } else {
        (max_h * 16.0 / 9.0, max_h)
    };
    ((width - w) / 2.0, (height - h) / 2.0, w, h)
}

/// Where each zone goes inside a preview frame, inset so neighbouring outlines
/// do not merge into one line.
fn preview_boxes(zones: &[ZoneRect], frame: (f64, f64, f64, f64)) -> Vec<(f64, f64, f64, f64)> {
    let (fx, fy, fw, fh) = frame;
    let inset = 3.0;
    zones
        .iter()
        .map(|zone| {
            (
                fx + zone.x * fw + inset,
                fy + zone.y * fh + inset,
                (zone.w * fw - inset * 2.0).max(1.0),
                (zone.h * fh - inset * 2.0).max(1.0),
            )
        })
        .collect()
}

/// Point the preview panel at one layout.
fn show_layout(
    name: &gtk::Label,
    zones: &Rc<RefCell<Vec<ZoneRect>>>,
    preview: &gtk::DrawingArea,
    layout: &ResolvedLayout,
) {
    name.set_text(&layout.name);
    *zones.borrow_mut() = layout.zones.clone();
    preview.queue_draw();
}

/// One row in the per-monitor list: its icon, bold name and the dim line with
/// its resolution and current layout. The returned bar is the selection accent.
fn monitor_row(config: &Config, monitor: &Monitor) -> (gtk::ListBoxRow, gtk::Box, gtk::Label) {
    let row = gtk::ListBoxRow::new();
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);

    let bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bar.set_width_request(3);
    bar.add_css_class("htlx-accent-bar");
    bar.set_opacity(0.0);
    content.append(&bar);

    let inner = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    inner.set_margin_top(8);
    inner.set_margin_bottom(8);
    inner.set_margin_start(8);
    inner.set_margin_end(12);
    inner.set_hexpand(true);

    let icon = gtk::Image::from_icon_name("video-display-symbolic");
    icon.set_pixel_size(20);
    inner.append(&icon);

    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    let name = gtk::Label::new(Some(&monitor.name));
    name.set_xalign(0.0);
    name.add_css_class("heading");
    let detail = gtk::Label::new(Some(&monitor_detail(config, monitor)));
    detail.set_xalign(0.0);
    detail.add_css_class("dim-label");
    text.append(&name);
    text.append(&detail);
    inner.append(&text);

    content.append(&inner);
    row.set_child(Some(&content));
    (row, bar, detail)
}

/// The FancyZones page for assigning a layout to each monitor.
fn monitor_layouts_page(state: &Shared, toasts: &adw::ToastOverlay) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.set_margin_top(12);
    page.set_margin_bottom(12);
    page.set_margin_start(12);
    page.set_margin_end(12);

    let columns = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    columns.set_vexpand(true);

    let left = gtk::Box::new(gtk::Orientation::Vertical, 8);
    left.set_width_request(260);
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    list.add_css_class("boxed-list");

    let monitors = active_monitors();
    let config = state.borrow().config.clone();
    let mut bars: Vec<gtk::Box> = Vec::new();
    let mut details: Vec<gtk::Label> = Vec::new();
    for monitor in &monitors {
        let (row, bar, detail) = monitor_row(&config, monitor);
        list.append(&row);
        bars.push(bar);
        details.push(detail);
    }
    list.set_visible(!monitors.is_empty());
    left.append(&list);
    columns.append(&left);

    let right = gtk::Box::new(gtk::Orientation::Vertical, 12);
    right.set_hexpand(true);
    right.set_vexpand(true);
    columns.append(&right);

    if monitors.is_empty() {
        let empty = gtk::Label::new(Some("No monitors found"));
        empty.add_css_class("dim-label");
        empty.set_halign(gtk::Align::Center);
        empty.set_valign(gtk::Align::Center);
        empty.set_hexpand(true);
        empty.set_vexpand(true);
        right.append(&empty);
        page.append(&columns);
        return page;
    }

    let choices = layout_choices(&config);
    let monitors = Rc::new(monitors);
    let bars = Rc::new(bars);
    let details = Rc::new(details);

    let layout_name = gtk::Label::new(None);
    layout_name.set_xalign(0.0);
    layout_name.add_css_class("title-2");
    right.append(&layout_name);

    let zones: Rc<RefCell<Vec<ZoneRect>>> = Rc::new(RefCell::new(Vec::new()));
    let preview = gtk::DrawingArea::new();
    preview.set_content_height(200);
    preview.set_hexpand(true);
    {
        let zones = zones.clone();
        preview.set_draw_func(move |_, cr, width, height| {
            let frame = preview_frame(width as f64, height as f64);
            cr.set_source_rgba(0.5, 0.5, 0.5, 0.28);
            cr.rectangle(frame.0, frame.1, frame.2, frame.3);
            cr.fill().ok();

            cr.set_source_rgba(0.21, 0.52, 0.89, 1.0);
            cr.set_line_width(2.0);
            for (x, y, w, h) in preview_boxes(&zones.borrow(), frame) {
                cr.rectangle(x, y, w, h);
                cr.stroke().ok();
            }
        });
    }
    right.append(&preview);

    let labels: Vec<&str> = choices.iter().map(|layout| layout.name.as_str()).collect();
    let dropdown = gtk::DropDown::from_strings(&labels);
    dropdown.set_halign(gtk::Align::Start);
    right.append(&dropdown);

    let apply = gtk::Button::builder()
        .label("Apply")
        .halign(gtk::Align::Start)
        .build();
    apply.add_css_class("suggested-action");
    right.append(&apply);

    // Choosing a layout previews it before anything is written.
    {
        let choices = choices.clone();
        let layout_name = layout_name.clone();
        let zones = zones.clone();
        let preview = preview.clone();
        dropdown.connect_selected_notify(move |dropdown| {
            if let Some(choice) = choices.get(dropdown.selected() as usize) {
                show_layout(&layout_name, &zones, &preview, choice);
            }
        });
    }

    // Selecting a monitor marks its row and shows the layout it uses.
    {
        let state = state.clone();
        let monitors = monitors.clone();
        let bars = bars.clone();
        let choices = choices.clone();
        let dropdown = dropdown.clone();
        let layout_name = layout_name.clone();
        let zones = zones.clone();
        let preview = preview.clone();
        list.connect_row_selected(move |_, row| {
            for (index, bar) in bars.iter().enumerate() {
                let selected = row.map(|row| row.index() as usize) == Some(index);
                bar.set_opacity(if selected { 1.0 } else { 0.0 });
            }
            let Some(row) = row else {
                return;
            };
            let index = row.index() as usize;
            let Some(monitor) = monitors.get(index) else {
                return;
            };
            let layout = fancyzones::active_layout(&state.borrow().config, Some(&monitor.name));
            let position = choices
                .iter()
                .position(|choice| choice.id == layout.id)
                .unwrap_or(0);
            dropdown.set_selected(position as u32);
            if let Some(choice) = choices.get(position) {
                show_layout(&layout_name, &zones, &preview, choice);
            }
        });
    }

    // Apply stores the chosen layout for that monitor only, then rewrites the keybinds.
    {
        let state = state.clone();
        let toasts = toasts.clone();
        let monitors = monitors.clone();
        let details = details.clone();
        let choices = choices.clone();
        let list = list.clone();
        let dropdown = dropdown.clone();
        apply.connect_clicked(move |_| {
            let Some(row) = list.selected_row() else {
                return;
            };
            let index = row.index() as usize;
            let Some(monitor) = monitors.get(index) else {
                return;
            };
            let Some(choice) = choices.get(dropdown.selected() as usize) else {
                return;
            };
            {
                let mut state = state.borrow_mut();
                set_monitor_layout(&mut state.config, &monitor.name, &choice.id);
                if let Err(err) = persist(&mut state) {
                    toast(&toasts, &format!("Could not save: {err}"));
                    return;
                }
                if let Some(detail) = details.get(index) {
                    detail.set_text(&monitor_detail(&state.config, monitor));
                }
            }
            toast(&toasts, &format!("{} now uses {}", monitor.name, choice.id));
        });
    }

    if let Some(first) = list.row_at_index(0) {
        list.select_row(Some(&first));
    }

    page.append(&columns);
    page
}

/// Save the configuration, tell the daemon, and refresh the keybinds.
fn persist(state: &mut State) -> Result<()> {
    state.config.save()?;
    if let Some(mut client) = daemon() {
        let _ = client.call("reload", serde_json::Value::Null);
    }
    // A shortcut or an enabled flag changes the generated fragment.
    if let Err(err) = binds::install(&state.config) {
        eprintln!("htlx-settings: keybinds not updated: {err}");
    }
    Ok(())
}

fn daemon() -> Option<ipc::Client> {
    if !ipc::is_running() {
        return None;
    }
    ipc::Client::connect().ok()
}

fn utility_binary() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .map(|path| path.with_file_name("htlx"))
        .filter(|path| path.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("htlx"))
}

/// The first `backticked` command in a hint.
fn first_command(text: &str) -> Option<String> {
    let start = text.find('`')? + 1;
    let end = text[start..].find('`')? + start;
    Some(text[start..end].to_string()).filter(|command| !command.is_empty())
}

/// Human-readable configuration location, for the header tooltip.
pub fn config_location() -> String {
    paths::config_file().display().to_string()
}

fn toast(overlay: &adw::ToastOverlay, message: &str) {
    overlay.add_toast(adw::Toast::new(message));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_takes_the_first_command_in_a_hint() {
        assert_eq!(
            first_command("not running — start it with `htlx daemon start` (or `x`)").as_deref(),
            Some("htlx daemon start")
        );
        assert_eq!(first_command("no command here"), None);
    }

    #[test]
    fn summaries_mention_shortcut_and_maturity() {
        let info = module::find("zoomit").unwrap();
        let summary = short_summary(info);
        assert!(summary.contains("SUPER SHIFT, D"), "{summary}");
        assert!(summary.contains("beta"), "{summary}");
    }

    #[test]
    fn stable_modules_do_not_advertise_a_maturity_label() {
        let info = module::find("run").unwrap();
        assert!(!short_summary(info).contains("stable"));
    }

    #[test]
    fn config_location_points_at_the_config_file() {
        assert!(config_location().ends_with("config.toml"));
    }

    #[test]
    fn layout_choices_list_built_ins_then_customs() {
        let config = Config::default();
        let choices = layout_choices(&config);
        assert_eq!(choices.len(), fancyzones::LAYOUTS.len());
        assert_eq!(choices[0].id, fancyzones::LAYOUTS[0].id);
        assert_eq!(choices[0].name, fancyzones::LAYOUTS[0].name);

        let mut config = Config::default();
        let custom: toml::Table = toml::from_str(
            r#"
            work = { name = "Work", zones = [
                { x = 0.0, y = 0.0, w = 0.5, h = 1.0 },
                { x = 0.5, y = 0.0, w = 0.5, h = 1.0 },
            ] }
            "#,
        )
        .unwrap();
        config.set_option("fancy-zones", "custom", toml::Value::Table(custom));
        let choices = layout_choices(&config);
        assert_eq!(choices.len(), fancyzones::LAYOUTS.len() + 1);
        let last = choices.last().unwrap();
        assert_eq!(last.id, "work");
        assert_eq!(last.name, "Work");
        assert_eq!(last.zone_count(), 2);
    }

    fn monitor(name: &str) -> Monitor {
        Monitor {
            name: name.to_string(),
            width: 2880,
            height: 1800,
            ..Monitor::default()
        }
    }

    #[test]
    fn monitor_detail_names_resolution_and_layout() {
        let config = Config::default();
        let detail = monitor_detail(&config, &monitor("eDP-1"));
        assert!(detail.contains("2880 × 1800"), "{detail}");
        assert!(detail.contains("columns-2"), "{detail}");
    }

    #[test]
    fn applying_a_layout_only_changes_that_monitor() {
        let mut config = Config::default();
        set_monitor_layout(&mut config, "eDP-1", "columns-3");
        set_monitor_layout(&mut config, "HDMI-A-1", "grid-2x2");

        assert_eq!(
            fancyzones::active_layout(&config, Some("eDP-1")).id,
            "columns-3"
        );
        assert_eq!(
            fancyzones::active_layout(&config, Some("HDMI-A-1")).id,
            "grid-2x2"
        );
        // Another monitor keeps the module default…
        assert_eq!(
            fancyzones::active_layout(&config, Some("DP-1")).id,
            "columns-2"
        );
        // …and so does the default itself.
        assert_eq!(config.module("fancy-zones").str_or("layout", ""), "");
        assert!(monitor_detail(&config, &monitor("eDP-1")).contains("columns-3"));
    }

    #[test]
    fn applying_keeps_the_other_monitors_in_the_table() {
        let mut config = Config::default();
        set_monitor_layout(&mut config, "eDP-1", "columns-3");
        set_monitor_layout(&mut config, "HDMI-A-1", "grid-2x2");
        let layouts = config
            .module("fancy-zones")
            .options
            .get("layouts")
            .and_then(|value| value.as_table())
            .cloned()
            .unwrap();
        assert_eq!(layouts.get("eDP-1").and_then(|v| v.as_str()), Some("columns-3"));
        assert_eq!(layouts.get("HDMI-A-1").and_then(|v| v.as_str()), Some("grid-2x2"));
        assert_eq!(layouts.len(), 2);
    }

    #[test]
    fn preview_fits_a_16_by_9_frame() {
        let (x, y, w, h) = preview_frame(320.0, 200.0);
        assert!((w / h - 16.0 / 9.0).abs() < 0.001, "{w}x{h}");
        assert!((x + w / 2.0 - 160.0).abs() < 0.001, "not centred: {x}");
        assert!((y + h / 2.0 - 100.0).abs() < 0.001, "not centred: {y}");

        let tall = preview_frame(100.0, 400.0);
        assert!((tall.2 / tall.3 - 16.0 / 9.0).abs() < 0.001, "{tall:?}");
    }

    #[test]
    fn preview_boxes_follow_the_zone_fractions() {
        let zones = [
            ZoneRect::new(0.0, 0.0, 0.5, 1.0),
            ZoneRect::new(0.5, 0.0, 0.5, 1.0),
        ];
        let boxes = preview_boxes(&zones, (0.0, 0.0, 320.0, 180.0));
        assert_eq!(boxes.len(), 2);
        assert!((boxes[0].0 - 3.0).abs() < 0.001, "{:?}", boxes[0]);
        assert!((boxes[0].1 - 3.0).abs() < 0.001, "{:?}", boxes[0]);
        assert!((boxes[0].2 - 154.0).abs() < 0.001, "{:?}", boxes[0]);
        assert!((boxes[0].3 - 174.0).abs() < 0.001, "{:?}", boxes[0]);
        assert!((boxes[1].0 - 163.0).abs() < 0.001, "{:?}", boxes[1]);
        assert!((boxes[1].2 - 154.0).abs() < 0.001, "{:?}", boxes[1]);
    }
}
