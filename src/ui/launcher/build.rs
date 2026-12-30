//! Widget construction: the window, the entry, the results list and the
//! launcher's chrome (P5.2), gathered into one [`LauncherContext`] and wired
//! part by part (R8.6).

use super::wire;
use super::*;

pub(crate) fn build_ui(
    app: &Application,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
    configure_window: WindowConfigurator,
) -> GuiState {
    // Defer the filesystem index so the window appears immediately instead of
    // waiting on a `$HOME` walk (up to 10k entries). A worker builds it and
    // swaps it in; until then file search simply returns no matches.
    let launcher = Rc::new(RefCell::new(Zeshicast::load_deferred_files()));
    start_file_index(&launcher);
    start_background_services(&launcher);

    let window = build_window(app, configure_window);
    let (ctx, action_bar_buttons) = build_context(window, launcher, hold);
    let retry_storage = storage_retry(&ctx);
    arm_storage_retry(5, Rc::clone(&retry_storage), Rc::clone(&ctx.launcher));
    assemble_layout(&ctx);
    wire::connect(&ctx, &action_bar_buttons);
    connect_announcements(&ctx);

    // Poll the subprocess-heavy network/audio snapshots on a background thread
    // so the per-second UI timers never fork on the main loop.
    crate::services::poll_cache::start();
    watch_keyboard_layout(app);
    hide_on_close(&ctx.window, hold);

    render_results_blocking(&ctx.launcher.borrow(), &ctx.results, &ctx.list, "", None);
    GuiState { ctx, retry_storage }
}

/// Q6.1: the worker loads the stored index (or walks `$HOME` once), then
/// keeps it live with inotify and pushes every new version here.
fn start_file_index(launcher: &Rc<RefCell<Zeshicast>>) {
    let run = launcher.borrow().run_file_index();
    let launcher = Rc::clone(launcher);
    let (pusher, _job) = crate::ui::worker::push_events(
        move |files: std::sync::Arc<Vec<crate::search::files::FileEntry>>| {
            launcher.borrow_mut().set_file_index(files);
        },
    );
    std::thread::Builder::new()
        .name("file-index".to_string())
        .spawn(move || run(Box::new(move |files| pusher.send(files))))
        .expect("spawn the file index thread");
}

/// The clipboard monitor, the watchers and the notification server: all that
/// runs whether or not the palette is shown.
fn start_background_services(launcher: &Rc<RefCell<Zeshicast>>) {
    install_clipboard_monitor(launcher);
    // Q6.3: an encrypted history whose key is gone is not shown as empty
    // without a word; the notification names the way out.
    if let Some(error) = launcher.borrow().storage_error() {
        let title = if launcher.borrow().storage_is_retryable() {
            "Waiting for the keyring"
        } else {
            "Clipboard history is locked"
        };
        crate::services::notifications::push_notification("Zeshicast", title, error, 0);
    }
    install_clipboard_background_watcher(launcher);
    crate::ui::install_audio_watcher();
    crate::ui::install_brightness_watcher();
    crate::services::poll_cache::subscribe_dbus_changes();
    crate::services::poll_cache::set_nvidia_smi(
        launcher
            .borrow()
            .get_preferences()
            .get("gpu_nvidia_smi")
            .is_some_and(|value| value == "true"),
    );
    if launcher.borrow().notifications_history_enabled() {
        // Q6.5: restore the history an earlier run saved, and keep saving.
        let launcher = launcher.borrow();
        crate::services::notifications::enable_persistence(
            &launcher.config_dir,
            !launcher.clipboard_private_mode(),
        );
        drop(launcher);
        super::super::notify_server::install_notification_server();
    }
}

fn build_window(app: &Application, configure_window: WindowConfigurator) -> ApplicationWindow {
    let (default_w, default_h) = calculate_launcher_geometry();
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Zeshicast")
        .default_width(default_w)
        .default_height(default_h)
        .resizable(false)
        .decorated(false)
        .build();
    window.add_css_class("launcher-window");
    configure_window(&window);
    // Timers and pollers follow the window (P3.3): a hidden palette does no
    // per-second work and forks nothing.
    crate::ui::track_window_visibility(&window);
    trace_window_frames(&window);
    window
}

/// Every widget and piece of shared state, before any handler is connected.
/// The footer's buttons come back separately: their handlers need the context.
fn build_context(
    window: ApplicationWindow,
    launcher: Rc<RefCell<Zeshicast>>,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
) -> (LauncherContext, wire::action_bar::ActionBarButtons) {
    let entry = Entry::builder()
        .placeholder_text("Search apps and commands")
        .hexpand(true)
        .build();
    entry.add_css_class("search-input");

    let list = ListBox::new();
    list.add_css_class("results-list");
    list.set_vexpand(true);
    list.set_activate_on_single_click(false);

    let chrome = build_chrome();
    let navigation = crate::ui::NavigationStack::new();
    let search_page = GtkBox::new(Orientation::Vertical, 0);
    search_page.set_vexpand(true);
    search_page.append(&chrome.hint_label);
    let results_scroller = crate::ui::scrollable_list(&list);
    search_page.append(&results_scroller);

    let clipboard_items = Rc::new(RefCell::new(launcher.borrow().list_clipboard_history()));
    let snippet_items = Rc::new(RefCell::new(launcher.borrow().list_snippets()));
    let views = build_views(&window, &launcher, hold, &clipboard_items, &snippet_items);
    add_pages(&navigation, &search_page, &views);

    let (action_bar, result_counter, buttons) = wire::action_bar::build();
    let status_strip = crate::ui::StatusStrip::new();
    apply_status_strip_preferences(&status_strip, &launcher);
    status_strip.set_network_snapshot(&crate::services::network::NetworkSnapshot::default());
    status_strip.set_battery_snapshot(&crate::services::poll_cache::cached_battery_snapshot());
    status_strip.set_audio_snapshot(&crate::services::audio::AudioSnapshot::default());
    status_strip.set_media_snapshot(&crate::services::media::MediaSnapshot::default());

    let ctx = LauncherContext {
        window,
        launcher,
        hold: Rc::clone(hold),
        entry,
        list,
        results: Rc::new(RefCell::new(Results::new())),
        navigation,
        action_bar,
        result_counter,
        status_strip,
        chrome,
        views,
        current_action: Rc::new(RefCell::new(None)),
        action_panel_items: Rc::new(RefCell::new(Vec::new())),
        filtered_action_panel_items: Rc::new(RefCell::new(Vec::new())),
        displayed_action_panel_rows: Rc::new(RefCell::new(Vec::new())),
        clipboard_items,
        snippet_items,
    };
    (ctx, buttons)
}

/// What a screen reader is told because the focus does not show it: the
/// selected result, and the view that opened.
fn connect_announcements(ctx: &LauncherContext) {
    let results = Rc::clone(&ctx.results);
    crate::ui::a11y::announce_results(&ctx.list, &ctx.result_counter, move |row| {
        super::results::action_for_row(&results, row).map(|action| {
            let kind = crate::ui::widgets::kind_label(&action.category).to_string();
            (action.title, kind)
        })
    });
    ctx.navigation.connect_view_changed(|view| {
        crate::ui::a11y::announce(view.back_label(), crate::ui::a11y::Urgency::Polite);
    });
}

/// The mode badge, the back button and the two hint lines.
fn build_chrome() -> LauncherChrome {
    let mode_badge = Label::new(None);
    mode_badge.add_css_class("mode-badge");
    mode_badge.set_visible(false);
    mode_badge.set_valign(gtk::Align::Center);

    // The way back: a chevron and the view's name (direction C).
    let back_label = Label::new(None);
    let back_content = GtkBox::new(Orientation::Horizontal, 6);
    let chevron = gtk::Image::from_icon_name("go-previous-symbolic");
    chevron.set_pixel_size(16);
    back_content.append(&chevron);
    back_content.append(&back_label);
    let back_btn = Button::new();
    back_btn.set_child(Some(&back_content));
    back_btn.add_css_class("nav-back");
    back_btn.set_valign(gtk::Align::Center);
    back_btn.set_visible(false);

    // Q3.1: one tip per opening under the empty search; hidden while typing.
    let hint_label = Label::new(None);
    hint_label.add_css_class("launcher-hint");
    hint_label.set_xalign(0.0);
    hint_label.set_wrap(true);
    hint_label.set_visible(false);

    // R2.14: contextual key hints for the current view, generated from the
    // shortcut table (footer_hints); hidden in Root, where the footer's Open
    // and Actions already say what the keys do. Keycap + label pairs, 16px
    // apart, on the right of the footer.
    let view_hints = GtkBox::new(Orientation::Horizontal, 16);
    view_hints.set_halign(gtk::Align::End);
    view_hints.set_valign(gtk::Align::Center);
    view_hints.set_visible(false);

    // A sub-view's count or state, right-aligned in the otherwise empty
    // header (instead of a second title under the back chip).
    let header_status = Label::new(None);
    header_status.add_css_class("meta-text");
    header_status.set_halign(gtk::Align::End);
    header_status.set_valign(gtk::Align::Center);
    header_status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    header_status.set_visible(false);

    let header_tools = gtk::Stack::new();
    header_tools.set_hhomogeneous(false);
    header_tools.set_vhomogeneous(false);
    header_tools.set_valign(gtk::Align::Center);
    header_tools.add_named(&GtkBox::new(Orientation::Horizontal, 0), Some("none"));
    header_tools.set_visible(false);

    LauncherChrome {
        mode_badge,
        back_btn,
        back_label,
        hint_label,
        view_hints,
        header_status,
        header_tools,
    }
}

/// Every sub-view, filled with what is known before the first poll.
fn build_views(
    window: &ApplicationWindow,
    launcher: &Rc<RefCell<Zeshicast>>,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
    clipboard_items: &Rc<RefCell<Vec<ClipboardSummary>>>,
    snippet_items: &Rc<RefCell<Vec<SnippetSummary>>>,
) -> LauncherViews {
    let extension_view = {
        let launcher = launcher.borrow();
        crate::ui::extension_browser_view(
            &launcher.list_commands(),
            &launcher.extension_details(),
            |key| launcher.is_entry_enabled(key),
        )
    };
    let emoji_view = crate::ui::emoji_picker_view({
        let window = window.clone();
        let launcher = Rc::clone(launcher);
        let hold = Rc::clone(hold);
        move |action| run_action_or_confirm(&window, &launcher, &hold, action)
    });
    LauncherViews {
        action_panel_view: crate::ui::action_panel_view(),
        ai_chat_view: crate::ui::ai_chat_view(),
        audio_view: crate::ui::audio_view(&crate::services::audio::AudioSnapshot::default()),
        clipboard_view: crate::ui::clipboard_history_view(&clipboard_items.borrow()),
        dashboard_view: crate::ui::dashboard_view(
            &crate::services::system_stats::SystemSnapshot::default(),
        ),
        emoji_view,
        extension_view,
        font_view: crate::ui::font_browser_view(),
        media_view: crate::ui::media_view(&crate::services::media::MediaSnapshot::default()),
        network_view: crate::ui::network_view(&crate::services::network::NetworkSnapshot::default()),
        notifications_view: crate::ui::notifications_view(
            &crate::services::notifications::NotificationSnapshot::default(),
        ),
        preferences_view: crate::ui::preferences_view(launcher.borrow().get_preferences()),
        script_output_view: crate::ui::script_output_view(),
        snippet_view: crate::ui::snippet_manager_view(&snippet_items.borrow()),
        system_monitor_view: crate::ui::system_monitor_view(
            &crate::services::system_stats::SystemSnapshot::default(),
            &[],
        ),
        window_grid_view: crate::ui::window_grid_view(),
    }
}

fn add_pages(navigation: &crate::ui::NavigationStack, search_page: &GtkBox, views: &LauncherViews) {
    use crate::ui::LauncherView;
    navigation.add_page(LauncherView::Root, search_page);
    navigation.add_page(LauncherView::Actions, &views.action_panel_view.root);
    navigation.add_page(LauncherView::AiChat, &views.ai_chat_view.root);
    navigation.add_page(LauncherView::Audio, &views.audio_view.root);
    navigation.add_page(LauncherView::Clipboard, &views.clipboard_view.root);
    navigation.add_page(LauncherView::Dashboard, &views.dashboard_view.root);
    navigation.add_page(LauncherView::Emoji, &views.emoji_view.root);
    navigation.add_page(LauncherView::Fonts, &views.font_view.root);
    navigation.add_page(LauncherView::Extensions, &views.extension_view.root);
    navigation.add_page(LauncherView::Media, &views.media_view.root);
    navigation.add_page(LauncherView::Network, &views.network_view.root);
    navigation.add_page(LauncherView::Notifications, &views.notifications_view.root);
    navigation.add_page(LauncherView::Preferences, &views.preferences_view.root);
    navigation.add_page(LauncherView::ScriptOutput, &views.script_output_view.root);
    navigation.add_page(LauncherView::Snippets, &views.snippet_view.root);
    navigation.add_page(LauncherView::SystemMonitor, &views.system_monitor_view.root);
    navigation.add_page(LauncherView::WindowGrid, &views.window_grid_view.root);
}

/// R1.11: a key store that could not answer yet (locked or unreachable
/// keyring) is retried with a growing delay until it answers; the
/// history and snippets then appear without restarting the daemon.
fn storage_retry(ctx: &LauncherContext) -> Rc<dyn Fn() -> bool> {
    let launcher = Rc::clone(&ctx.launcher);
    let clipboard_view = ctx.views.clipboard_view.clone();
    let clipboard_items = Rc::clone(&ctx.clipboard_items);
    let snippet_view = ctx.views.snippet_view.clone();
    let snippet_items = Rc::clone(&ctx.snippet_items);
    let status_strip = ctx.status_strip.clone();
    let results = Rc::clone(&ctx.results);
    let list = ctx.list.clone();
    let entry = ctx.entry.clone();
    Rc::new(move || {
        if !launcher.borrow_mut().retry_storage_if_unavailable() {
            return false;
        }
        refresh_clipboard_view(&launcher, &clipboard_view, &clipboard_items);
        refresh_snippet_view(&launcher, &snippet_view.list, &snippet_items);
        apply_status_strip_preferences(&status_strip, &launcher);
        refresh_results(&launcher, &results, &list, entry.text().as_str(), None);
        true
    })
}

fn arm_storage_retry(
    delay_secs: u32,
    retry: Rc<dyn Fn() -> bool>,
    launcher: Rc<RefCell<Zeshicast>>,
) {
    glib::timeout_add_seconds_local_once(delay_secs, move || {
        if !launcher.borrow().storage_is_retryable() {
            return;
        }
        if retry() {
            return;
        }
        arm_storage_retry(
            (delay_secs * 2).min(60),
            retry.clone(),
            Rc::clone(&launcher),
        );
    });
}

/// Search bar on top, the current view, then one footer: the status strip on
/// the left, the root actions or the view's key hints on the right.
fn assemble_layout(ctx: &LauncherContext) {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.add_css_class("launcher-frame");

    let search_shell = GtkBox::new(Orientation::Horizontal, 8);
    search_shell.add_css_class("search-bar");
    search_shell.set_valign(gtk::Align::Center);
    search_shell.append(&ctx.chrome.back_btn);
    search_shell.append(&ctx.chrome.mode_badge);
    // The magnifier before the query, with the entry (direction C).
    let glyph = crate::ui::widgets::search_glyph(20);
    ctx.entry
        .bind_property("visible", &glyph, "visible")
        .sync_create()
        .build();
    search_shell.append(&glyph);
    search_shell.append(&ctx.entry);
    // The status and the view's controls share the header's right end.
    let header_right = GtkBox::new(Orientation::Horizontal, 16);
    header_right.set_hexpand(true);
    header_right.set_halign(gtk::Align::End);
    header_right.set_valign(gtk::Align::Center);
    ctx.chrome.header_status.set_hexpand(false);
    header_right.append(&ctx.chrome.header_status);
    let tools = &ctx.chrome.header_tools;
    tools.add_named(
        &ctx.views.notifications_view.header_tools,
        Some("notifications"),
    );
    tools.add_named(&ctx.views.clipboard_view.header_tools, Some("clipboard"));
    header_right.append(tools);
    search_shell.append(&header_right);
    // The counter belongs to the root search: its slot shows with the entry,
    // so a render that updates it never puts it in a sub-view's header.
    let counter_slot = GtkBox::new(Orientation::Horizontal, 0);
    counter_slot.append(&ctx.result_counter);
    ctx.entry
        .bind_property("visible", &counter_slot, "visible")
        .sync_create()
        .build();
    search_shell.append(&counter_slot);

    let footer = GtkBox::new(Orientation::Horizontal, 16);
    footer.add_css_class("footer");
    ctx.status_strip.attach_to(&footer);
    let actions = GtkBox::new(Orientation::Horizontal, 0);
    actions.set_hexpand(true);
    actions.set_halign(gtk::Align::End);
    actions.append(&ctx.chrome.view_hints);
    actions.append(&ctx.action_bar);
    footer.append(&actions);

    root.append(&search_shell);
    ctx.navigation.attach_to(&root);
    root.append(&footer);
    ctx.window.set_child(Some(&root));
}

/// Flash a centered pill when the keyboard layout changes (works while the
/// launcher is hidden — it's a separate layer-shell surface). The watcher
/// pushes from niri's event stream straight to the main loop (R4.1).
fn watch_keyboard_layout(app: &Application) {
    let app = app.clone();
    let (pusher, _job) = crate::ui::worker::push_events(move |code: String| {
        crate::ui::osd::show_layout_osd(&app, &code);
    });
    crate::services::compositor::watch_layout_changes(move |code| pusher.send(code));
}

/// Closing the window only hides it while the daemon holds the application.
fn hide_on_close(
    window: &ApplicationWindow,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
) {
    let hold = Rc::clone(hold);
    window.connect_close_request(move |window| {
        if hold.borrow().is_some() {
            window.set_visible(false);
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
}

pub(crate) fn calculate_launcher_geometry() -> (i32, i32) {
    if let Some(display) = gtk::gdk::Display::default() {
        let monitors = display.monitors();
        if let Some(monitor) = monitors
            .item(0)
            .and_then(|m| m.downcast::<gtk::gdk::Monitor>().ok())
        {
            let geometry = monitor.geometry();
            let screen_w = geometry.width();
            let screen_h = geometry.height();
            if screen_w > 0 && screen_h > 0 {
                let w = ((screen_w as f64 * 0.90) as i32).clamp(560, 900);
                let h = ((screen_h as f64 * 0.82) as i32).clamp(480, 760);
                return (w, h);
            }
        }
    }
    (900, 760)
}

/// Q2.1 timing marks: the first frame after start, every "show requested →
/// first frame", and the resident memory each time the palette goes idle.
fn trace_window_frames(window: &ApplicationWindow) {
    let first = std::cell::Cell::new(true);
    window.connect_map(move |window| {
        let is_first = first.replace(false);
        // The tick callback fires when the frame clock starts the next frame,
        // i.e. the first frame of the freshly mapped window.
        window.add_tick_callback(move |_, _| {
            if is_first {
                crate::trace::since_start("first frame");
            }
            crate::trace::end("show");
            glib::ControlFlow::Break
        });
    });
    window.connect_hide(|_| crate::trace::log_rss("while hidden"));
}
