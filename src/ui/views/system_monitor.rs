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

    // ── Resource overview panel ──────────────────────────────────────────────
    let overview = GtkBox::new(Orientation::Vertical, 6);
    overview.set_margin_top(10);
    overview.set_margin_bottom(6);
    overview.set_margin_start(crate::ui::EDGE);
    overview.set_margin_end(crate::ui::EDGE);

    // CPU row
    let cpu_row = GtkBox::new(Orientation::Horizontal, 10);
    let cpu_label = overview_row_label("CPU");
    let load = overview_value_label();
    // 8 mini core bars drawn via Cairo
    let core_values: Rc<RefCell<Vec<f64>>> = Rc::new(RefCell::new(vec![0.0; 8]));
    let core_area = core_bars(&core_values);

    let cpu_spacer = GtkBox::new(Orientation::Horizontal, 0);
    cpu_spacer.set_hexpand(true);

    let load_graph = overview_graph();
    cpu_row.append(&cpu_label);
    cpu_row.append(&load);
    cpu_row.append(&core_area);
    cpu_row.append(&cpu_spacer);
    cpu_row.append(&load_graph.area);
    overview.append(&cpu_row);

    // RAM row — segmented bar (used, then cached)
    let ram_row = GtkBox::new(Orientation::Horizontal, 10);
    let ram_label = overview_row_label("RAM");
    let memory = overview_value_label();
    let memory_bar_vals = Rc::new(RefCell::new((0.0_f64, 0.0_f64)));
    let memory_bar = memory_usage_bar(&memory_bar_vals);
    let memory_graph = overview_graph();
    ram_row.append(&ram_label);
    ram_row.append(&memory);
    ram_row.append(&memory_bar);
    ram_row.append(&memory_graph.area);
    overview.append(&ram_row);

    // Disk row
    let disk_row = GtkBox::new(Orientation::Horizontal, 10);
    let disk_label = overview_row_label("Disk");
    let disk = overview_value_label();
    let disk_bar = ProgressBar::new();
    disk_bar.add_css_class("dashboard-metric-bar");
    disk_bar.set_hexpand(true);
    disk_bar.set_valign(gtk::Align::Center);
    let disk_graph = overview_graph();
    disk_row.append(&disk_label);
    disk_row.append(&disk);
    disk_row.append(&disk_bar);
    disk_row.append(&disk_graph.area);
    overview.append(&disk_row);

    // NET row
    let net_row = GtkBox::new(Orientation::Horizontal, 10);
    let net_label = overview_row_label("Net");
    let net_rx = Label::new(Some("—"));
    net_rx.add_css_class("result-subtitle");
    net_rx.set_xalign(0.0);
    let net_tx = Label::new(Some("—"));
    net_tx.add_css_class("result-subtitle");
    net_tx.set_xalign(0.0);
    net_row.append(&net_label);
    let rx_chip = net_chip("↓", &net_rx);
    let tx_chip = net_chip("↑", &net_tx);
    net_row.append(&rx_chip);
    net_row.append(&tx_chip);
    overview.append(&net_row);

    let metrics = GtkBox::new(Orientation::Vertical, 4);
    overview.append(&metrics);

    let sep_line = gtk::Separator::new(Orientation::Horizontal);
    sep_line.set_margin_top(4);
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

/// Eight mini bars, one per core, drawn with Cairo.
fn core_bars(core_values: &Rc<RefCell<Vec<f64>>>) -> DrawingArea {
    let core_area = DrawingArea::new();
    core_area.set_content_width(8 * 8); // 8 bars × 8px each
    core_area.set_content_height(20);
    core_area.set_valign(gtk::Align::Center);
    {
        let vals = Rc::clone(core_values);
        core_area.set_draw_func(move |area, cr, w, h| {
            let theme = ThemeColors::of(area);
            let data = vals.borrow();
            let bar_w = w as f64 / data.len() as f64;
            for (i, &v) in data.iter().enumerate() {
                let x = i as f64 * bar_w + 1.0;
                let bar_h = (v * h as f64).max(2.0);
                let y = h as f64 - bar_h;
                // bg
                set_source(cr, theme.fg_alpha(0.08));
                cr.rectangle(x, 0.0, bar_w - 2.0, h as f64);
                let _ = cr.fill();
                // Neutral; amber and red only when a core is busy.
                set_source(cr, theme.usage(v, 0.6, 0.8));
                cr.rectangle(x, y, bar_w - 2.0, bar_h);
                let _ = cr.fill();
            }
        });
    }
    core_area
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

/// "CPU", "RAM", "Disk", "Net" at the start of an overview row.
fn overview_row_label(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("metric-label");
    label.set_width_chars(4);
    label.set_xalign(0.0);
    label
}

/// The figure next to an overview row's name.
fn overview_value_label() -> Label {
    let label = Label::new(Some("—"));
    label.add_css_class("metric-value");
    label.set_width_chars(10);
    label.set_xalign(0.0);
    label
}

/// The history sparkline at the end of an overview row.
fn overview_graph() -> MetricGraph {
    let graph = metric_graph();
    graph.area.set_hexpand(false);
    graph.area.set_content_width(120);
    graph.area.set_content_height(34);
    graph.area.set_size_request(120, 34);
    graph.area.set_valign(gtk::Align::Center);
    graph
}

/// A "↓ 1.2 MB/s" chip in the network row.
fn net_chip(arrow: &str, value: &Label) -> GtkBox {
    let chip = GtkBox::new(Orientation::Horizontal, 3);
    chip.add_css_class("stat-chip");
    // A chip is as wide as its text: a child that expands would stretch it
    // across the whole row.
    chip.set_hexpand(false);
    chip.set_halign(gtk::Align::Start);
    let icon = Label::new(Some(arrow));
    icon.add_css_class("result-subtitle");
    chip.append(&icon);
    chip.append(value);
    chip
}

/// The process table's header: its title, the sort button and Kill.
fn process_header() -> (GtkBox, Button, Button) {
    let header = GtkBox::new(Orientation::Horizontal, 6);
    header.set_margin_top(2);
    header.set_margin_bottom(2);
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
    view.load.set_markup(
        &snapshot
            .load_average
            .map(|load| metric_markup(&format!("{load:.2}"), "load average"))
            .unwrap_or("unknown".to_string()),
    );
    let load_fraction = snapshot.load_average.map(load_fraction).unwrap_or_default();
    view.load_bar.set_fraction(load_fraction);
    push_metric_graph(&view.load_graph, load_fraction);
    set_system_monitor_thermal_snapshot(
        view,
        &crate::services::poll_cache::cached_thermal_snapshot(),
    );
    view.memory.set_markup(
        &snapshot
            .memory_used_percent()
            .map(|percent| {
                let used = snapshot.memory_used_kib().unwrap_or_default();
                let total = snapshot.memory_total_kib.unwrap_or_default();
                metric_markup(
                    &format!("{percent:.0}%"),
                    &format!("{} / {}", gib(used), gib(total)),
                )
            })
            .unwrap_or("unknown".to_string()),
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
    let fmt_speed = |v: f64| -> String {
        if v < 0.001 {
            "0 B/s".to_string()
        } else if v < 1.0 {
            format!("{:.0} KB/s", v * 1000.0)
        } else {
            format!("{v:.1} MB/s")
        }
    };
    view.net_rx.set_text(&fmt_speed(rx_mbps));
    view.net_tx.set_text(&fmt_speed(tx_mbps));
    set_metric_lines(
        &view.metrics,
        &crate::services::poll_cache::cached_metrics(),
    );
    view.disk.set_markup(
        &snapshot
            .disk_used_percent()
            .map(|percent| {
                let used = snapshot.disk_used_kib.unwrap_or_default();
                let total = snapshot.disk_total_kib.unwrap_or_default();
                metric_markup(
                    &format!("{percent:.0}%"),
                    &format!("{} / {}", gib(used), gib(total)),
                )
            })
            .unwrap_or("unknown".to_string()),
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
    let grid = gtk::Grid::new();
    grid.set_column_spacing(14);
    grid.set_row_spacing(4);
    for (row, line) in rows.iter().enumerate() {
        let name = Label::new(Some(line.name));
        name.add_css_class("metric-label");
        name.set_width_chars(4);
        name.set_xalign(0.0);
        grid.attach(&name, 0, row as i32, 1, 1);
        for (col, text) in line.cells.iter().enumerate() {
            let cell = Label::new(Some(text));
            cell.add_css_class("result-subtitle");
            cell.set_xalign(0.0);
            cell.set_ellipsize(gtk::pango::EllipsizeMode::End);
            grid.attach(&cell, col as i32 + 1, row as i32, 1, 1);
        }
    }
    container.append(&grid);
}

/// The figure at full size, its detail small and dim beside it: the detail
/// at the figure's size made every row a wall of mono digits.
fn metric_markup(figure: &str, detail: &str) -> String {
    format!(
        "{}  <span font_family=\"Outfit\" size=\"12288\" weight=\"normal\" alpha=\"60%\">{}</span>",
        glib::markup_escape_text(figure),
        glib::markup_escape_text(detail)
    )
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

    let layout = GtkBox::new(Orientation::Horizontal, 7);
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
    mem_bar.set_width_request(36);
    // Centred on the row like its label, not pinned to the row's top edge.
    mem_bar.set_valign(gtk::Align::Center);
    layout.append(&mem_bar);

    // MEM
    let mem_text = process_memory(process.memory_kib);
    let mem_lbl = Label::new(Some(&mem_text));
    mem_lbl.add_css_class("clipboard-time");
    mem_lbl.add_css_class("mono");
    mem_lbl.set_width_chars(6);
    mem_lbl.set_xalign(1.0);
    layout.append(&mem_lbl);

    // Per-row kill: press the stop icon on the row you mean to terminate.
    let kill = Button::builder()
        .icon_name("process-stop-symbolic")
        .tooltip_text("Terminate this process")
        .build();
    crate::ui::a11y::name(&kill, "Terminate this process", None);
    kill.add_css_class("row-kill-button");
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
        let markup = metric_markup("51%", "31.9 / 62.7 GiB");
        assert!(markup.starts_with("51%  <span font_family=\"Outfit\" size=\"12288\""));
        assert!(metric_markup("<b>", "&").contains("&lt;b&gt;"), "escaped");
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
