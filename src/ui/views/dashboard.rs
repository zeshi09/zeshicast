use super::metric_graph::{MetricGraph, metric_graph, push_metric_graph};
use super::system_monitor::load_fraction;
use crate::services::audio::AudioSnapshot;
use crate::services::battery::BatterySnapshot;
use crate::services::media::MediaSnapshot;
use crate::services::network::NetworkSnapshot;
use crate::services::notifications::NotificationSnapshot;
use crate::services::system_stats::SystemSnapshot;
use chrono::Local;
use gtk::glib;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Grid, Label, Orientation, ProgressBar};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone)]
pub struct DashboardView {
    pub root: GtkBox,
    pub clock: Label,
    pub date: Label,
    pub uptime: StatChip,
    pub battery: StatChip,
    /// The power profile; a click switches to the next one.
    pub power_profile: Button,
    /// The power profile's value, beside its fixed "Power" key.
    pub power_profile_value: Label,
    /// What [`power_profile`](Self::power_profile) switches to.
    pub next_power_profile: Rc<RefCell<Option<String>>>,
    pub processes: StatChip,
    pub workspace: StatChip,
    pub load: Label,
    pub load_sub: Label,
    /// "8 cores", at the end of the CPU card's heading.
    pub load_detail: Label,
    pub memory: Label,
    pub memory_sub: Label,
    /// "of 62.7 GiB".
    pub memory_detail: Label,
    pub disk: Label,
    pub disk_sub: Label,
    /// "255 of 468 GiB".
    pub disk_detail: Label,
    pub thermal: Label,
    pub network: Label,
    pub network_sub: Label,
    /// The address, right-aligned on the sub line.
    pub network_detail: Label,
    /// The card's glyph, swapped for the link type (Ethernet or Wi-Fi).
    pub network_icon: gtk::Image,
    pub audio: Label,
    pub audio_sub: Label,
    pub audio_detail: Label,
    pub media: Label,
    pub media_sub: Label,
    pub media_detail: Label,
    /// The media card's glyph, hidden while the track's cover is shown.
    pub media_icon: gtk::Image,
    /// The track's cover on the media card's tile.
    pub media_art: gtk::Image,
    /// The cover's URL, so an unchanged one is not loaded again.
    media_art_url: std::rc::Rc<std::cell::RefCell<Option<String>>>,
    pub notifications: Label,
    pub load_bar: ProgressBar,
    pub memory_bar: ProgressBar,
    pub disk_bar: ProgressBar,
    pub thermal_bar: ProgressBar,
    pub load_graph: MetricGraph,
    pub memory_graph: MetricGraph,
    pub disk_graph: MetricGraph,
    pub open_audio: Button,
    pub open_network: Button,
    pub open_media: Button,
    pub open_ai: Button,
    pub open_system: Button,
    pub open_notifications: Button,
    pub toggle_wifi: Button,
    pub toggle_bluetooth: Button,
    pub toggle_dnd: Button,
    pub toggle_mute: Button,
    pub lock: Button,
    pub suspend: Button,
    /// R2.10: arrow-key navigation over cards and switchable stat chips.
    pub nav: Rc<RefCell<DashboardNav>>,
}

/// One tile the dashboard arrow keys can land on: a metric/control card or a
/// visible stat chip. Row and column place it in the 2-D grid.
pub struct DashboardTarget {
    widget: gtk::Widget,
    selected_class: &'static str,
    row: usize,
    col: usize,
    activate: Rc<dyn Fn()>,
}

/// R2.10 nav model: the targets and the one currently highlighted.
#[derive(Default)]
pub struct DashboardNav {
    targets: Vec<DashboardTarget>,
    selected: usize,
}

impl DashboardNav {
    fn active_indices(&self) -> Vec<usize> {
        (0..self.targets.len())
            .filter(|&index| self.targets[index].widget.is_visible())
            .collect()
    }
}

/// A stat chip: a quiet key and a primary value as two labels, so the key
/// takes the theme's tertiary tone instead of an inline Pango alpha.
#[derive(Clone)]
pub struct StatChip {
    root: GtkBox,
    value: Label,
}

impl StatChip {
    fn new(key: &str) -> Self {
        let (root, value) = stat_chip_content(key);
        root.add_css_class("stat-chip");
        root.set_valign(gtk::Align::Center);
        Self { root, value }
    }

    pub fn set(&self, value: &str) {
        self.value.set_text(value);
    }

    pub fn set_visible(&self, visible: bool) {
        self.root.set_visible(visible);
    }

    fn append_to(&self, row: &GtkBox) {
        row.append(&self.root);
    }
}

/// The key and value labels a chip holds (also the power-profile button's
/// child): the quiet key above the value (direction C).
fn stat_chip_content(key: &str) -> (GtkBox, Label) {
    let root = GtkBox::new(Orientation::Vertical, 2);
    let key = Label::new(Some(key));
    key.add_css_class("metric-label");
    key.set_xalign(0.0);
    let value = Label::new(None);
    value.add_css_class("stat-chip-value");
    value.set_xalign(0.0);
    root.append(&key);
    root.append(&value);
    (root, value)
}

/// The card glyph for the link the network card describes: a plug for a wired
/// link, the Wi-Fi arcs for a wireless one, and an offline glyph without one.
pub(crate) fn network_card_icon(link: Option<bool>) -> &'static str {
    match link {
        Some(true) => "network-wireless-symbolic",
        Some(false) => "network-wired-symbolic",
        None => "network-offline-symbolic",
    }
}

pub fn dashboard_view(snapshot: &SystemSnapshot) -> DashboardView {
    // Scrollable outer wrapper
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .build();

    let root = GtkBox::new(Orientation::Vertical, 0);
    root.add_css_class("dashboard-view");
    root.set_vexpand(true);
    scroll.set_child(Some(&root));

    // ── Clock & date on the left, the stat chips on the right ────────────────
    let top = GtkBox::new(Orientation::Horizontal, 12);
    top.set_margin_bottom(32);
    let clock_block = GtkBox::new(Orientation::Vertical, 2);
    clock_block.set_hexpand(true);

    let clock = Label::new(None);
    clock.add_css_class("dashboard-clock");
    clock.set_xalign(0.0);

    let date = Label::new(None);
    date.add_css_class("dashboard-date");
    date.set_xalign(0.0);

    clock_block.append(&clock);
    clock_block.append(&date);
    top.append(&clock_block);
    root.append(&top);

    // The clock; the colon stays put (a blinking one was decoration). The
    // 1 s tick lives only while the dashboard is mapped on screen (R4.7):
    // a hidden palette or another view must not wake the main loop.
    let clock_tick = clock_ticker(&clock, &date);
    clock_tick();

    // ── Stat chips row ───────────────────────────────────────────────────────
    let stats_row = GtkBox::new(Orientation::Horizontal, 8);
    stats_row.set_valign(gtk::Align::End);
    stats_row.set_halign(gtk::Align::End);

    let uptime = StatChip::new("Uptime");
    let battery = StatChip::new("Battery");
    battery.set_visible(false);
    let (power_profile, power_profile_value) = power_profile_chip();
    let processes = StatChip::new("Processes");
    let workspace = StatChip::new("Workspace");
    workspace.set_visible(false);
    uptime.append_to(&stats_row);
    battery.append_to(&stats_row);
    stats_row.append(&power_profile);
    processes.append_to(&stats_row);
    workspace.append_to(&stats_row);
    top.append(&stats_row);

    // ── Four metric cards in one row ─────────────────────────────────────────
    let (load_card, load, load_sub, load_bar, load_detail) = dashboard_metric_card("CPU");
    let (memory_card, memory, memory_sub, memory_bar, memory_detail) =
        dashboard_metric_card("Memory");
    let (disk_card, disk, disk_sub, disk_bar, disk_detail) = dashboard_metric_card("Disk");

    let (thermal_card, thermal, thermal_unit, thermal_bar, thermal_detail) =
        dashboard_metric_card("Temperature");
    thermal_unit.set_text("°C");
    thermal_detail.set_text("CPU");

    // CPU and memory draw their history (the CPU's in the accent when the card
    // is focused); disk and temperature are levels, so they keep the bar.
    let load_graph = metric_graph();
    let memory_graph = metric_graph();
    let disk_graph = metric_graph();
    for (card, bar, graph) in [
        (&load_card, &load_bar, &load_graph),
        (&memory_card, &memory_bar, &memory_graph),
    ] {
        bar.set_visible(false);
        graph.area.set_size_request(-1, 48);
        card.append(&graph.area);
        card.add_css_class("graph-card");
    }

    root.append(&metric_grid([
        &load_card,
        &memory_card,
        &disk_card,
        &thermal_card,
    ]));

    // ── 3-column control cards ───────────────────────────────────────────────
    let control_row = GtkBox::new(Orientation::Horizontal, 12);
    control_row.set_vexpand(false);
    control_row.set_hexpand(true);
    // Equal-width cards however long each card's text is.
    control_row.set_homogeneous(true);

    let (network_card, network, network_row, network_icon) =
        dashboard_control_card("Network", network_card_icon(None));
    let (audio_card, audio, audio_row, _) =
        dashboard_control_card("Audio", "audio-volume-high-symbolic");
    let (media_card, media, media_row, media_icon) =
        dashboard_control_card("Media", "media-playback-start-symbolic");
    // Direction C: the track's cover fills the tile when the player has one.
    let media_art = gtk::Image::new();
    media_art.set_pixel_size(36);
    media_art.set_visible(false);
    if let Some(tile) = media_icon.parent().and_downcast::<GtkBox>() {
        tile.set_overflow(gtk::Overflow::Hidden);
        tile.append(&media_art);
    }
    // Keep notifications_card for struct compat (hidden)
    let (notifications_card, notifications, notify_row, _) =
        dashboard_control_card("Notifications", "preferences-system-notifications-symbolic");
    notifications_card.set_visible(false);

    // Each card shows only a muted sub-line under the value (mockup style).
    // The action buttons are kept (hidden) for keyboard/IPC use and are
    // triggered by clicking anywhere on the card.
    let (network_sub, network_detail) = card_sub_pair(&network_row);

    let open_network = hidden_dashboard_button("Open");
    let toggle_wifi = hidden_dashboard_button("Wi-Fi");
    network_row.append(&open_network);
    network_row.append(&toggle_wifi);

    let (audio_sub, audio_detail) = card_sub_pair(&audio_row);

    let open_audio = hidden_dashboard_button("Mixer");
    let toggle_mute = hidden_dashboard_button("Mute");
    audio_row.append(&open_audio);
    audio_row.append(&toggle_mute);

    let (media_sub, media_detail) = card_sub_pair(&media_row);

    let open_media = hidden_dashboard_button("Open");
    media_row.append(&open_media);

    let open_notifications = dashboard_button("Notify");
    let toggle_dnd = dashboard_button("Do not disturb");
    notify_row.append(&open_notifications);
    notify_row.append(&toggle_dnd);

    // Quick action buttons — kept for IPC/keyboard bindings but not shown in UI
    let open_ai = hidden_dashboard_button("AI chat");
    let open_system = hidden_dashboard_button("System monitor");
    let lock = hidden_dashboard_button("Lock");
    let suspend = hidden_dashboard_button("Suspend");
    let toggle_bluetooth = hidden_dashboard_button("Bluetooth");

    // R2.10: 2-D arrow navigation over the chips and cards.
    let nav = dashboard_nav(
        &power_profile,
        [&load_card, &memory_card, &disk_card, &thermal_card],
        &open_system,
        [
            (&network_card, &open_network),
            (&audio_card, &open_audio),
            (&media_card, &open_media),
        ],
    );

    control_row.append(&network_card);
    control_row.append(&audio_card);
    control_row.append(&media_card);
    root.append(&control_row);

    // Use scroll as the actual root widget — but the struct expects a GtkBox.
    // Wrap scroll in an outer box.
    let outer = GtkBox::new(Orientation::Vertical, 0);
    outer.set_vexpand(true);
    outer.append(&scroll);

    tick_clock_while_mapped(&outer, clock_tick);

    let view = DashboardView {
        root: outer,
        clock,
        date,
        uptime,
        battery,
        power_profile,
        power_profile_value,
        next_power_profile: Rc::new(RefCell::new(None)),
        processes,
        workspace,
        load,
        load_sub,
        load_detail,
        memory,
        memory_sub,
        memory_detail,
        disk,
        disk_sub,
        disk_detail,
        thermal,
        network,
        network_sub,
        network_detail,
        network_icon,
        audio,
        audio_sub,
        audio_detail,
        media,
        media_sub,
        media_detail,
        media_icon,
        media_art,
        media_art_url: std::rc::Rc::new(std::cell::RefCell::new(None)),
        notifications,
        load_bar,
        memory_bar,
        disk_bar,
        thermal_bar,
        load_graph,
        memory_graph,
        disk_graph,
        open_audio,
        open_network,
        open_media,
        open_ai,
        open_system,
        open_notifications,
        toggle_wifi,
        toggle_bluetooth,
        toggle_dnd,
        toggle_mute,
        lock,
        suspend,
        nav,
    };
    paint_initial_dashboard(&view, snapshot);
    view
}

/// What the dashboard shows before the first poll answers.
fn paint_initial_dashboard(view: &DashboardView, snapshot: &SystemSnapshot) {
    set_dashboard_snapshot(view, snapshot);
    set_dashboard_network_snapshot(view, &NetworkSnapshot::default());
    set_dashboard_battery_snapshot(
        view,
        &crate::services::poll_cache::cached_battery_snapshot(),
    );
    set_dashboard_audio_snapshot(view, &AudioSnapshot::default());
    set_dashboard_media_snapshot(view, &MediaSnapshot::default());
    set_dashboard_notification_snapshot(view, &NotificationSnapshot::default());
    reset_dashboard_focus(view);
}

/// Sets the big clock and the date to now.
fn clock_ticker(clock: &Label, date: &Label) -> Rc<dyn Fn()> {
    let clock_c = clock.clone();
    let date_c = date.clone();
    Rc::new(move || {
        let now = Local::now();
        clock_c.set_markup(&format!(
            "{}<span alpha='65%'>:</span>{}",
            now.format("%H"),
            now.format("%M")
        ));
        date_c.set_text(&now.format("%A, %B %-d").to_string());
    })
}

/// The 1 s clock tick lives only while `outer` is mapped (R4.7).
fn tick_clock_while_mapped(outer: &GtkBox, clock_tick: Rc<dyn Fn()>) {
    let timer: Rc<Cell<Option<glib::SourceId>>> = Rc::new(Cell::new(None));
    outer.connect_map({
        let clock_tick = Rc::clone(&clock_tick);
        let timer = Rc::clone(&timer);
        move |_| {
            clock_tick();
            // Already ticking: keep that timer (taking it out and dropping
            // the id would leave it running with nothing able to stop it).
            if let Some(id) = timer.take() {
                timer.set(Some(id));
                return;
            }
            let clock_tick = Rc::clone(&clock_tick);
            let id = glib::timeout_add_seconds_local(1, move || {
                if !crate::ui::hidden() {
                    clock_tick();
                }
                glib::ControlFlow::Continue
            });
            timer.set(Some(id));
        }
    });
    outer.connect_unmap(move |_| {
        if let Some(id) = timer.take() {
            id.remove();
        }
    });
}

/// The CPU, memory, disk and temperature cards, one row of equal columns.
fn metric_grid(cards: [&GtkBox; 4]) -> Grid {
    let metric_grid = Grid::new();
    metric_grid.set_column_spacing(12);
    metric_grid.set_column_homogeneous(true);
    metric_grid.set_hexpand(true);
    // The figure row's vexpand centres it in its card; it must not stretch
    // the cards to the window's height.
    metric_grid.set_vexpand(false);
    metric_grid.set_margin_bottom(12);
    for (col, card) in cards.into_iter().enumerate() {
        metric_grid.attach(card, col as i32, 0, 1, 1);
    }
    metric_grid
}

fn power_profile_chip() -> (Button, Label) {
    let power_profile = Button::new();
    power_profile.add_css_class("stat-chip");
    power_profile.add_css_class("stat-chip-button");
    power_profile.set_valign(gtk::Align::Center);
    let (content, value) = stat_chip_content("Power");
    power_profile.set_child(Some(&content));
    power_profile.set_visible(false);
    (power_profile, value)
}

/// A CPU/memory/disk/temperature card: a quiet title with a detail at its end
/// ("8 cores"), the figure with its unit on the figure's baseline, and a thin
/// bar. Returns the card, the figure, the unit, the bar and the detail.
fn dashboard_metric_card(title: &str) -> (GtkBox, Label, Label, ProgressBar, Label) {
    let card = GtkBox::new(Orientation::Vertical, 6);
    card.add_css_class("metric-card");
    card.set_hexpand(true);
    card.set_size_request(-1, 184);

    let heading = GtkBox::new(Orientation::Horizontal, 8);
    let title_label = Label::new(Some(title));
    title_label.add_css_class("metric-label");
    title_label.set_xalign(0.0);
    title_label.set_hexpand(true);
    let detail = Label::new(None);
    detail.add_css_class("metric-detail");
    detail.set_xalign(1.0);
    detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
    heading.append(&title_label);
    heading.append(&detail);
    card.append(&heading);

    // Figure and unit share one text baseline, whatever their sizes. The row
    // takes the card's spare height but stays under the heading, so figures
    // line up across cards with a bar and cards with a graph.
    let value_row = GtkBox::new(Orientation::Horizontal, 4);
    value_row.set_vexpand(true);
    value_row.set_valign(gtk::Align::Start);
    let value_label = Label::new(Some("—"));
    value_label.add_css_class("metric-value");
    value_label.set_xalign(0.0);
    value_label.set_valign(gtk::Align::Baseline);
    value_row.append(&value_label);

    let unit_label = Label::new(None);
    unit_label.add_css_class("metric-unit");
    unit_label.set_xalign(0.0);
    unit_label.set_valign(gtk::Align::Baseline);
    value_row.append(&unit_label);
    card.append(&value_row);

    let bar = ProgressBar::new();
    bar.add_css_class("dashboard-metric-bar");
    card.append(&bar);
    (card, value_label, unit_label, bar, detail)
}

/// A network/audio/media card: the glyph on a 36px tile, then the value over
/// a muted line (direction C: no heading, the glyph says what it is).
/// Returns the card, the value, the text column (for the sub line) and the
/// glyph.
fn dashboard_control_card(title: &str, icon_name: &str) -> (GtkBox, Label, GtkBox, gtk::Image) {
    let card = GtkBox::new(Orientation::Horizontal, 12);
    card.add_css_class("control-card");
    card.set_hexpand(true);
    card.set_size_request(-1, 76);
    crate::ui::a11y::name(&card, title, None);

    let tile = GtkBox::new(Orientation::Horizontal, 0);
    tile.add_css_class("control-card-tile");
    tile.set_size_request(36, 36);
    tile.set_hexpand(false);
    tile.set_valign(gtk::Align::Center);
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(16);
    icon.set_hexpand(true);
    icon.set_halign(gtk::Align::Center);
    icon.add_css_class("card-heading-icon");
    tile.append(&icon);
    card.append(&tile);

    let text = GtkBox::new(Orientation::Vertical, 2);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);
    let value = Label::new(None);
    value.add_css_class("control-card-value");
    value.set_xalign(0.0);
    value.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&value);
    card.append(&text);
    (card, value, text, icon)
}

/// The muted line under a control card's value: one label that ellipsizes
/// ("eno1, 10.0.0.24"), and the detail label it used to share the line with,
/// kept hidden: [`set_card_sub`] joins the two.
fn card_sub_pair(text: &GtkBox) -> (Label, Label) {
    let label = Label::new(None);
    label.add_css_class("result-subtitle");
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&label);
    let detail = Label::new(None);
    detail.set_visible(false);
    text.append(&detail);
    (label, detail)
}

/// A control card's sub line: the parts that say something, comma-joined.
fn card_sub_text(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn set_card_sub(sub: &Label, detail: &Label, parts: &[&str]) {
    let text = card_sub_text(parts);
    // An empty line still takes its height and pushes the value off centre.
    sub.set_visible(!text.is_empty());
    sub.set_text(&text);
    detail.set_text("");
}

/// A card's action button: kept for keyboard and IPC use, not shown.
fn hidden_dashboard_button(label: &str) -> Button {
    let button = dashboard_button(label);
    button.set_visible(false);
    button
}

/// One card the arrow keys can land on: grid row and column, the card, its
/// accessible name and description, and the hidden button it activates.
type DashboardCard<'a> = (usize, usize, &'a GtkBox, &'a str, &'a str, &'a Button);

/// R2.10: the arrow-key model over the power-profile chip and the cards,
/// with a click on any of them selecting it. The metric cards open the
/// system monitor; each control card opens its own view.
fn dashboard_nav(
    power_profile: &Button,
    metric_cards: [&GtkBox; 4],
    open_system: &Button,
    control_cards: [(&GtkBox, &Button); 3],
) -> Rc<RefCell<DashboardNav>> {
    let [load_card, memory_card, disk_card, thermal_card] = metric_cards;
    let [
        (network_card, open_network),
        (audio_card, open_audio),
        (media_card, open_media),
    ] = control_cards;
    let cards: [DashboardCard<'_>; 7] = [
        (
            1usize,
            0usize,
            load_card,
            "CPU",
            "Open system monitor",
            open_system,
        ),
        (
            1,
            1,
            memory_card,
            "Memory",
            "Open system monitor",
            open_system,
        ),
        (1, 2, disk_card, "Disk", "Open system monitor", open_system),
        (
            1,
            3,
            thermal_card,
            "Temperature",
            "Open system monitor",
            open_system,
        ),
        (2, 0, network_card, "Network", "Open network", open_network),
        (
            2,
            1,
            audio_card,
            "Audio",
            "Open the audio mixer",
            open_audio,
        ),
        (2, 2, media_card, "Media", "Open media controls", open_media),
    ];
    // R2.10: 2-D arrow navigation. Row 0 is the switchable stat chips, row 1
    // the four metric cards, row 2 the control cards. Cards activate their
    // hidden action button; the power-profile chip activates on its own click.
    let nav = Rc::new(RefCell::new(DashboardNav::default()));
    let mut targets: Vec<DashboardTarget> = Vec::new();

    // R3.8: cards take real keyboard focus (not only the selected CSS class)
    // and have an accessible name, so a screen reader says what is selected.
    crate::ui::a11y::name(power_profile, "Power profile", None);
    targets.push(DashboardTarget {
        widget: power_profile.clone().upcast(),
        selected_class: "chip-selected",
        row: 0,
        col: 0,
        activate: {
            let button = power_profile.clone();
            Rc::new(move || button.emit_clicked())
        },
    });
    for (row, col, card, title, description, button) in cards {
        card.set_focusable(true);
        card.set_accessible_role(gtk::AccessibleRole::Button);
        crate::ui::a11y::name(card, title, Some(description));
        targets.push(DashboardTarget {
            widget: card.clone().upcast(),
            selected_class: "card-selected",
            row,
            col,
            activate: {
                let button = button.clone();
                Rc::new(move || button.emit_clicked())
            },
        });
    }
    *nav.borrow_mut() = DashboardNav {
        targets,
        selected: 0,
    };
    for (index, target) in nav.borrow().targets.iter().enumerate() {
        let gesture = gtk::GestureClick::new();
        let nav_c = Rc::clone(&nav);
        let activate = Rc::clone(&target.activate);
        let is_chip = target.row == 0;
        gesture.connect_released(move |_, _, _, _| {
            select_dashboard_target(&nav_c, index);
            if !is_chip {
                activate();
            }
        });
        target.widget.add_controller(gesture);
        // Tab moves the focus without the arrows: the highlight follows it.
        let focus = gtk::EventControllerFocus::new();
        let nav_c = Rc::clone(&nav);
        focus.connect_enter(move |_| highlight_dashboard_target(&nav_c, index));
        target.widget.add_controller(focus);
    }
    nav
}

pub fn set_dashboard_snapshot(view: &DashboardView, snapshot: &SystemSnapshot) {
    let now = Local::now();
    // Clock is updated by a per-second blinking timer; just set date here if not ticking yet
    if view.clock.text().is_empty() {
        view.clock.set_markup(&format!(
            "{}<span alpha='65%'>:</span>{}",
            now.format("%H"),
            now.format("%M")
        ));
        view.date.set_text(&now.format("%A, %B %-d").to_string());
    }
    // Update workspace chip
    let ws = crate::services::poll_cache::cached_workspace_snapshot();
    let ws_short = ws
        .active_name
        .clone()
        .unwrap_or_else(|| ws.active_idx.to_string());
    let ws_display = workspace_chip_text(&ws_short, ws.window_count);
    view.workspace.set(&ws_display);
    view.workspace.set_visible(true);
    let uptime_val = snapshot
        .uptime_seconds
        .map(format_duration)
        .unwrap_or_else(|| "—".to_string());
    view.uptime.set(&uptime_val);
    // CPU: show utilisation percentage + "%" unit (matches dashboard mockup)
    let load_fraction = snapshot.load_average.map(load_fraction).unwrap_or_default();
    let load_val = snapshot
        .load_average
        .map(|_| format!("{}", (load_fraction * 100.0).round() as u32))
        .unwrap_or_else(|| "—".to_string());
    view.load.set_text(&load_val);
    view.load_sub.set_text("%");
    view.load_detail.set_text(
        &snapshot
            .cpu_count
            .map(|n| format!("{n} cores"))
            .unwrap_or_default(),
    );
    set_bar_level(&view.load_bar, load_fraction);
    push_metric_graph(&view.load_graph, load_fraction);

    // Memory in GiB, like the monitor
    let memory_fraction = snapshot
        .memory_used_percent()
        .map(|p| (p / 100.0).clamp(0.0, 1.0) as f64)
        .unwrap_or_default();
    let mem_gb = snapshot
        .memory_used_kib()
        .map(|k| format!("{:.1}", k as f64 / 1024.0 / 1024.0))
        .unwrap_or_else(|| "—".to_string());
    view.memory.set_text(&mem_gb);
    view.memory_sub.set_text("GiB");
    // Used memory alone does not say whether it is a lot.
    view.memory_detail.set_text(
        &snapshot
            .memory_total_kib
            .map(|total| format!("of {:.1} GiB", total as f64 / 1024.0 / 1024.0))
            .unwrap_or_default(),
    );
    set_bar_level(&view.memory_bar, memory_fraction);
    push_metric_graph(&view.memory_graph, memory_fraction);

    // Disk: show percentage + "%" unit
    let disk_fraction = snapshot
        .disk_used_percent()
        .map(|p| (p / 100.0).clamp(0.0, 1.0) as f64)
        .unwrap_or_default();
    let disk_pct = snapshot
        .disk_used_percent()
        .map(|p| format!("{p:.0}"))
        .unwrap_or_else(|| "—".to_string());
    view.disk.set_text(&disk_pct);
    view.disk_sub.set_text("%");
    view.disk_detail.set_text(
        &snapshot
            .disk_used_kib
            .zip(snapshot.disk_total_kib)
            .map(|(used, total)| {
                let gib = |kib: u64| (kib as f64 / 1024.0 / 1024.0).round() as u64;
                format!("{} of {} GiB", gib(used), gib(total))
            })
            .unwrap_or_default(),
    );
    set_bar_level(&view.disk_bar, disk_fraction);
    push_metric_graph(&view.disk_graph, disk_fraction);

    let proc_val = snapshot
        .process_count
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".to_string());
    view.processes.set(&proc_val);
}

/// A bar's fill and colour: neutral, amber above 65 %, red above 85 %.
fn set_bar_level(bar: &ProgressBar, fraction: f64) {
    bar.set_fraction(fraction);
    bar.remove_css_class("warning");
    bar.remove_css_class("danger");
    if fraction > 0.85 {
        bar.add_css_class("danger");
    } else if fraction > 0.65 {
        bar.add_css_class("warning");
    }
}

/// The workspace chip's value: its name, with the window count when it has any.
fn workspace_chip_text(name: &str, windows: usize) -> String {
    if windows > 0 {
        format!("{name} ({windows} win)")
    } else {
        name.to_string()
    }
}

pub fn set_dashboard_thermal(view: &DashboardView, celsius: Option<f32>) {
    if let Some(t) = celsius {
        view.thermal.set_text(&format!("{t:.0}"));
        // Map 0–100 °C onto the bar; most CPUs idle 30–60, throttle ~90.
        set_bar_level(&view.thermal_bar, (t as f64 / 100.0).clamp(0.0, 1.0));
    } else {
        view.thermal.set_text("—");
        set_bar_level(&view.thermal_bar, 0.0);
    }
}

pub fn set_dashboard_network_snapshot(view: &DashboardView, snapshot: &NetworkSnapshot) {
    let selected = snapshot
        .interfaces
        .iter()
        .find(|interface| interface.name != "lo" && interface.state == "up")
        .or_else(|| {
            snapshot
                .interfaces
                .iter()
                .find(|interface| interface.name != "lo")
        });

    let Some(interface) = selected else {
        view.network.set_text("Disconnected");
        set_card_sub(&view.network_sub, &view.network_detail, &[]);
        view.network_icon
            .set_icon_name(Some(network_card_icon(None)));
        return;
    };

    let status = if interface.state == "up" {
        "Connected"
    } else {
        &interface.state
    };
    view.network.set_text(status);

    let address = interface
        .ipv4_addresses
        .first()
        .or_else(|| interface.ipv6_addresses.first())
        .map(String::as_str)
        .unwrap_or("");
    // The prefix length says nothing at a glance: "10.0.0.24", not "/24".
    let address = address.split('/').next().unwrap_or(address);
    set_card_sub(
        &view.network_sub,
        &view.network_detail,
        &[&interface.name, address],
    );
    view.network_icon
        .set_icon_name(Some(network_card_icon(Some(interface.is_wireless))));
}

pub fn set_dashboard_battery_snapshot(view: &DashboardView, snapshot: &BatterySnapshot) {
    set_dashboard_power_profile(view, snapshot.profiles.as_ref());
    let Some(battery) = snapshot.primary() else {
        view.battery.set_visible(false);
        return;
    };
    let mut capacity = battery
        .capacity_percent
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| "—".to_string());
    // UPower's status carries the time left (Q7.2): "Discharging, 1 h left".
    if let Some((_, time)) = battery.status.as_deref().and_then(|s| s.split_once(", ")) {
        capacity.push_str(", ");
        capacity.push_str(time);
    }
    view.battery.set(&capacity);
    view.battery.set_visible(true);
}

pub fn set_dashboard_audio_snapshot(view: &DashboardView, snapshot: &AudioSnapshot) {
    if let Some(output) = &snapshot.output {
        let status = if output.muted {
            "Muted".to_string()
        } else {
            format!("{}%", output.volume_percent)
        };
        view.audio.set_text(&status);
        // The card ellipsizes a long device name itself.
        let mic = snapshot
            .input
            .as_ref()
            .map(|i| format!("mic {}%", i.volume_percent))
            .unwrap_or_default();
        set_card_sub(
            &view.audio_sub,
            &view.audio_detail,
            &[output.name.as_deref().unwrap_or("Built-in output"), &mic],
        );
    } else {
        view.audio.set_text("No device");
        set_card_sub(&view.audio_sub, &view.audio_detail, &[]);
    }
}

pub fn set_dashboard_media_snapshot(view: &DashboardView, snapshot: &MediaSnapshot) {
    let art = snapshot
        .is_active()
        .then_some(snapshot.art_url.as_deref())
        .flatten();
    super::media::update_art(&view.media_art, &view.media_icon, &view.media_art_url, art);
    if !snapshot.is_active() {
        view.media.set_text("No player");
        set_card_sub(&view.media_sub, &view.media_detail, &[]);
        return;
    }

    // Value = track title; the sub line is the artist, or the player without one.
    let title = snapshot.title.as_deref().unwrap_or("Unknown track");
    view.media.set_text(title);
    let player = snapshot.player.as_deref().unwrap_or("MPRIS");
    let by = match snapshot.artist.as_deref() {
        Some(artist) if !artist.is_empty() => artist,
        _ => player,
    };
    set_card_sub(&view.media_sub, &view.media_detail, &[by]);
}

pub fn set_dashboard_notification_snapshot(view: &DashboardView, snapshot: &NotificationSnapshot) {
    if !snapshot.is_available() {
        view.notifications.set_text("not detected");
        return;
    }

    let backend = snapshot.backend.as_deref().unwrap_or("notifications");
    let count = snapshot
        .count
        .map(|count| format!("{count} history"))
        .unwrap_or("unknown history".to_string());
    let dnd = snapshot
        .dnd
        .map(|enabled| {
            if enabled {
                "Do not disturb on"
            } else {
                "Do not disturb off"
            }
        })
        .unwrap_or("Do not disturb unknown");
    view.notifications
        .set_text(&format!("{backend}  {count}  {dnd}"));
}

fn set_dashboard_power_profile(
    view: &DashboardView,
    profiles: Option<&crate::services::power::PowerProfiles>,
) {
    use crate::services::power::{next_profile, profile_label};
    let next = profiles.and_then(next_profile).map(str::to_string);
    let (Some(profiles), label) = (profiles, &view.power_profile_value) else {
        view.power_profile.set_visible(false);
        return;
    };
    label.set_text(&profile_label(&profiles.active));
    view.power_profile.set_tooltip_text(
        next.as_deref()
            .map(|next| format!("Switch to {}", profile_label(next)))
            .as_deref(),
    );
    view.power_profile.set_sensitive(next.is_some());
    view.power_profile.set_visible(true);
    *view.next_power_profile.borrow_mut() = next;
}

fn dashboard_button(label: &str) -> Button {
    let button = Button::with_label(label);
    button.add_css_class("dashboard-button");
    button.add_css_class("widget-btn");
    button
}

pub(crate) fn format_duration(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;

    if days > 0 {
        format!("{days}d {hours}h {minutes}m")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Highlights a target and moves the keyboard focus to it.
fn select_dashboard_target(nav: &Rc<RefCell<DashboardNav>>, index: usize) {
    highlight_dashboard_target(nav, index);
    // The borrow is gone by now: taking the focus calls back into the nav.
    let widget = nav.borrow().targets.get(index).map(|t| t.widget.clone());
    if let Some(widget) = widget {
        widget.grab_focus();
    }
}

fn highlight_dashboard_target(nav: &Rc<RefCell<DashboardNav>>, index: usize) {
    let mut nav = nav.borrow_mut();
    if index >= nav.targets.len() {
        return;
    }
    nav.selected = index;
    let selected = nav.selected;
    for (i, target) in nav.targets.iter().enumerate() {
        if i == selected {
            target.widget.add_css_class(target.selected_class);
            crate::ui::a11y::set_selected(&target.widget, true);
        } else {
            target.widget.remove_css_class(target.selected_class);
            crate::ui::a11y::set_selected(&target.widget, false);
        }
    }
}

/// R2.10: highlight the first visible target (called when the dashboard opens).
pub fn reset_dashboard_focus(view: &DashboardView) {
    let first = view.nav.borrow().active_indices().first().copied();
    if let Some(first) = first {
        select_dashboard_target(&view.nav, first);
    }
}

/// Give the highlighted card the focus back. A card is a box, and GTK's Tab
/// asks a box only for focusable children, so it never lands on one itself.
pub fn focus_dashboard_selection(view: &DashboardView) {
    let selected = view.nav.borrow().selected;
    select_dashboard_target(&view.nav, selected);
}

/// R2.10: move the dashboard highlight one step in the 2-D grid.
pub fn dashboard_nav_move(view: &DashboardView, dx: i32, dy: i32) {
    let (active, positions, current) = {
        let nav = view.nav.borrow();
        let active = nav.active_indices();
        let positions: Vec<(usize, usize)> = active
            .iter()
            .map(|&index| (nav.targets[index].row, nav.targets[index].col))
            .collect();
        let current = active
            .iter()
            .position(|&index| index == nav.selected)
            .unwrap_or(0);
        (active, positions, current)
    };
    if active.is_empty() {
        return;
    }
    let next = dashboard_grid_step(&positions, current, dx, dy);
    select_dashboard_target(&view.nav, active[next]);
}

/// One step across the dashboard grid: Left/Right stay in the row and clamp
/// at its ends; Up/Down move to the nearest existing row and keep the column
/// where possible. There is no wrap-around.
pub(crate) fn dashboard_grid_step(
    positions: &[(usize, usize)],
    current: usize,
    dx: i32,
    dy: i32,
) -> usize {
    if positions.is_empty() {
        return current;
    }
    let current = current.min(positions.len() - 1);
    let (row, col) = positions[current];
    if dx != 0 {
        let candidate = positions
            .iter()
            .enumerate()
            .filter(|&(_, &(r, c))| r == row && if dx > 0 { c > col } else { c < col })
            .min_by_key(|&(_, &(_, c))| if dx > 0 { c } else { usize::MAX - c })
            .map(|(index, _)| index);
        return candidate.unwrap_or(current);
    }
    if dy != 0 {
        let mut rows: Vec<usize> = positions.iter().map(|&(r, _)| r).collect();
        rows.sort_unstable();
        rows.dedup();
        let next_row = if dy > 0 {
            rows.iter().copied().find(|&r| r > row)
        } else {
            rows.iter().rev().copied().find(|&r| r < row)
        };
        let Some(next_row) = next_row else {
            return current;
        };
        let candidate = positions
            .iter()
            .enumerate()
            .filter(|&(_, &(r, _))| r == next_row)
            .min_by_key(|&(_, &(_, c))| (c.abs_diff(col), c))
            .map(|(index, _)| index);
        return candidate.unwrap_or(current);
    }
    current
}

pub fn activate_focused_dashboard_card(view: &DashboardView) {
    let activate = {
        let nav = view.nav.borrow();
        nav.targets
            .get(nav.selected)
            .filter(|target| target.widget.is_visible())
            .map(|target| Rc::clone(&target.activate))
    };
    if let Some(activate) = activate {
        activate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The power chip, four metric cards in a row, three control cards.
    fn dashboard_positions() -> Vec<(usize, usize)> {
        vec![
            (0, 0),
            (1, 0),
            (1, 1),
            (1, 2),
            (1, 3),
            (2, 0),
            (2, 1),
            (2, 2),
        ]
    }

    #[test]
    fn dashboard_grid_moves_in_two_dimensions_without_wrapping() {
        let positions = dashboard_positions();
        assert_eq!(dashboard_grid_step(&positions, 1, 1, 0), 2);
        assert_eq!(
            dashboard_grid_step(&positions, 4, 1, 0),
            4,
            "no wrap at the row end"
        );
        assert_eq!(dashboard_grid_step(&positions, 1, 0, 1), 5);
        assert_eq!(dashboard_grid_step(&positions, 3, 0, 1), 7);
        assert_eq!(
            dashboard_grid_step(&positions, 4, 0, 1),
            7,
            "temperature goes down to the nearest card, media"
        );
        assert_eq!(dashboard_grid_step(&positions, 7, 1, 0), 7);
        assert_eq!(dashboard_grid_step(&positions, 7, 0, 1), 7);
        assert_eq!(dashboard_grid_step(&positions, 7, 0, -1), 3);
        assert_eq!(dashboard_grid_step(&positions, 6, 0, -1), 2);
        assert_eq!(dashboard_grid_step(&positions, 0, 0, 1), 1);
    }

    #[test]
    fn a_control_card_sub_line_joins_what_it_has() {
        assert_eq!(card_sub_text(&["eno1", "10.0.0.24"]), "eno1, 10.0.0.24");
        assert_eq!(
            card_sub_text(&["Built-in speakers", ""]),
            "Built-in speakers"
        );
        assert_eq!(card_sub_text(&[]), "");
    }

    #[test]
    fn dashboard_grid_step_skips_hidden_targets() {
        let positions = vec![(1, 0), (1, 1), (2, 0), (2, 1)];
        assert_eq!(dashboard_grid_step(&positions, 0, 0, -1), 0);
        assert_eq!(dashboard_grid_step(&positions, 1, 0, 1), 3);
        assert_eq!(dashboard_grid_step(&positions, 3, 0, -1), 1);
    }

    #[test]
    fn network_glyph_follows_the_link_type() {
        assert_eq!(network_card_icon(Some(false)), "network-wired-symbolic");
        assert_eq!(network_card_icon(Some(true)), "network-wireless-symbolic");
        assert_eq!(network_card_icon(None), "network-offline-symbolic");
    }

    #[test]
    fn workspace_chip_counts_windows_without_a_separator() {
        assert_eq!(workspace_chip_text("web", 3), "web (3 win)");
        assert_eq!(workspace_chip_text("web", 0), "web");
    }

    #[test]
    fn format_duration_formats_days_hours_and_minutes() {
        assert_eq!(format_duration(45), "0m");
        assert_eq!(format_duration(120), "2m");
        assert_eq!(format_duration(3660), "1h 1m");
        assert_eq!(format_duration(90000), "1d 1h 0m");
    }
}
