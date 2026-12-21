use super::dashboard::format_duration;
use super::metric_graph::{MetricGraph, ThemeColors, metric_graph, push_metric_graph, set_source};
use crate::services::system_stats::{ProcessSummary, SystemSnapshot};
use crate::services::thermal::ThermalSnapshot;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, DrawingArea, Label, ListBox, Orientation, ProgressBar};
use std::cell::RefCell;
use std::rc::Rc;

/// Order the process table is shown in. Cycled by the header button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessSort {
    Memory,
    Name,
    Pid,
}

/// Callback a per-row kill button invokes with the row's PID. The launcher owns
/// the confirmation panel and sets this once the view exists.
pub type KillRowCallback = Rc<RefCell<Option<Rc<dyn Fn(u32)>>>>;

impl ProcessSort {
    fn next(self) -> Self {
        match self {
            Self::Memory => Self::Name,
            Self::Name => Self::Pid,
            Self::Pid => Self::Memory,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Memory => "Memory ▾",
            Self::Name => "Name ▾",
            Self::Pid => "PID ▾",
        }
    }
}

/// Sort `processes` in place. Pure so it can be tested without a display.
fn sort_processes(processes: &mut [ProcessSummary], sort: ProcessSort) {
    match sort {
        ProcessSort::Memory => processes.sort_by(|a, b| {
            b.memory_kib
                .unwrap_or_default()
                .cmp(&a.memory_kib.unwrap_or_default())
                .then_with(|| a.name.cmp(&b.name))
        }),
        ProcessSort::Name => processes.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        ProcessSort::Pid => processes.sort_by_key(|process| process.pid),
    }
}

#[derive(Clone)]
pub struct SystemMonitorView {
    pub root: GtkBox,
    pub uptime: Label,
    pub load: Label,
    pub temperature: Label,
    pub memory: Label,
    pub disk: Label,
    pub processes: Label,
    pub load_bar: ProgressBar,
    pub memory_bar: DrawingArea,
    pub memory_bar_vals: Rc<RefCell<(f64, f64)>>,
    pub disk_bar: ProgressBar,
    pub load_graph: MetricGraph,
    pub memory_graph: MetricGraph,
    pub disk_graph: MetricGraph,
    pub net_rx: Label,
    pub net_tx: Label,
    /// "KB/s" under the two rates (one unit for both).
    pub net_unit: Label,
    /// "25.6 of 62.7 GiB" at the end of the memory card's heading.
    pub memory_detail: Label,
    /// "255 of 468 GiB".
    pub disk_detail: Label,
    /// PSI, disk and GPU lines (Q7.3), rebuilt on each refresh.
    pub metrics: GtkBox,
    pub list: ListBox,
    pub kill: Button,
    pub sort: Button,
    /// Current process sort order, cycled by the sort button.
    pub sort_mode: Rc<std::cell::Cell<ProcessSort>>,
    /// Called with a PID when a row's own kill button is pressed. Set by the
    /// launcher, which owns the confirmation panel and the window.
    pub on_kill_row: KillRowCallback,
    /// The processes the rows were built from (M-7).
    ///
    /// Killing must read the row's process from here instead of indexing into a
    /// freshly polled snapshot: the poller may have reordered the list between
    /// the paint and the click, which used to kill an unrelated process.
    pub displayed_processes: Rc<RefCell<Vec<ProcessSummary>>>,
}

pub fn system_monitor_view(
    snapshot: &SystemSnapshot,
    processes: &[ProcessSummary],
) -> SystemMonitorView {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);

    // ── Four stat cards in a row (direction C) ───────────────────────────────
    let overview = GtkBox::new(Orientation::Vertical, 0);
    overview.set_margin_start(crate::ui::EDGE);
    overview.set_margin_end(crate::ui::EDGE);

    let cards = GtkBox::new(Orientation::Horizontal, 10);
    cards.set_homogeneous(true);
    // The figure's vexpand centres it in its card, not stretch the row.
    cards.set_vexpand(false);
    overview.set_vexpand(false);

    let (cpu_card, load_detail, load) = stat_card("CPU");
    load_detail.set_text("load");
    // The CPU card is the one with the accent graph, like the dashboard's.
    cpu_card.add_css_class("card-selected");
    cpu_card.add_css_class("graph-card");
    let load_graph = metric_graph();
    load_graph.area.set_size_request(-1, 30);
    cpu_card.append(&load_graph.area);
    cards.append(&cpu_card);

    let (memory_card, memory_detail, memory) = stat_card("Memory");
    let memory_bar_vals = Rc::new(RefCell::new((0.0_f64, 0.0_f64)));
    let memory_bar = memory_usage_bar(&memory_bar_vals);
    memory_card.append(&memory_bar);
    cards.append(&memory_card);

    let (disk_card, disk_detail, disk) = stat_card("Disk");
    let disk_bar = ProgressBar::new();
    disk_bar.add_css_class("dashboard-metric-bar");
    disk_bar.set_hexpand(true);
    disk_card.append(&disk_bar);
    cards.append(&disk_card);

    let (net_card, _, net_figures) = stat_card("Network");
    net_figures.set_visible(false);
    let net_row = GtkBox::new(Orientation::Horizontal, 14);
    let net_rx = Label::new(Some("↓ —"));
    let net_tx = Label::new(Some("↑ —"));
    for label in [&net_rx, &net_tx] {
        label.add_css_class("stat-card-figure");
        label.add_css_class("small");
        label.set_xalign(0.0);
        net_row.append(label);
    }
    net_card.append(&net_row);
    let net_unit = Label::new(None);
    net_unit.add_css_class("metric-detail");
    net_unit.set_xalign(0.0);
    net_card.append(&net_unit);
    cards.append(&net_card);
    overview.append(&cards);

    // The memory and disk histories are still kept (for data continuity) but
    // not drawn: the cards show the level.
    let memory_graph = metric_graph();
    let disk_graph = metric_graph();

    let metrics = GtkBox::new(Orientation::Vertical, 0);
    metrics.set_margin_top(14);
    overview.append(&metrics);

    let sep_line = gtk::Separator::new(Orientation::Horizontal);
    sep_line.set_margin_top(14);
    overview.append(&sep_line);
    root.append(&overview);

    // Compat fields
    let load_bar = ProgressBar::new();
    load_bar.set_visible(false);
    let uptime = Label::new(None);
    uptime.set_visible(false);
    let temperature = Label::new(None);
    temperature.set_visible(false);
    let processes_label = Label::new(None);
    processes_label.set_visible(false);

    // ── Process table ────────────────────────────────────────────────────────
    let (header, sort, kill) = process_header();
    root.append(&header);

    let list = super::results_list();
    list.set_vexpand(true);
    let scroller = super::scrollable_list(&list);
    // The last row must not touch the footer's divider.
    scroller.set_margin_bottom(8);
    root.append(&scroller);

    let view = SystemMonitorView {
        root,
        uptime,
        load,
        temperature,
        memory,
        disk,
        processes: processes_label,
        load_bar,
        memory_bar,
        memory_bar_vals,
        disk_bar,
        load_graph,
        memory_graph,
        disk_graph,
        net_rx,
        net_tx,
        net_unit,
        memory_detail,
        disk_detail,
        metrics,
        list,
        displayed_processes: Rc::new(RefCell::new(Vec::new())),
        kill,
        sort,
        sort_mode: Rc::new(std::cell::Cell::new(ProcessSort::Memory)),
        on_kill_row: Rc::new(RefCell::new(None)),
    };

    {
        let view = view.clone();
        view.sort.clone().connect_clicked(move |button| {
            let mode = view.sort_mode.get().next();
            view.sort_mode.set(mode);
            button.set_label(mode.label());
            resort_process_rows(&view);
        });
    }

    set_system_monitor_snapshot(&view, snapshot, processes);
    view
}

/// The RAM bar: used, then cached, in one segmented strip.
fn memory_usage_bar(memory_bar_vals: &Rc<RefCell<(f64, f64)>>) -> DrawingArea {
    let memory_bar = DrawingArea::new();
    memory_bar.add_css_class("dashboard-metric-bar");
    memory_bar.set_hexpand(true);
    memory_bar.set_content_height(5);
    memory_bar.set_valign(gtk::Align::Center);
    {
        let vals = Rc::clone(memory_bar_vals);
        memory_bar.set_draw_func(move |area, cr, w, h| {
            let theme = ThemeColors::of(area);
            let (used, cached) = *vals.borrow();
            let wf = w as f64;
            let hf = h as f64;
            // Track
            set_source(cr, theme.fg_alpha(0.08));
            cr.rectangle(0.0, 0.0, wf, hf);
            let _ = cr.fill();
            // Used: neutral, amber above 65 %, red above 85 %.
            set_source(cr, theme.usage(used, 0.65, 0.85));
            let used_w = wf * used.clamp(0.0, 1.0);
            cr.rectangle(0.0, 0.0, used_w, hf);
            let _ = cr.fill();
            // Cached: a fainter step of the same neutral, after used.
            let cached_end = wf * (used + cached).clamp(0.0, 1.0);
            if cached_end > used_w {
                set_source(cr, theme.fg_alpha(0.22));
                cr.rectangle(used_w, 0.0, cached_end - used_w, hf);
                let _ = cr.fill();
            }
        });
    }
    memory_bar
}

/// One overview card: its name with a detail at the end ("load", "25.6 of
/// 62.7 GiB"), then the figure; the caller appends the bar or graph.
/// Returns the card, the detail and the figure.
fn stat_card(title: &str) -> (GtkBox, Label, Label) {
    let card = GtkBox::new(Orientation::Vertical, 6);
    card.add_css_class("metric-card");
    card.add_css_class("stat-card");
    card.set_size_request(-1, 92);

    let heading = GtkBox::new(Orientation::Horizontal, 8);
    let name = Label::new(Some(title));
    name.add_css_class("metric-label");
    name.set_xalign(0.0);
    name.set_hexpand(true);
    let detail = Label::new(None);
    detail.add_css_class("metric-detail");
    detail.set_xalign(1.0);
    detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
    heading.append(&name);
    heading.append(&detail);
    card.append(&heading);

    let figure = Label::new(Some("—"));
    figure.add_css_class("stat-card-figure");
    figure.set_xalign(0.0);
    figure.set_vexpand(true);
    figure.set_valign(gtk::Align::Center);
    card.append(&figure);
    (card, detail, figure)
}

/// Both network rates in the unit the larger one needs, so the card reads
/// "↓ 28  ↑ 26" over one "KB/s". Rates come in MB/s.
fn net_figures(rx_mbps: f64, tx_mbps: f64) -> (String, String, &'static str) {
    let top = rx_mbps.max(tx_mbps);
    let (scale, unit) = if top >= 1.0 {
        (1.0, "MB/s")
    } else if top >= 0.001 {
        (1000.0, "KB/s")
    } else {
        (1_000_000.0, "B/s")
    };
    let figure = |mbps: f64| {
        let value = mbps * scale;
        if scale == 1.0 && value < 10.0 {
            format!("{value:.1}")
        } else {
            format!("{value:.0}")
        }
    };
    (
        format!("↓ {}", figure(rx_mbps)),
        format!("↑ {}", figure(tx_mbps)),
        unit,
    )
}

/// The process table's header: its title, the sort button and Kill.
fn process_header() -> (GtkBox, Button, Button) {
    let header = GtkBox::new(Orientation::Horizontal, 6);
    header.set_margin_top(10);
    header.set_margin_bottom(6);
    header.set_margin_start(crate::ui::EDGE);
    header.set_margin_end(crate::ui::EDGE);
    let header_title = Label::new(Some("Processes"));
    header_title.add_css_class("metric-label");
    header_title.set_xalign(0.0);
    header_title.set_hexpand(true);
    header.append(&header_title);

    let sort = Button::with_label(ProcessSort::Memory.label());
    sort.add_css_class("dashboard-button");
    sort.add_css_class("widget-btn");
    sort.set_tooltip_text(Some("Sort processes"));
    header.append(&sort);

    // The one labelled terminate control, for the highlighted row; the per-row
    // stop icon only repeats it for the mouse.
    let kill = Button::builder()
        .label("Terminate")
        .tooltip_text("Terminate selected process")
        .build();
    crate::ui::a11y::name(&kill, "Terminate selected process", None);
    kill.add_css_class("dashboard-button");
    kill.add_css_class("widget-btn");
    // Direction C: Terminate is on the selected row; this button stays for
    // its handler (Del) but is not drawn.
    kill.set_visible(false);
    header.append(&kill);
    (header, sort, kill)
}

/// Re-sort and rebuild the table from the processes already on screen (the sort
/// button must not wait for the next poll).
fn resort_process_rows(view: &SystemMonitorView) {
    let mut processes = view.displayed_processes.borrow().clone();
    sort_processes(&mut processes, view.sort_mode.get());
    set_process_rows(
        &view.list,
        &processes,
        &view.displayed_processes,
        &view.on_kill_row,
    );
}

pub fn set_system_monitor_snapshot(
    view: &SystemMonitorView,
    snapshot: &SystemSnapshot,
    processes: &[ProcessSummary],
) {
    view.uptime.set_text(
        &snapshot
            .uptime_seconds
            .map(format_duration)
            .unwrap_or("unknown".to_string()),
    );
    view.load.set_text(
        &snapshot
            .load_average
            .map(|load| format!("{load:.2}"))
            .unwrap_or("—".to_string()),
    );
    let load_fraction = snapshot.load_average.map(load_fraction).unwrap_or_default();
    view.load_bar.set_fraction(load_fraction);
    push_metric_graph(&view.load_graph, load_fraction);
    set_system_monitor_thermal_snapshot(
        view,
        &crate::services::poll_cache::cached_thermal_snapshot(),
    );
    view.memory.set_text(
        &snapshot
            .memory_used_percent()
            .map(|percent| format!("{percent:.0}%"))
            .unwrap_or("—".to_string()),
    );
    view.memory_detail.set_text(
        &snapshot
            .memory_used_kib()
            .zip(snapshot.memory_total_kib)
            .map(|(used, total)| of_total(used, total))
            .unwrap_or_default(),
    );
    let memory_fraction = snapshot
        .memory_used_percent()
        .map(|percent| (percent / 100.0).clamp(0.0, 1.0) as f64)
        .unwrap_or_default();
    let cached_fraction = match (snapshot.memory_cached_kib, snapshot.memory_total_kib) {
        (Some(cached), Some(total)) if total > 0 => {
            (cached as f64 / total as f64).clamp(0.0, 1.0 - memory_fraction)
        }
        _ => 0.0,
    };
    *view.memory_bar_vals.borrow_mut() = (memory_fraction, cached_fraction);
    view.memory_bar.queue_draw();
    push_metric_graph(&view.memory_graph, memory_fraction);

    // NET row speeds
    // NET row speeds for the interface that is actually carrying traffic (M-8).
    // This reads the poll cache, not the network: a hardcoded "eth0" reported
    // 0 B/s on a Wi-Fi-only machine, and shelling out here would fork per refresh.
    let net = crate::services::poll_cache::cached_network_snapshot();
    let (rx_mbps, tx_mbps) = crate::services::network::primary_interface_name(&net)
        .as_deref()
        .map(crate::services::network::net_speed_mbps)
        .unwrap_or((0.0, 0.0));
    let (rx, tx, unit) = net_figures(rx_mbps, tx_mbps);
    view.net_rx.set_text(&rx);
    view.net_tx.set_text(&tx);
    view.net_unit.set_text(unit);
    set_metric_lines(
        &view.metrics,
        &crate::services::poll_cache::cached_metrics(),
    );
    view.disk.set_text(
        &snapshot
            .disk_used_percent()
            .map(|percent| format!("{percent:.0}%"))
            .unwrap_or("—".to_string()),
    );
    view.disk_detail.set_text(
        &snapshot
            .disk_used_kib
            .zip(snapshot.disk_total_kib)
            .map(|(used, total)| of_total(used, total))
            .unwrap_or_default(),
    );
    let disk_fraction = snapshot
        .disk_used_percent()
        .map(|percent| (percent / 100.0).clamp(0.0, 1.0) as f64)
        .unwrap_or_default();
    view.disk_bar.set_fraction(disk_fraction);
    push_metric_graph(&view.disk_graph, disk_fraction);
    view.processes.set_text(
        &snapshot
            .process_count
            .map(|count| count.to_string())
            .unwrap_or("unknown".to_string()),
    );
    crate::ui::set_footer_context(
        crate::ui::LauncherView::SystemMonitor,
        &snapshot
            .process_count
            .map(processes_text)
            .unwrap_or_default(),
    );
    let mut sorted = processes.to_vec();
    sort_processes(&mut sorted, view.sort_mode.get());
    set_process_rows(
        &view.list,
        &sorted,
        &view.displayed_processes,
        &view.on_kill_row,
    );
}

/// One row of the metrics grid: its name, then one cell per column.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MetricRow {
    name: &'static str,
    cells: Vec<String>,
}

/// PSI, disk and GPU data as grid rows, one cell per column instead of text
/// joined with separators; a part without data has no row (Q7.3).
fn metric_rows(metrics: &crate::services::system_metrics::MetricsSnapshot) -> Vec<MetricRow> {
    let mut rows = Vec::new();
    let pressure: Vec<String> = [
        ("CPU", metrics.pressure.cpu),
        ("Mem", metrics.pressure.memory),
        ("IO", metrics.pressure.io),
    ]
    .iter()
    .filter_map(|(name, pressure)| pressure.map(|p| format!("{name} {:.1}%", p.some_avg10)))
    .collect();
    if !pressure.is_empty() {
        rows.push(MetricRow {
            name: "PSI",
            cells: pressure,
        });
    }
    for disk in &metrics.disks {
        rows.push(MetricRow {
            name: "IO",
            cells: vec![
                disk.name.clone(),
                format!(
                    "R {}",
                    crate::services::system_metrics::rate(disk.read_bytes_per_sec)
                ),
                format!(
                    "W {}",
                    crate::services::system_metrics::rate(disk.write_bytes_per_sec)
                ),
                format!("{:.0}% busy", disk.busy_percent),
            ],
        });
    }
    for gpu in &metrics.gpus {
        let mut cells = vec![gpu.driver.clone()];
        if let Some(busy) = gpu.busy_percent {
            cells.push(format!("{busy}%"));
        }
        if let (Some(used), Some(total)) = (gpu.vram_used_mib, gpu.vram_total_mib) {
            cells.push(format!("VRAM {used} / {total} MiB"));
        }
        if let Some((current, max)) = gpu.clock_mhz {
            cells.push(format!("{current} / {max} MHz"));
        }
        if cells.len() > 1 {
            rows.push(MetricRow { name: "GPU", cells });
        }
    }
    rows
}

/// The PSI, disk and GPU rows as one grid, rebuilt on each refresh.
fn set_metric_lines(
    container: &GtkBox,
    metrics: &crate::services::system_metrics::MetricsSnapshot,
) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    let rows = metric_rows(metrics);
    if rows.is_empty() {
        return;
    }
    // A compact table: 22px rows, fixed columns (direction C).
    let grid = gtk::Grid::new();
    grid.set_column_spacing(12);
    for (row, line) in rows.iter().enumerate() {
        let name = Label::new(Some(line.name));
        name.add_css_class("metric-table-name");
        name.set_width_chars(5);
        name.set_xalign(0.0);
        grid.attach(&name, 0, row as i32, 1, 1);
        for (col, text) in line.cells.iter().enumerate() {
            let cell = Label::new(Some(text));
            cell.add_css_class("metric-table-cell");
            cell.set_width_chars(16);
            cell.set_max_width_chars(22);
            cell.set_xalign(0.0);
            cell.set_ellipsize(gtk::pango::EllipsizeMode::End);
            grid.attach(&cell, col as i32 + 1, row as i32, 1, 1);
        }
    }
    container.append(&grid);
}

/// "25.6 of 62.7 GiB": used and total in the total's unit, the unit once.
fn of_total(used_kib: u64, total_kib: u64) -> String {
    let total = gib(total_kib);
    let (figure, unit) = total.split_once(' ').unwrap_or((&total, ""));
    let used = if unit == "TiB" {
        format!("{:.1}", used_kib as f64 / 1024.0 / 1024.0 / 1024.0)
    } else {
        format!("{:.1}", used_kib as f64 / 1024.0 / 1024.0)
    };
    format!("{used} of {figure} {unit}")
}

/// Longest name shown in a process row before it is cut with an ellipsis.
const PROCESS_NAME_CHARS: usize = 28;

/// The name a process row shows: the basename of the command line's program
/// rather than the kernel's 15-character `comm` ("Isolated Web Co"), or of the
/// script when an interpreter runs one. Falls back to `comm` for kernel
/// threads and unreadable command lines. Pure so it is testable without /proc.
fn process_display_name(comm: &str, cmdline: &[u8]) -> String {
    const INTERPRETERS: [&str; 8] = [
        "python", "python3", "node", "sh", "bash", "perl", "ruby", "java",
    ];
    let base = |arg: &str| {
        // Programs that rewrite argv[0] pack their flags into it ("/x/foo -bar").
        let program = arg.split(' ').next().unwrap_or(arg);
        program.rsplit('/').next().unwrap_or(program).to_string()
    };
    let text = String::from_utf8_lossy(cmdline);
    let mut args = text.split('\0').filter(|arg| !arg.is_empty());
    let Some(first) = args.next() else {
        return comm.to_string();
    };
    let mut name = base(first);
    if INTERPRETERS.contains(&name.as_str())
        && let Some(script) = args.find(|arg| !arg.starts_with('-'))
    {
        name = base(script);
    }
    let name = name.trim();
    if name.is_empty() {
        return comm.to_string();
    }
    if name.chars().count() > PROCESS_NAME_CHARS {
        let cut: String = name.chars().take(PROCESS_NAME_CHARS - 1).collect();
        return format!("{cut}…");
    }
    name.to_string()
}

thread_local! {
    /// Display names by (pid, start time): `/proc/<pid>/cmdline` is read once
    /// per process, not on every 1 s refresh. The start time keeps a reused
    /// PID from showing the old process's name.
    static DISPLAY_NAMES: RefCell<std::collections::HashMap<(u32, Option<u64>), String>> =
        RefCell::new(std::collections::HashMap::new());
}

/// [`process_display_name`] for a live process, cached.
fn process_label(process: &ProcessSummary) -> String {
    DISPLAY_NAMES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 2048 {
            cache.clear();
        }
        cache
            .entry((process.pid, process.start_time))
            .or_insert_with(|| {
                // procfs is memory, not disk: this read does not block.
                let cmdline =
                    std::fs::read(format!("/proc/{}/cmdline", process.pid)).unwrap_or_default();
                process_display_name(&process.name, &cmdline)
            })
            .clone()
    })
}

/// A process's memory in the units the rest of the monitor uses.
fn process_memory(kib: Option<u64>) -> String {
    match kib {
        Some(kib) if kib >= 1024 * 1024 => gib(kib),
        Some(kib) => format!("{} MiB", kib / 1024),
        None => "—".to_string(),
    }
}

/// KiB as GiB with one decimal (or TiB past 1024 GiB).
fn gib(kib: u64) -> String {
    let gib = kib as f64 / (1024.0 * 1024.0);
    if gib >= 1024.0 {
        format!("{:.1} TiB", gib / 1024.0)
    } else {
        format!("{gib:.1} GiB")
    }
}

pub fn set_system_monitor_thermal_snapshot(view: &SystemMonitorView, snapshot: &ThermalSnapshot) {
    let Some(zone) = snapshot.hottest_zone() else {
        view.temperature.set_text("unknown");
        return;
    };

    let suffix = if snapshot.zones.len() > 1 {
        format!("  ({} zones)", snapshot.zones.len())
    } else {
        String::new()
    };
    view.temperature.set_text(&format!(
        "{:.1} C  {}{}",
        zone.temperature_c, zone.name, suffix
    ));
}

pub(crate) fn load_fraction(load: f32) -> f64 {
    let cores = std::thread::available_parallelism()
        .map(|value| value.get() as f32)
        .unwrap_or(1.0)
        .max(1.0);
    (load / cores).clamp(0.0, 1.0) as f64
}

/// The process a row shows (M-7). The kill action must use this rather than an
/// index into a cache that may have been refreshed since the row was painted.
pub(crate) fn row_process(
    displayed: &[ProcessSummary],
    row_index: usize,
) -> Option<ProcessSummary> {
    displayed.get(row_index).cloned()
}

/// Row to select after a rebuild: the same process if it is still running,
/// otherwise the first row (M-7).
/// The footer's count of running processes: "1 process", "503 processes".
fn processes_text(count: usize) -> String {
    match count {
        1 => "1 process".to_string(),
        n => format!("{n} processes"),
    }
}

fn row_for_pid(processes: &[ProcessSummary], previous_pid: Option<u32>) -> Option<usize> {
    if processes.is_empty() {
        return None;
    }
    Some(
        processes
            .iter()
            .position(|process| Some(process.pid) == previous_pid)
            .unwrap_or(0),
    )
}

fn set_process_rows(
    list: &ListBox,
    processes: &[ProcessSummary],
    displayed: &Rc<RefCell<Vec<ProcessSummary>>>,
    on_kill_row: &KillRowCallback,
) {
    let previous_pid = list.selected_row().and_then(|row| {
        displayed
            .borrow()
            .get(row.index() as usize)
            .map(|process| process.pid)
    });

    if processes.is_empty() {
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        *displayed.borrow_mut() = Vec::new();
        list.append(&super::secondary_action_row(
            "dialog-information-symbolic",
            "No process data available",
        ));
        return;
    }

    // If previous was empty or showed the informational empty-state row, clear it
    if displayed.borrow().is_empty() {
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
    }

    let max_memory_kib = processes
        .iter()
        .filter_map(|process| process.memory_kib)
        .max()
        .unwrap_or(1);

    let old_len = displayed.borrow().len();
    let new_len = processes.len();
    let common_len = old_len.min(new_len);

    let mut updated_all = true;
    for (i, process) in processes.iter().enumerate().take(common_len) {
        if let Some(row) = list.row_at_index(i as i32) {
            if !update_process_row(&row, process, max_memory_kib) {
                updated_all = false;
                break;
            }
        } else {
            updated_all = false;
            break;
        }
    }

    if !updated_all {
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        for process in processes {
            list.append(&process_row(process, max_memory_kib, on_kill_row));
        }
    } else if new_len > old_len {
        for process in &processes[old_len..] {
            list.append(&process_row(process, max_memory_kib, on_kill_row));
        }
    } else if old_len > new_len {
        for i in (new_len..old_len).rev() {
            if let Some(row) = list.row_at_index(i as i32) {
                list.remove(&row);
            }
        }
    }

    *displayed.borrow_mut() = processes.to_vec();

    // Restore the selection by PID: selecting row 0 on every refresh (as this
    // did) moved the highlight away from the process the user had picked.
    if let Some(index) = row_for_pid(processes, previous_pid)
        && let Some(row) = list.row_at_index(index as i32)
    {
        list.select_row(Some(&row));
    }
}

fn update_process_row(
    row: &gtk::ListBoxRow,
    process: &ProcessSummary,
    max_memory_kib: u64,
) -> bool {
    let Some(child) = row.child() else {
        return false;
    };
    let Ok(layout) = child.downcast::<GtkBox>() else {
        return false;
    };
    let Some(c0) = layout.first_child() else {
        return false;
    };
    let Ok(title) = c0.downcast::<Label>() else {
        return false;
    };
    let Some(cp) = title.next_sibling() else {
        return false;
    };
    let Ok(pid_lbl) = cp.downcast::<Label>() else {
        return false;
    };
    let Some(c1) = pid_lbl.next_sibling() else {
        return false;
    };
    let Ok(mem_bar) = c1.downcast::<ProgressBar>() else {
        return false;
    };
    let Some(c2) = mem_bar.next_sibling() else {
        return false;
    };
    let Ok(mem_lbl) = c2.downcast::<Label>() else {
        return false;
    };

    let name = process_label(process);
    if title.text().as_str() != name {
        title.set_text(&name);
    }
    let pid_text = process.pid.to_string();
    if pid_lbl.text().as_str() != pid_text {
        pid_lbl.set_text(&pid_text);
    }

    let mem_frac = process
        .memory_kib
        .map(|v| v as f64 / max_memory_kib.max(1) as f64)
        .unwrap_or(0.0);

    mem_bar.set_fraction(mem_frac.clamp(0.0, 1.0));

    let mem_text = process_memory(process.memory_kib);
    if mem_lbl.text().as_str() != mem_text {
        mem_lbl.set_text(&mem_text);
    }

    // Keep the row's kill button pointed at the process this row now shows:
    // rows are reused across refreshes, so the captured PID would go stale.
    if let Some(widget) = mem_lbl.next_sibling()
        && let Ok(kill) = widget.downcast::<Button>()
    {
        let pid = process.pid.to_string();
        if kill.widget_name().as_str() != pid {
            kill.set_widget_name(&pid);
        }
    }

    true
}

fn process_row(
    process: &ProcessSummary,
    max_memory_kib: u64,
    on_kill_row: &KillRowCallback,
) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("result-row");

    let layout = GtkBox::new(Orientation::Horizontal, 14);
    layout.set_margin_start(crate::ui::GUTTER);
    layout.set_margin_end(crate::ui::GUTTER);
    layout.set_valign(gtk::Align::Center);

    // Process name (monospace, flex-1)
    let title = Label::new(Some(&process_label(process)));
    title.add_css_class("result-title");
    title.add_css_class("process-name");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    layout.append(&title);

    // The PID tells apart the many processes that share a program name.
    let pid = Label::new(Some(&process.pid.to_string()));
    pid.add_css_class("process-pid");
    pid.set_width_chars(7);
    pid.set_xalign(1.0);
    layout.append(&pid);

    // Mini memory usage bar (36×3px, width relative to max in process list).
    // Neutral: the bar compares processes, it does not warn.
    let mem_frac = process
        .memory_kib
        .map(|v| v as f64 / max_memory_kib.max(1) as f64)
        .unwrap_or(0.0);
    let mem_bar = ProgressBar::new();
    mem_bar.add_css_class("process-memory-bar");
    mem_bar.set_fraction(mem_frac.clamp(0.0, 1.0));
    mem_bar.set_show_text(false);
    mem_bar.set_width_request(160);
    // Centred on the row like its label, not pinned to the row's top edge.
    mem_bar.set_valign(gtk::Align::Center);
    layout.append(&mem_bar);

    // MEM
    let mem_text = process_memory(process.memory_kib);
    let mem_lbl = Label::new(Some(&mem_text));
    mem_lbl.add_css_class("process-memory");
    mem_lbl.set_width_chars(8);
    mem_lbl.set_xalign(1.0);
    layout.append(&mem_lbl);

    // Per-row kill: a red "Terminate" on the selected (or hovered) row.
    let kill = Button::builder()
        .label("Terminate")
        .tooltip_text("Terminate this process")
        .build();
    crate::ui::a11y::name(&kill, "Terminate this process", None);
    kill.add_css_class("row-kill-button");
    kill.add_css_class("row-terminate");
    kill.set_widget_name(&process.pid.to_string());
    {
        let on_kill_row = Rc::clone(on_kill_row);
        kill.connect_clicked(move |button| {
            if let Ok(pid) = button.widget_name().parse::<u32>()
                && let Some(callback) = on_kill_row.borrow().as_ref()
            {
                callback(pid);
            }
        });
    }
    layout.append(&kill);

    row.set_child(Some(&layout));
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_footer_counts_processes() {
        assert_eq!(processes_text(1), "1 process");
        assert_eq!(processes_text(503), "503 processes");
    }

    fn process(pid: u32, name: &str) -> ProcessSummary {
        ProcessSummary {
            pid,
            name: name.to_string(),
            memory_kib: Some(1024),
            start_time: Some(1),
        }
    }

    #[test]
    fn metric_details_are_small_and_readable() {
        assert_eq!(gib(32_657 * 1024), "31.9 GiB");
        assert_eq!(gib(3 * 1024 * 1024 * 1024), "3.0 TiB");
        assert_eq!(process_memory(Some(2_300_000)), "2.2 GiB");
        assert_eq!(process_memory(Some(524_288)), "512 MiB");
        assert_eq!(of_total(26_843_546, 65_745_715), "25.6 of 62.7 GiB");
    }

    #[test]
    fn network_rates_share_one_unit() {
        assert_eq!(
            net_figures(0.028, 0.026),
            ("↓ 28".to_string(), "↑ 26".to_string(), "KB/s")
        );
        assert_eq!(
            net_figures(2.5, 0.01),
            ("↓ 2.5".to_string(), "↑ 0.0".to_string(), "MB/s")
        );
        assert_eq!(net_figures(0.0, 0.0).2, "B/s");
    }

    #[test]
    fn process_names_come_from_the_command_line_basename() {
        // comm is cut at 15 characters; the command line is whole.
        assert_eq!(
            process_display_name(
                "Isolated Web Co",
                b"/nix/store/abc-firefox/lib/firefox/firefox\0-contentproc\0tab\0"
            ),
            "firefox"
        );
        assert_eq!(
            process_display_name(".Telegram-wrapp", b"/nix/store/x/bin/.Telegram-wrapped\0"),
            ".Telegram-wrapped"
        );
        // A rewritten argv[0] with its flags packed in.
        assert_eq!(
            process_display_name("chrome", b"/opt/chrome/chrome --type=renderer\0"),
            "chrome"
        );
        // An interpreter shows the script it runs.
        assert_eq!(
            process_display_name("python3", b"/usr/bin/python3\0-u\0/home/u/tools/sync.py\0"),
            "sync.py"
        );
        // Kernel threads and unreadable command lines keep comm.
        assert_eq!(process_display_name("kworker/0:1", b""), "kworker/0:1");
        assert_eq!(process_display_name("kthreadd", b"\0\0"), "kthreadd");
    }

    #[test]
    fn long_process_names_are_ellipsized() {
        let long = "a".repeat(60);
        let name = process_display_name("a", format!("/bin/{long}\0").as_bytes());
        assert_eq!(name.chars().count(), PROCESS_NAME_CHARS);
        assert!(name.ends_with('…'));
    }

    #[test]
    fn metric_rows_use_one_cell_per_column() {
        use crate::services::system_metrics::{DiskRate, MetricsSnapshot, Pressure};
        let mut metrics = MetricsSnapshot::default();
        metrics.pressure.cpu = Some(Pressure {
            some_avg10: 1.5,
            full_avg10: None,
        });
        metrics.disks.push(DiskRate {
            name: "nvme0n1".into(),
            read_bytes_per_sec: 2048.0,
            write_bytes_per_sec: 10.0,
            busy_percent: 3.2,
        });
        let rows = metric_rows(&metrics);
        assert_eq!(rows[0].name, "PSI");
        assert_eq!(rows[0].cells, vec!["CPU 1.5%"]);
        assert_eq!(rows[1].name, "IO");
        assert_eq!(
            rows[1].cells,
            vec!["nvme0n1", "R 2 KB/s", "W 10 B/s", "3% busy"]
        );
        assert!(metric_rows(&MetricsSnapshot::default()).is_empty());
    }

    #[test]
    fn kill_uses_row_pid_not_index() {
        // The rows were painted from this list...
        let displayed = vec![process(41, "editor"), process(42, "browser")];
        // ...while the poller has already published a different order.
        let refreshed = vec![process(43, "compiler"), process(44, "music")];
        let _ = refreshed;

        assert_eq!(
            crate::ui::row_process(&displayed, 1).map(|process| process.pid),
            Some(42),
            "the kill must target the process the row shows"
        );
        assert_eq!(crate::ui::row_process(&displayed, 5).map(|p| p.pid), None);
    }

    #[test]
    fn processes_sort_by_the_chosen_mode() {
        let mut processes = vec![
            ProcessSummary {
                pid: 30,
                name: "zsh".into(),
                memory_kib: Some(10),
                start_time: Some(1),
            },
            ProcessSummary {
                pid: 10,
                name: "firefox".into(),
                memory_kib: Some(300),
                start_time: Some(1),
            },
            ProcessSummary {
                pid: 20,
                name: "alpha".into(),
                memory_kib: Some(50),
                start_time: Some(1),
            },
        ];
        sort_processes(&mut processes, ProcessSort::Memory);
        assert_eq!(
            processes.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![10, 20, 30]
        );
        sort_processes(&mut processes, ProcessSort::Name);
        assert_eq!(
            processes.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![20, 10, 30]
        );
        sort_processes(&mut processes, ProcessSort::Pid);
        assert_eq!(
            processes.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![10, 20, 30]
        );
    }

    #[test]
    fn selection_survives_refresh() {
        let before = vec![process(7, "first"), process(8, "second")];

        assert_eq!(
            row_for_pid(&before, Some(8)),
            Some(1),
            "the selected process keeps its highlight"
        );
        assert_eq!(
            row_for_pid(&before, Some(999)),
            Some(0),
            "a process that exited falls back to the first row"
        );
        assert_eq!(row_for_pid(&[], Some(7)), None);
        assert_eq!(row_for_pid(&before, None), Some(0));
    }
}
