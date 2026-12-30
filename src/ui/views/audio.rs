use crate::services::audio::{
    AudioDeviceOption, AudioDeviceSnapshot, AudioSnapshot, AudioStreamSnapshot,
};
use gtk::glib;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Image, Label, ListBox, Orientation, ProgressBar};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// How long a slider drag must pause before `wpctl` is told about it (M-8).
const VOLUME_DEBOUNCE: Duration = Duration::from_millis(120);

/// Arms a delayed callback and returns a cancel handle.
type ArmFn = Rc<dyn Fn(Duration, Box<dyn FnOnce()>) -> Box<dyn Fn()>>;
/// Hands a target and a volume percentage to `wpctl`.
type ApplyFn = Rc<dyn Fn(&str, u32)>;
type ShownDevices = Rc<RefCell<Option<Vec<AudioDeviceOption>>>>;
type CancelFn = Box<dyn Fn()>;
type CancelSlot = Rc<RefCell<Option<CancelFn>>>;

/// Applies the newest value of a drag and coalesces the ones in between.
///
/// `connect_value_changed` fires for every step of a drag, and each step used to
/// run `wpctl set-volume` **synchronously on the main thread**: dragging a slider
/// for a second spawned dozens of processes, stalled the UI, and the volume that
/// survived was whichever `wpctl` finished last rather than the value the user
/// released on.
struct VolumeDrag {
    arm: ArmFn,
    apply: ApplyFn,
    cancel: RefCell<Option<CancelFn>>,
}

impl VolumeDrag {
    fn new(arm: ArmFn, apply: ApplyFn) -> Self {
        Self {
            arm,
            apply,
            cancel: RefCell::new(None),
        }
    }

    fn set(&self, target: &str, percent: f64) {
        let percent = percent.round().clamp(0.0, 150.0) as u32;
        let state = DragState {
            pending: Rc::new(RefCell::new(Some((target.to_string(), percent)))),
            cancel: Rc::new(RefCell::new(self.cancel.borrow_mut().take())),
        };
        if let Some(cancel) = state.cancel.borrow_mut().as_ref() {
            cancel();
        }

        let apply = Rc::clone(&self.apply);
        let fire: Box<dyn FnOnce()> = Box::new(move || state.fire(apply));
        *self.cancel.borrow_mut() = Some((self.arm)(VOLUME_DEBOUNCE, fire));
    }
}

/// The part of [`VolumeDrag`] a pending timer needs.
struct DragState {
    pending: Rc<RefCell<Option<(String, u32)>>>,
    cancel: CancelSlot,
}

impl DragState {
    fn fire(&self, apply: ApplyFn) {
        *self.cancel.borrow_mut() = None;
        if let Some((target, percent)) = self.pending.borrow_mut().take() {
            apply(&target, percent);
        }
    }
}

fn glib_timer_arm() -> ArmFn {
    Rc::new(|delay: Duration, fire: Box<dyn FnOnce()>| {
        let source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let slot = Rc::clone(&source);
        let id = glib::timeout_add_local_once(delay, move || {
            *slot.borrow_mut() = None;
            fire();
        });
        *source.borrow_mut() = Some(id);
        Box::new(move || {
            if let Some(id) = source.borrow_mut().take() {
                id.remove();
            }
        })
    })
}

/// `wpctl args` with the poller's timeout; a non-zero exit is an error.
fn run_wpctl(args: &[&str]) -> std::io::Result<()> {
    let run = crate::process::run_tool(
        std::process::Command::new("wpctl").args(args),
        crate::process::TOOL_TIMEOUT,
    )?;
    if run.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("wpctl {}", run.status)))
    }
}

/// Hand the volume to `wpctl` off the main thread -- `status()` blocks until
/// `wpctl` exits, which used to freeze the UI for the duration.
fn apply_default_volume(target: &str, percent: u32) {
    let target = target.to_string();
    crate::ui::worker::spawn_blocking_then(
        move || {
            run_wpctl(&["set-volume", &target, &format!("{percent}%")])
                .err()
                .map(|error| format!("Could not set the volume: {error}"))
        },
        |failure| {
            if let Some(reason) = failure {
                crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &reason);
            }
        },
    );
}

#[derive(Clone)]
pub struct AudioView {
    pub root: GtkBox,
    pub output_name: Label,
    pub output_volume: Label,
    pub output_bar: ProgressBar,
    pub input_name: Label,
    pub input_volume: Label,
    pub input_bar: ProgressBar,
    pub streams_list: ListBox,
    pub mute_output: Button,
    pub mute_input: Button,
    pub output_devices: ListBox,
    pub input_devices: ListBox,
    pub output_scale: gtk::Scale,
    pub input_scale: gtk::Scale,
    /// Device list and volume row of each section; hidden with no device.
    output_controls: GtkBox,
    input_controls: GtkBox,
    /// Shown in place of the controls when the section has no device.
    output_empty: GtkBox,
    input_empty: GtkBox,
    /// The devices each list was built from, so a poll that changed only a
    /// volume leaves the rows (and the selection) alone.
    output_shown: ShownDevices,
    input_shown: ShownDevices,
    /// Set while we push real volumes into the scales so their value-changed
    /// handlers don't fire `wpctl set-volume` back at the device.
    suppress_volume_cb: Rc<Cell<bool>>,
}

impl AudioView {
    /// Whether either section has a device to move through or activate.
    /// `get_visible`, not `is_visible`: the latter also needs every parent
    /// shown, so it is false while the Audio page is not on screen yet.
    pub fn has_devices(&self) -> bool {
        self.output_controls.get_visible() || self.input_controls.get_visible()
    }

    /// Calls `f` whenever a section gains or loses its controls, so whatever
    /// depends on [`Self::has_devices`] (the footer hints) can follow.
    pub fn connect_devices_changed(&self, f: impl Fn() + Clone + 'static) {
        for controls in [&self.output_controls, &self.input_controls] {
            let f = f.clone();
            controls.connect_visible_notify(move |_| f());
        }
    }
}

pub fn audio_view(snapshot: &AudioSnapshot) -> AudioView {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);

    // ── Output section ───────────────────────────────────────────────────────
    root.append(&super::section_header("Output"));

    let suppress_volume_cb = Rc::new(Cell::new(false));

    let output_devices = ListBox::new();
    output_devices.add_css_class("results-list");
    output_devices.set_activate_on_single_click(true);
    // Populated from the real device list in set_audio_snapshot.
    let output_controls = GtkBox::new(Orientation::Vertical, 0);
    output_controls.append(&output_devices);
    root.append(&output_controls);
    let output_empty = crate::ui::empty_state::empty_state(
        "audio-speakers-symbolic",
        "No output device",
        "Connect speakers or headphones",
    );
    root.append(&output_empty);

    let output_name = Label::new(Some("Built-in speakers"));
    output_name.add_css_class("result-subtitle");
    output_name.set_visible(false); // used for data binding

    // Volume row: mute btn + GtkScale + value
    let vol_row = GtkBox::new(Orientation::Horizontal, 10);
    vol_row.set_margin_start(crate::ui::EDGE);
    vol_row.set_margin_end(crate::ui::EDGE);
    vol_row.set_margin_top(4);
    vol_row.set_margin_bottom(8);

    let mute_output = Button::from_icon_name(mute_icon(MuteKind::Output, false));
    mute_output.add_css_class("mute-tile");
    mute_output.set_tooltip_text(Some("Toggle mute"));
    crate::ui::a11y::name(&mute_output, mute_name(MuteKind::Output, false), None);
    mute_output.set_valign(gtk::Align::Center);

    let sink_drag = Rc::new(VolumeDrag::new(
        glib_timer_arm(),
        Rc::new(apply_default_volume),
    ));
    let output_bar_scale = gtk::Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    output_bar_scale.set_draw_value(false);
    crate::ui::a11y::name(&output_bar_scale, "Output volume", None);
    output_bar_scale.set_hexpand(true);
    {
        let suppress = Rc::clone(&suppress_volume_cb);
        let sink_drag = Rc::clone(&sink_drag);
        output_bar_scale.connect_value_changed(move |scale| {
            if suppress.get() {
                return;
            }
            sink_drag.set("@DEFAULT_AUDIO_SINK@", scale.value());
        });
    }

    let output_volume = Label::new(Some("65%"));
    output_volume.add_css_class("audio-volume-value");
    output_volume.set_width_chars(5);
    output_volume.set_xalign(1.0);

    vol_row.append(&mute_output);
    vol_row.append(&output_bar_scale);
    vol_row.append(&output_volume);
    output_controls.append(&vol_row);

    // ── Input section ────────────────────────────────────────────────────────
    root.append(&super::section_header("Input"));

    let input_devices = ListBox::new();
    input_devices.add_css_class("results-list");
    input_devices.set_activate_on_single_click(true);
    // Populated from the real device list in set_audio_snapshot.
    let input_controls = GtkBox::new(Orientation::Vertical, 0);
    input_controls.append(&input_devices);
    root.append(&input_controls);
    let input_empty = crate::ui::empty_state::empty_state(
        "audio-input-microphone-symbolic",
        "No input device",
        "Connect a microphone",
    );
    root.append(&input_empty);

    let input_name = Label::new(Some("Built-in microphone"));
    input_name.add_css_class("result-subtitle");
    input_name.set_visible(false);

    let in_vol_row = GtkBox::new(Orientation::Horizontal, 10);
    in_vol_row.set_margin_start(crate::ui::EDGE);
    in_vol_row.set_margin_end(crate::ui::EDGE);
    in_vol_row.set_margin_top(4);

    let mute_input = Button::from_icon_name(mute_icon(MuteKind::Input, false));
    mute_input.add_css_class("mute-tile");
    mute_input.set_tooltip_text(Some("Toggle microphone mute"));
    crate::ui::a11y::name(&mute_input, mute_name(MuteKind::Input, false), None);
    mute_input.set_valign(gtk::Align::Center);

    let source_drag = Rc::new(VolumeDrag::new(
        glib_timer_arm(),
        Rc::new(apply_default_volume),
    ));
    let input_bar_scale = gtk::Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    input_bar_scale.set_draw_value(false);
    crate::ui::a11y::name(&input_bar_scale, "Microphone volume", None);
    input_bar_scale.set_hexpand(true);
    {
        let suppress = Rc::clone(&suppress_volume_cb);
        let source_drag = Rc::clone(&source_drag);
        input_bar_scale.connect_value_changed(move |scale| {
            if suppress.get() {
                return;
            }
            source_drag.set("@DEFAULT_AUDIO_SOURCE@", scale.value());
        });
    }

    let input_volume = Label::new(Some("80%"));
    input_volume.add_css_class("audio-volume-value");
    input_volume.set_width_chars(5);
    input_volume.set_xalign(1.0);

    in_vol_row.append(&mute_input);
    in_vol_row.append(&input_bar_scale);
    in_vol_row.append(&input_volume);
    input_controls.append(&in_vol_row);

    // ── App streams ─────────────────────────────────────────────────────────
    // PipeWire per-application streams are intentionally not shown (they clutter
    // the view and aren't part of the target design). Kept for struct/data compat.
    let streams_list = super::results_list();
    streams_list.set_visible(false);

    // Compat fields: output_bar / input_bar as ProgressBar for snapshot update
    let output_bar = ProgressBar::new();
    output_bar.set_visible(false);
    let input_bar = ProgressBar::new();
    input_bar.set_visible(false);

    let view = AudioView {
        root,
        output_name,
        output_volume,
        output_bar,
        input_name,
        input_volume,
        input_bar,
        streams_list,
        mute_output,
        mute_input,
        output_devices,
        input_devices,
        output_scale: output_bar_scale,
        input_scale: input_bar_scale,
        output_controls,
        input_controls,
        output_empty,
        input_empty,
        output_shown: ShownDevices::default(),
        input_shown: ShownDevices::default(),
        suppress_volume_cb,
    };
    {
        let view_c = view.clone();
        view.output_devices.connect_row_activated(move |_, row| {
            if let Some(id_str) = row.widget_name().strip_prefix("audio_dev:")
                && let Ok(id) = id_str.parse::<u32>()
            {
                activate_audio_device_by_id(&view_c, id);
            }
        });
    }
    {
        let view_c = view.clone();
        view.input_devices.connect_row_activated(move |_, row| {
            if let Some(id_str) = row.widget_name().strip_prefix("audio_dev:")
                && let Ok(id) = id_str.parse::<u32>()
            {
                activate_audio_device_by_id(&view_c, id);
            }
        });
    }
    set_audio_snapshot(&view, snapshot);
    view
}

pub fn set_audio_snapshot(view: &AudioView, snapshot: &AudioSnapshot) {
    set_audio_device(
        &view.output_name,
        &view.output_volume,
        &view.output_bar,
        snapshot.output.as_ref(),
        "Output device unavailable",
    );
    set_audio_device(
        &view.input_name,
        &view.input_volume,
        &view.input_bar,
        snapshot.input.as_ref(),
        "Input device unavailable",
    );

    // Real device lists (click a row to make it the default device).
    populate_audio_device_list(
        &view.output_shown,
        &view.output_devices,
        &snapshot.output_devices,
        MuteKind::Output,
    );
    populate_audio_device_list(
        &view.input_shown,
        &view.input_devices,
        &snapshot.input_devices,
        MuteKind::Input,
    );

    // No device: one empty state instead of a list, a slider and a "--".
    let show_output =
        section_has_controls(snapshot.output_devices.len(), snapshot.output.is_some());
    let show_input = section_has_controls(snapshot.input_devices.len(), snapshot.input.is_some());
    view.output_controls.set_visible(show_output);
    view.output_empty.set_visible(!show_output);
    view.input_controls.set_visible(show_input);
    view.input_empty.set_visible(!show_input);

    // A slider without a device does nothing: show it as such.
    view.output_scale.set_sensitive(snapshot.output.is_some());
    view.input_scale.set_sensitive(snapshot.input.is_some());
    view.mute_output.set_sensitive(snapshot.output.is_some());
    view.mute_input.set_sensitive(snapshot.input.is_some());
    for (button, kind, device) in [
        (&view.mute_output, MuteKind::Output, &snapshot.output),
        (&view.mute_input, MuteKind::Input, &snapshot.input),
    ] {
        let muted = device.as_ref().is_some_and(|d| d.muted);
        button.set_icon_name(mute_icon(kind, muted));
        crate::ui::a11y::name(button, mute_name(kind, muted), None);
    }

    // Reflect real volumes on the sliders without re-triggering set-volume.
    view.suppress_volume_cb.set(true);
    if let Some(output) = snapshot.output.as_ref() {
        view.output_scale.set_value(output.volume_percent as f64);
    }
    if let Some(input) = snapshot.input.as_ref() {
        view.input_scale.set_value(input.volume_percent as f64);
    }
    view.suppress_volume_cb.set(false);

    set_audio_stream_rows(&view.streams_list, &snapshot.streams);
}

/// Toggle mute of a default device from the mixer's buttons (R4.3): `wpctl`
/// runs on a worker, the view repaints from the fresh snapshot, and a failure
/// is a toast, not a frozen loop or silence.
pub fn toggle_default_mute(view: &AudioView, target: &'static str) {
    let view = view.clone();
    crate::ui::worker::spawn_blocking_then(
        move || {
            let failure = match crate::services::audio::toggle_mute(target) {
                Ok(()) => None,
                Err(reason) => Some(format!("Could not change mute: {reason}")),
            };
            (failure, crate::services::audio::audio_snapshot())
        },
        move |(failure, snapshot)| {
            if let Some(reason) = failure {
                crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &reason);
            }
            set_audio_snapshot(&view, &snapshot);
        },
    );
}

pub fn activate_audio_device_by_id(view: &AudioView, id: u32) {
    let view = view.clone();
    crate::ui::worker::spawn_blocking_then(
        move || {
            let failure = run_wpctl(&["set-default", &id.to_string()])
                .err()
                .map(|error| format!("Could not switch the audio device: {error}"));
            (failure, crate::services::audio::audio_snapshot())
        },
        move |(failure, snapshot)| {
            // R3.2/R9.4: a failed switch is reported, not swallowed; the
            // snapshot still refreshes so the list shows the real default.
            if let Some(reason) = failure {
                crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &reason);
            }
            set_audio_snapshot(&view, &snapshot);
        },
    );
}

/// R2.10: does keyboard focus sit inside this widget (or on it)?
fn focus_is_within(window: &gtk::ApplicationWindow, widget: &impl IsA<gtk::Widget>) -> bool {
    let widget = widget.as_ref();
    gtk::prelude::RootExt::focus(window)
        .is_some_and(|focused| &focused == widget || widget.is_ancestor(&focused))
}

/// R2.10: the output device list is the default; focus moves to the input
/// list with Tab, and Up/Down must move the list the user is actually in.
pub fn audio_device_list_has_focus(window: &gtk::ApplicationWindow, view: &AudioView) -> bool {
    focus_is_within(window, &view.input_devices)
}

fn focused_device_list<'a>(window: &gtk::ApplicationWindow, view: &'a AudioView) -> &'a ListBox {
    if focus_is_within(window, &view.input_devices) {
        &view.input_devices
    } else {
        &view.output_devices
    }
}

/// R2.10: move the selection in whichever device list holds focus.
pub fn move_audio_device_selection(window: &gtk::ApplicationWindow, view: &AudioView, delta: i32) {
    super::move_selection(focused_device_list(window, view), delta);
}

/// R2.13: PageUp/PageDown move the focused device list by a screenful.
pub fn move_audio_device_selection_by_page(
    window: &gtk::ApplicationWindow,
    view: &AudioView,
    direction: i32,
) {
    super::move_selection_by_page(focused_device_list(window, view), direction);
}

/// R2.13: Home/End jump to the first/last device in the focused list.
pub fn move_audio_device_selection_to_edge(
    window: &gtk::ApplicationWindow,
    view: &AudioView,
    last: bool,
) {
    super::move_selection_to_edge(focused_device_list(window, view), last);
}

/// R2.10: Tab swaps focus between the output and input device lists.
pub fn toggle_audio_device_list_focus(window: &gtk::ApplicationWindow, view: &AudioView) -> bool {
    let target = if focus_is_within(window, &view.output_devices) {
        &view.input_devices
    } else {
        &view.output_devices
    };
    if target.selected_row().is_none() {
        let first = target.row_at_index(0).filter(|row| row.is_selectable());
        if let Some(row) = first {
            target.select_row(Some(&row));
        }
    }
    target.grab_focus()
}

pub fn activate_selected_audio_device(window: &gtk::ApplicationWindow, view: &AudioView) {
    let primary = focused_device_list(window, view);
    let secondary = if std::ptr::eq(primary, &view.input_devices) {
        &view.output_devices
    } else {
        &view.input_devices
    };
    let selected = |list: &ListBox| list.selected_row().and_then(|row| row_device_id(&row));
    let has_rows = primary.row_at_index(0).is_some() || secondary.row_at_index(0).is_some();
    match enter_target(selected(primary), selected(secondary), has_rows) {
        EnterTarget::Device(id) => activate_audio_device_by_id(view, id),
        EnterTarget::Mute if view.mute_output.is_sensitive() => view.mute_output.emit_clicked(),
        EnterTarget::Mute | EnterTarget::Nothing => {}
    }
}

#[derive(Debug, PartialEq, Eq)]
enum EnterTarget {
    Device(u32),
    Mute,
    Nothing,
}

/// What Enter does: the focused list's device, else the other list's. It mutes
/// only when there is no device row at all, never because the selected one is
/// gone.
fn enter_target(focused: Option<u32>, other: Option<u32>, has_rows: bool) -> EnterTarget {
    match focused.or(other) {
        Some(id) => EnterTarget::Device(id),
        None if has_rows => EnterTarget::Nothing,
        None => EnterTarget::Mute,
    }
}

fn row_device_id(row: &gtk::ListBoxRow) -> Option<u32> {
    row.widget_name().strip_prefix("audio_dev:")?.parse().ok()
}

/// The row to select in a rebuilt list: the same device, else the default one,
/// else the first. `None` when nothing was selected before.
fn reselect(previous: Option<u32>, devices: &[AudioDeviceOption]) -> Option<usize> {
    let previous = previous?;
    devices
        .iter()
        .position(|device| device.id == Some(previous))
        .or_else(|| devices.iter().position(|device| device.is_default))
        .or_else(|| (!devices.is_empty()).then_some(0))
}

/// Fill a device ListBox from real devices; clicking a row sets it as the
/// system default (`wpctl set-default <id>`) and repopulates from a fresh
/// snapshot gathered off the main thread. Unchanged devices keep their rows;
/// a rebuild keeps the selection and the focus.
fn populate_audio_device_list(
    shown: &ShownDevices,
    list: &ListBox,
    devices: &[AudioDeviceOption],
    kind: MuteKind,
) {
    if shown.borrow().as_deref() == Some(devices) {
        return;
    }
    *shown.borrow_mut() = Some(devices.to_vec());
    let previous = list.selected_row().and_then(|row| row_device_id(&row));
    let had_focus = list.has_focus() || list.focus_child().is_some();

    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    // With no devices the whole section shows an empty state instead.
    if devices.is_empty() {
        return;
    }

    for device in devices {
        let row = audio_device_row(&device.name, device.is_default, kind);
        if let Some(id) = device.id {
            row.set_widget_name(&format!("audio_dev:{id}"));
            let row_weak = row.downgrade();
            let gesture = gtk::GestureClick::new();
            gesture.connect_released(move |gesture, _, _, _| {
                // Claimed, so the list's own single-click activation (it
                // sees the same release after the row) does not run the
                // row a second time.
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(r) = row_weak.upgrade() {
                    r.activate();
                }
            });
            row.add_controller(gesture);
        }
        list.append(&row);
    }

    let selected = reselect(previous, devices).and_then(|index| list.row_at_index(index as i32));
    if let Some(row) = &selected {
        list.select_row(Some(row));
    }
    if had_focus {
        match selected {
            Some(row) => row.grab_focus(),
            None => list.grab_focus(),
        };
    }
}

#[derive(Clone, Copy)]
enum MuteKind {
    Output,
    Input,
}

/// What a press of the mute button does now: the icon alone shows the state.
fn mute_name(kind: MuteKind, muted: bool) -> &'static str {
    match (kind, muted) {
        (MuteKind::Output, false) => "Mute output",
        (MuteKind::Output, true) => "Unmute output",
        (MuteKind::Input, false) => "Mute microphone",
        (MuteKind::Input, true) => "Unmute microphone",
    }
}

/// Symbolic icon of a mute button for the device's current state.
fn mute_icon(kind: MuteKind, muted: bool) -> &'static str {
    match (kind, muted) {
        (MuteKind::Output, false) => "audio-volume-high-symbolic",
        (MuteKind::Output, true) => "audio-volume-muted-symbolic",
        (MuteKind::Input, false) => "microphone-sensitivity-high-symbolic",
        (MuteKind::Input, true) => "microphone-sensitivity-muted-symbolic",
    }
}

/// Whether a section shows its list and slider (a device exists) or the
/// empty state (nothing to list and no default to control).
fn section_has_controls(device_count: usize, has_default: bool) -> bool {
    device_count > 0 || has_default
}

/// A device's glyph: headphones by name, else speakers; a microphone for an
/// input.
fn device_icon(name: &str, kind: MuteKind) -> &'static str {
    match kind {
        MuteKind::Input => "audio-input-microphone-symbolic",
        MuteKind::Output if name.to_lowercase().contains("headphone") => "audio-headset-symbolic",
        MuteKind::Output => "audio-speakers-symbolic",
    }
}

/// A device's second line: "Default output" / "Default input" / "Available".
fn device_subtitle(active: bool, kind: MuteKind) -> &'static str {
    match (active, kind) {
        (true, MuteKind::Output) => "Default output",
        (true, MuteKind::Input) => "Default input",
        (false, _) => "Available",
    }
}

/// Direction C: the device's glyph on a tile, its name over its role, and an
/// accent check on the default one.
fn audio_device_row(name: &str, active: bool, kind: MuteKind) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("result-row");

    let layout = GtkBox::new(Orientation::Horizontal, 12);
    layout.set_margin_start(crate::ui::GUTTER);
    layout.set_margin_end(crate::ui::GUTTER);
    layout.set_valign(gtk::Align::Center);

    layout.append(&crate::ui::widgets::row_icon(
        device_icon(name, kind),
        name,
        32,
    ));

    let text = GtkBox::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let label = Label::new(Some(name));
    label.add_css_class("result-title");
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&label);
    let sub = Label::new(Some(device_subtitle(active, kind)));
    sub.add_css_class("result-subtitle");
    sub.set_xalign(0.0);
    text.append(&sub);
    layout.append(&text);

    if active {
        let check = crate::ui::widgets::check_glyph(18, "device-check");
        crate::ui::a11y::name(&check, "Default device", None);
        layout.append(&check);
    }

    row.set_child(Some(&layout));
    row
}

fn set_audio_device(
    name: &Label,
    volume: &Label,
    bar: &ProgressBar,
    device: Option<&AudioDeviceSnapshot>,
    empty: &str,
) {
    let Some(device) = device else {
        name.set_text(empty);
        volume.set_text("--");
        bar.set_fraction(0.0);
        return;
    };

    name.set_text(device.name.as_deref().unwrap_or("Default device"));
    let muted = if device.muted { " muted" } else { "" };
    volume.set_text(&format!("{}%{muted}", device.volume_percent));
    bar.set_fraction((device.volume_percent as f64 / 100.0).clamp(0.0, 1.0));
}

fn set_audio_stream_rows(list: &ListBox, streams: &[AudioStreamSnapshot]) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    if streams.is_empty() {
        list.append(&super::secondary_action_row(
            "dialog-information-symbolic",
            "No active application streams",
        ));
        return;
    }

    for stream in streams {
        list.append(&audio_stream_row(stream));
    }
}

fn audio_stream_row(stream: &AudioStreamSnapshot) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("result-row");

    let layout = GtkBox::new(Orientation::Horizontal, 10);
    layout.set_margin_top(8);
    layout.set_margin_bottom(8);
    layout.set_margin_start(10);
    layout.set_margin_end(10);

    let icon = Image::from_icon_name("audio-volume-medium-symbolic");
    icon.set_pixel_size(20);
    icon.add_css_class("result-icon");
    layout.append(&icon);

    let text = GtkBox::new(Orientation::Vertical, 4);
    text.set_hexpand(true);

    let title = Label::new(Some(&stream.name));
    title.add_css_class("result-title");
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&title);

    let subtitle = stream
        .id
        .map(|id| format!("stream {id}"))
        .unwrap_or("application stream".to_string());
    let subtitle = Label::new(Some(&subtitle));
    subtitle.add_css_class("result-subtitle");
    subtitle.set_xalign(0.0);
    text.append(&subtitle);

    let bar = ProgressBar::new();
    bar.set_show_text(false);
    bar.set_fraction(
        stream
            .volume_percent
            .map(|value| value as f64 / 100.0)
            .unwrap_or_default()
            .clamp(0.0, 1.0),
    );
    text.append(&bar);

    let volume = stream
        .volume_percent
        .map(|value| format!("{value}%"))
        .unwrap_or("--".to_string());
    let volume = Label::new(Some(if stream.muted { "muted" } else { &volume }));
    volume.add_css_class("audio-volume-value");

    layout.append(&text);
    layout.append(&volume);
    row.set_child(Some(&layout));
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    type Fires = Rc<RefCell<Vec<Rc<RefCell<Option<Box<dyn FnOnce()>>>>>>>;
    type Applied = Rc<RefCell<Vec<(String, u32)>>>;

    /// A fake timer: callbacks run only when the test asks, and cancelling drops
    /// them the way `glib::SourceId::remove` does.
    fn fake_timer() -> (ArmFn, Fires) {
        let fires: Fires = Rc::new(RefCell::new(Vec::new()));
        let arm: ArmFn = {
            let fires = Rc::clone(&fires);
            Rc::new(move |_delay, fire| {
                let slot = Rc::new(RefCell::new(Some(fire)));
                fires.borrow_mut().push(Rc::clone(&slot));
                Box::new(move || drop(slot.borrow_mut().take()))
            })
        };
        (arm, fires)
    }

    fn fire_all(fires: &Fires) {
        for slot in std::mem::take(&mut *fires.borrow_mut()) {
            if let Some(fire) = slot.borrow_mut().take() {
                fire();
            }
        }
    }

    fn recorder() -> (ApplyFn, Applied) {
        let applied: Applied = Rc::new(RefCell::new(Vec::new()));
        let apply = {
            let applied = Rc::clone(&applied);
            Rc::new(move |target: &str, percent: u32| {
                applied.borrow_mut().push((target.to_string(), percent));
            })
        };
        (apply, applied)
    }

    #[test]
    fn mute_buttons_use_symbolic_icons_for_each_state() {
        assert_eq!(
            mute_icon(MuteKind::Output, false),
            "audio-volume-high-symbolic"
        );
        assert_eq!(
            mute_icon(MuteKind::Output, true),
            "audio-volume-muted-symbolic"
        );
        assert_eq!(
            mute_icon(MuteKind::Input, false),
            "microphone-sensitivity-high-symbolic"
        );
        assert_eq!(
            mute_icon(MuteKind::Input, true),
            "microphone-sensitivity-muted-symbolic"
        );
    }

    #[test]
    fn a_device_row_says_its_role() {
        assert_eq!(device_subtitle(true, MuteKind::Output), "Default output");
        assert_eq!(device_subtitle(true, MuteKind::Input), "Default input");
        assert_eq!(device_subtitle(false, MuteKind::Output), "Available");
        assert_eq!(
            device_icon("USB headphones", MuteKind::Output),
            "audio-headset-symbolic"
        );
        assert_eq!(
            device_icon("Built-in speakers", MuteKind::Output),
            "audio-speakers-symbolic"
        );
    }

    #[test]
    fn a_section_without_devices_shows_the_empty_state() {
        assert!(!section_has_controls(0, false));
        assert!(section_has_controls(2, false));
        assert!(section_has_controls(0, true));
    }

    fn device(id: u32, is_default: bool) -> AudioDeviceOption {
        AudioDeviceOption {
            id: Some(id),
            name: format!("device {id}"),
            is_default,
        }
    }

    #[test]
    fn a_rebuilt_list_keeps_the_selected_device() {
        let devices = [device(5, false), device(9, true), device(7, false)];
        assert_eq!(reselect(Some(7), &devices), Some(2));
        assert_eq!(reselect(Some(4), &devices), Some(1), "gone: the default");
        assert_eq!(reselect(Some(4), &[device(5, false)]), Some(0));
        assert_eq!(reselect(Some(4), &[]), None);
        assert_eq!(reselect(None, &devices), None);
    }

    #[test]
    fn enter_mutes_only_when_there_are_no_device_rows() {
        assert_eq!(enter_target(Some(3), Some(4), true), EnterTarget::Device(3));
        assert_eq!(enter_target(None, Some(4), true), EnterTarget::Device(4));
        assert_eq!(enter_target(None, None, true), EnterTarget::Nothing);
        assert_eq!(enter_target(None, None, false), EnterTarget::Mute);
    }

    #[test]
    fn a_drag_applies_only_the_last_value() {
        let (arm, fires) = fake_timer();
        let (apply, applied) = recorder();
        let drag = VolumeDrag::new(arm, apply);

        for value in [10.0, 20.0, 30.0, 42.0] {
            drag.set("@DEFAULT_AUDIO_SINK@", value);
        }
        assert!(applied.borrow().is_empty(), "nothing runs mid-drag");

        fire_all(&fires);

        assert_eq!(
            applied.borrow().as_slice(),
            [("@DEFAULT_AUDIO_SINK@".to_string(), 42)],
            "only the value the drag ended on reaches wpctl"
        );
    }

    #[test]
    fn one_gesture_means_one_wpctl_call_per_sink() {
        let (arm, fires) = fake_timer();
        let (apply, applied) = recorder();
        let drag = VolumeDrag::new(arm, apply);

        drag.set("@DEFAULT_AUDIO_SINK@", 60.0);
        fire_all(&fires);
        drag.set("@DEFAULT_AUDIO_SINK@", 80.0);
        drag.set("@DEFAULT_AUDIO_SINK@", 90.0);
        fire_all(&fires);

        assert_eq!(
            applied.borrow().as_slice(),
            [
                ("@DEFAULT_AUDIO_SINK@".to_string(), 60),
                ("@DEFAULT_AUDIO_SINK@".to_string(), 90),
            ]
        );
    }

    #[test]
    fn the_percent_is_clamped() {
        let (arm, fires) = fake_timer();
        let (apply, applied) = recorder();
        let drag = VolumeDrag::new(arm, apply);

        drag.set("@DEFAULT_AUDIO_SOURCE@", 200.0);
        drag.set("@DEFAULT_AUDIO_SOURCE@", -5.0);
        fire_all(&fires);

        assert_eq!(
            applied.borrow().as_slice(),
            [("@DEFAULT_AUDIO_SOURCE@".to_string(), 0)],
            "out-of-range values are clamped, not dropped"
        );
    }
}
