//! Lightweight on-screen-display popups rendered as their own focus-less
//! layer-shell surface, independent of the launcher window. Used for
//! the keyboard-layout pill, volume/brightness levels and notification toasts.

use std::cell::RefCell;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Application, Box as GtkBox, Button, Label, Orientation, Revealer, Window};
use gtk::{gio, glib};

/// How long the pill stays fully shown before it fades out.
const VISIBLE_MS: u64 = 850;
/// Fade in/out duration (also the GtkRevealer crossfade time).
const FADE_MS: u32 = 200;

/// Refuse to load an icon file larger than this. The path is confined to the
/// icon directories, but a large file there would still freeze decode (N-7).
const MAX_ICON_BYTES: u64 = 512 * 1024;

// No GTK call that can emit a signal runs while an OSD cell is borrowed
// (showing, hiding and revealing do, and a handler may borrow the same cell):
// take clones of the widgets, release the borrow, then call GTK.

/// Build the cached OSD if there is none, apply `update` to its state and
/// return a clone to work on. `build` runs with the cell free too.
fn update_cached<T: Clone>(
    cell: &'static std::thread::LocalKey<RefCell<Option<T>>>,
    build: impl FnOnce() -> T,
    update: impl FnOnce(&mut T),
) -> Option<T> {
    let built = cell.with(|cell| cell.borrow().is_none()).then(build);
    cell.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(built) = built {
            *slot = Some(built);
        }
        let osd = slot.as_mut()?;
        update(osd);
        Some(osd.clone())
    })
}

/// A clone of the cached OSD, if `wanted` holds for it.
fn cached_if<T: Clone>(
    cell: &'static std::thread::LocalKey<RefCell<Option<T>>>,
    wanted: impl FnOnce(&T) -> bool,
) -> Option<T> {
    cell.with(|cell| cell.borrow().as_ref().filter(|osd| wanted(osd)).cloned())
}

#[derive(Clone)]
struct Osd {
    window: Window,
    label: Label,
    revealer: Revealer,
    /// Bumped on every show so stale dismiss timers from earlier shows no-op.
    generation: u64,
}

thread_local! {
    static LAYOUT_OSD: RefCell<Option<Osd>> = const { RefCell::new(None) };
}

/// Flash a centered pill with the given keyboard-layout code (e.g. "RU").
/// Reuses a single surface, so rapid layout switches just refresh the text and
/// restart the timer instead of stacking windows.
pub fn show_layout_osd(app: &Application, code: &str) {
    let code = code.trim();
    if code.is_empty() {
        return;
    }

    let Some(osd) = update_cached(
        &LAYOUT_OSD,
        || build_osd(app),
        |osd| osd.generation = osd.generation.wrapping_add(1),
    ) else {
        return;
    };
    let generation = osd.generation;
    osd.label.set_text(&code.to_uppercase());
    osd.window.set_visible(true);
    osd.revealer.set_reveal_child(true);

    // Fade out after the dwell time, then hide once the crossfade finished —
    // but only if no newer show has happened in the meantime.
    glib::timeout_add_local_once(Duration::from_millis(VISIBLE_MS), move || {
        let Some(osd) = cached_if(&LAYOUT_OSD, |osd| osd.generation == generation) else {
            return;
        };
        osd.revealer.set_reveal_child(false);
        glib::timeout_add_local_once(Duration::from_millis(FADE_MS as u64 + 40), move || {
            if let Some(osd) = cached_if(&LAYOUT_OSD, |osd| osd.generation == generation) {
                osd.window.set_visible(false);
            }
        });
    });
}

fn build_osd(app: &Application) -> Osd {
    let window = Window::builder()
        .application(app)
        .decorated(false)
        .resizable(false)
        .build();
    window.add_css_class("osd-window");
    keep_cached(&window, || LAYOUT_OSD.with(drop_cached));
    super::layer_shell::configure_osd(&window);

    let label = Label::new(None);
    label.add_css_class("osd-pill-label");

    let pill = GtkBox::new(Orientation::Horizontal, 0);
    pill.add_css_class("osd-pill");
    pill.set_halign(Align::Center);
    pill.set_valign(Align::Center);
    pill.append(&label);

    let revealer = Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(FADE_MS)
        .reveal_child(false)
        .child(&pill)
        .build();

    window.set_child(Some(&revealer));

    Osd {
        window,
        label,
        revealer,
        generation: 0,
    }
}

/// Closing a cached OSD must hide it, not destroy it: the thread-local cache
/// keeps pointing at the window and the next show would resurrect a dead
/// widget (G5). If the window is destroyed anyway (the application quitting,
/// `destroy_cached_windows`), `reset` empties the cache so the next show
/// builds a fresh one.
fn keep_cached(window: &Window, reset: impl Fn() + 'static) {
    window.connect_close_request(|window| {
        window.set_visible(false);
        glib::Propagation::Stop
    });
    window.connect_destroy(move |_| reset());
}

/// Empty a cache slot. `try_borrow_mut`: a destroy that arrives while the slot
/// is borrowed (a show in progress) leaves the stale entry for the next
/// `destroy_cached_windows`/show to replace instead of panicking.
fn drop_cached<T>(cell: &RefCell<Option<T>>) {
    let taken = cell.try_borrow_mut().ok().and_then(|mut slot| slot.take());
    // Dropped here, after the borrow ended.
    drop(taken);
}

/// Non-daemon mode: when the launcher is gone nothing else should keep the
/// process alive, and the cached OSD windows are registered with the
/// application (G6). Destroy them so GTK can exit.
pub fn destroy_cached_windows() {
    fn destroy<T>(cell: &RefCell<Option<T>>, window: impl Fn(&T) -> Window) {
        let taken = cell.try_borrow_mut().ok().and_then(|mut slot| slot.take());
        if let Some(osd) = taken {
            window(&osd).destroy();
        }
    }
    LAYOUT_OSD.with(|cell| destroy(cell, |osd| osd.window.clone()));
    LEVEL_OSD.with(|cell| destroy(cell, |osd| osd.window.clone()));
    TOAST_OSD.with(|cell| destroy(cell, |osd| osd.window.clone()));
    NOTIFICATION_OSD.with(|cell| destroy(cell, |osd| osd.view.window.clone()));
}

/// How long a `--volume`/`--brightness` process that is the whole app lingers
/// after its last key press: the level OSD's dwell plus its fade.
const KEY_PRESS_LINGER: Duration = Duration::from_millis(LEVEL_VISIBLE_MS + 800);

/// When a process without a daemon may leave: [`KEY_PRESS_LINGER`] after the
/// *last* key press, so holding the key down does not cut the OSD short.
pub fn exit_deadline(last_press: std::time::Instant) -> std::time::Instant {
    last_press + KEY_PRESS_LINGER
}

/// Whether the exit timer that just fired is the one for the last press.
pub fn exit_is_due(deadline: std::time::Instant, now: std::time::Instant) -> bool {
    now >= deadline
}

// ── Level OSD (volume, microphone, brightness) ───────────────────────────────

/// What a level OSD shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelKind {
    Volume,
    Microphone,
    Brightness,
}

/// One level to show: `percent` may exceed 100 (PipeWire allows boost).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub kind: LevelKind,
    pub percent: u16,
    pub muted: bool,
}

impl Level {
    /// The symbolic icon for this level, as the GNOME OSD picks them.
    pub(crate) fn icon_name(&self) -> &'static str {
        match self.kind {
            LevelKind::Volume => match (self.muted, self.percent) {
                (true, _) | (_, 0) => "audio-volume-muted-symbolic",
                (_, 1..=33) => "audio-volume-low-symbolic",
                (_, 34..=66) => "audio-volume-medium-symbolic",
                (_, 67..=100) => "audio-volume-high-symbolic",
                _ => "audio-volume-overamplified-symbolic",
            },
            LevelKind::Microphone => {
                if self.muted {
                    "microphone-sensitivity-muted-symbolic"
                } else {
                    "audio-input-microphone-symbolic"
                }
            }
            LevelKind::Brightness => "display-brightness-symbolic",
        }
    }

    /// The bar's fill, 0.0–1.0; a muted level shows empty.
    pub(crate) fn fraction(&self) -> f64 {
        if self.muted {
            0.0
        } else {
            (f64::from(self.percent) / 100.0).clamp(0.0, 1.0)
        }
    }

    pub(crate) fn text(&self) -> String {
        if self.muted {
            "Muted".to_string()
        } else if self.kind == LevelKind::Microphone && self.percent == 0 {
            // A mute toggle reported without a level.
            "On".to_string()
        } else {
            format!("{}%", self.percent)
        }
    }
}

/// How long a level stays after its last change.
const LEVEL_VISIBLE_MS: u64 = 1200;
/// How long the bar takes to glide to a new value.
const LEVEL_GLIDE_MS: f64 = 140.0;

#[derive(Clone)]
struct LevelOsd {
    window: Window,
    pill: GtkBox,
    icon: gtk::Image,
    value: Label,
    /// (shown, target) fraction; the tick callback eases shown → target.
    bar: std::rc::Rc<std::cell::Cell<(f64, f64)>>,
    area: gtk::DrawingArea,
    generation: u64,
}

thread_local! {
    static LEVEL_OSD: RefCell<Option<LevelOsd>> = const { RefCell::new(None) };
}

/// Show (or update) the level OSD at the bottom center. A burst of changes
/// moves one OSD's bar instead of stacking windows; it hides
/// [`LEVEL_VISIBLE_MS`] after the last one. Shown under Do Not Disturb too:
/// it answers a key press, it is not a notification.
pub fn show_level_osd(app: Option<&Application>, level: Level) {
    LAST_LEVEL.with(|last| last.set(Some((level, std::time::Instant::now()))));
    let Some(app) = app
        .cloned()
        .or_else(|| gio::Application::default().and_then(|a| a.downcast::<Application>().ok()))
    else {
        return;
    };
    let Some(osd) = update_cached(
        &LEVEL_OSD,
        || build_level_osd(&app),
        |osd| osd.generation = osd.generation.wrapping_add(1),
    ) else {
        return;
    };
    let generation = osd.generation;
    osd.icon.set_icon_name(Some(level.icon_name()));
    osd.value.set_text(&level.text());
    let (shown, _) = osd.bar.get();
    let first_show = !osd.window.is_visible();
    // A fresh OSD starts at its value; a visible one glides there.
    osd.bar.set((
        if first_show { level.fraction() } else { shown },
        level.fraction(),
    ));
    osd.area.queue_draw();
    if level.muted {
        osd.pill.add_css_class("muted");
    } else {
        osd.pill.remove_css_class("muted");
    }
    osd.window.set_visible(true);
    // Next frame, so the CSS transition runs from the hidden state.
    let pill = osd.pill.clone();
    glib::idle_add_local_once(move || pill.add_css_class("shown"));

    glib::timeout_add_local_once(Duration::from_millis(LEVEL_VISIBLE_MS), move || {
        let Some(osd) = cached_if(&LEVEL_OSD, |osd| osd.generation == generation) else {
            return;
        };
        osd.pill.remove_css_class("shown");
        glib::timeout_add_local_once(Duration::from_millis(FADE_MS as u64 + 60), move || {
            if let Some(osd) = cached_if(&LEVEL_OSD, |osd| osd.generation == generation) {
                osd.window.set_visible(false);
            }
        });
    });
}

thread_local! {
    /// The last level shown and when, so a change this process just made
    /// is not shown again when the PipeWire watcher reports it (O3).
    static LAST_LEVEL: std::cell::Cell<Option<(Level, std::time::Instant)>> =
        const { std::cell::Cell::new(None) };
}

/// Whether a level reported by the watcher is new to the user: not the one
/// a volume key showed a moment ago.
pub(crate) fn is_new_level(last: Option<(Level, std::time::Instant)>, level: Level) -> bool {
    is_new_level_at(last, level, std::time::Instant::now())
}

/// [`is_new_level`] with the time passed in.
fn is_new_level_at(
    last: Option<(Level, std::time::Instant)>,
    level: Level,
    now: std::time::Instant,
) -> bool {
    !matches!(last, Some((shown, at)) if shown == level
        && now.saturating_duration_since(at) < Duration::from_millis(1500))
}

/// A level that changed outside zeshicast (pavucontrol, a headset button,
/// the default device). Not shown while the palette is open: it shows the
/// level itself.
pub fn show_external_level(level: Level) {
    if !super::hidden() {
        return;
    }
    if is_new_level(LAST_LEVEL.with(std::cell::Cell::get), level) {
        show_level_osd(None, level);
    }
}

/// Watch PipeWire on a thread for the daemon's lifetime (L3, O3): levels go
/// to the poll cache, changes made elsewhere to the level OSD.
pub fn install_audio_watcher() {
    std::thread::Builder::new()
        .name("audio-events".to_string())
        .spawn(|| {
            let mut previous = crate::services::audio_events::AudioLevels::default();
            crate::services::audio_events::watch(move |levels| {
                crate::services::poll_cache::set_audio_levels(&levels);
                let changes = crate::services::audio_events::level_changes(&previous, &levels);
                previous = levels;
                for change in changes {
                    let level = match change {
                        crate::services::audio_events::LevelChange::Output { percent, muted } => {
                            Level {
                                kind: LevelKind::Volume,
                                percent: u16::from(percent),
                                muted,
                            }
                        }
                        crate::services::audio_events::LevelChange::InputMute { muted } => Level {
                            kind: LevelKind::Microphone,
                            percent: 0,
                            muted,
                        },
                    };
                    glib::idle_add_once(move || show_external_level(level));
                }
                true
            });
        })
        .ok();
}

/// Latest-wins bookkeeping for key-press bursts: every press takes a
/// generation, and only the newest one may reconcile the OSD, so a slow
/// earlier read-back cannot overwrite a later level.
#[derive(Default)]
struct RequestGeneration(std::cell::Cell<u64>);

impl RequestGeneration {
    fn begin(&self) -> u64 {
        let next = self.0.get().wrapping_add(1);
        self.0.set(next);
        next
    }

    fn is_latest(&self, generation: u64) -> bool {
        self.0.get() == generation
    }
}

thread_local! {
    static VOLUME_REQUESTS: RequestGeneration = RequestGeneration::default();
    static BRIGHTNESS_REQUESTS: RequestGeneration = RequestGeneration::default();
    /// The percent the newest `SetBrightness` is aiming for, until it lands.
    static PENDING_BRIGHTNESS: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
}

/// Turn a relative brightness request into an absolute one based on `base`
/// (the last requested percent, else the current one), so a burst of key
/// presses steps from where the previous press is heading instead of from a
/// sysfs value that has not been written yet. Returns the request to send and
/// the percent it aims for.
pub(crate) fn resolve_brightness(
    base: Option<u8>,
    request: crate::services::brightness::BrightnessRequest,
) -> (crate::services::brightness::BrightnessRequest, Option<u8>) {
    use crate::services::brightness::{BrightnessRequest, MIN_PERCENT};
    let Some(base) = base else {
        return (request, None);
    };
    let percent = match request {
        BrightnessRequest::Up(step) => i32::from(base) + i32::from(step),
        BrightnessRequest::Down(step) => i32::from(base) - i32::from(step),
        BrightnessRequest::Set(value) => i32::from(value),
    }
    .clamp(i32::from(MIN_PERCENT), 100) as u8;
    (BrightnessRequest::Set(percent), Some(percent))
}

/// `--brightness …` (B2): change the laptop backlight through logind and
/// show the new level. Without a backlight (a desktop) say so once per
/// press instead of doing nothing.
pub fn change_brightness(
    app: &Application,
    request: crate::services::brightness::BrightnessRequest,
) {
    let app = app.clone();
    let generation = BRIGHTNESS_REQUESTS.with(RequestGeneration::begin);
    let base = PENDING_BRIGHTNESS.with(std::cell::Cell::get).or_else(|| {
        crate::services::brightness::find_backlight(std::path::Path::new("/sys/class/backlight"))
            .map(|backlight| backlight.percent())
    });
    let (request, aimed) = resolve_brightness(base, request);
    PENDING_BRIGHTNESS.with(|pending| pending.set(aimed));
    // logind answers asynchronously; the OSD follows from the callback.
    crate::services::brightness::apply(request, move |result| {
        let latest = BRIGHTNESS_REQUESTS.with(|requests| requests.is_latest(generation));
        if latest {
            // The write landed (or failed): sysfs is the truth again.
            PENDING_BRIGHTNESS.with(|pending| pending.set(None));
        }
        match result {
            Ok(_) if !latest => {}
            Ok(backlight) => show_level_osd(
                Some(&app),
                Level {
                    kind: LevelKind::Brightness,
                    percent: u16::from(backlight.percent()),
                    muted: false,
                },
            ),
            Err(reason) => {
                log::warn!("brightness: {reason}");
                show_toast_osd(
                    Some(&app),
                    ToastKind::Error,
                    &format!("Brightness: {reason}"),
                );
            }
        }
    });
}

/// Watch the backlight on a thread (B1): a change the firmware keys or
/// another tool made shows the level OSD.
pub fn install_brightness_watcher() {
    std::thread::Builder::new()
        .name("brightness-events".to_string())
        .spawn(|| {
            crate::services::brightness::watch(|backlight| {
                let level = Level {
                    kind: LevelKind::Brightness,
                    percent: u16::from(backlight.percent()),
                    muted: false,
                };
                glib::idle_add_once(move || show_external_level(level));
                true
            });
        })
        .ok();
}

/// The level the OSD should show at once for `request`, from the cached
/// audio snapshot; `None` when nothing is cached yet (a one-shot process).
pub(crate) fn predicted_level(
    request: crate::services::audio::VolumeRequest,
    cached: &crate::services::audio::AudioSnapshot,
    max: u8,
) -> Option<Level> {
    let device = request.predict(request.device_in(cached)?, max);
    Some(device_level(request, &device))
}

fn device_level(
    request: crate::services::audio::VolumeRequest,
    device: &crate::services::audio::AudioDeviceSnapshot,
) -> Level {
    let kind = match request {
        crate::services::audio::VolumeRequest::ToggleMicMute => LevelKind::Microphone,
        _ => LevelKind::Volume,
    };
    Level {
        kind,
        percent: u16::from(device.volume_percent),
        muted: device.muted,
    }
}

/// The level to show once `wpctl` has answered: the real one when the
/// prediction was not shown or was wrong, nothing when it already matches.
pub(crate) fn reconcile_level(shown: Option<Level>, actual: Level) -> Option<Level> {
    (shown != Some(actual)).then_some(actual)
}

/// `--volume …` / `--mic-mute` (O2): the OSD shows the predicted level at
/// once; `wpctl` runs on a worker (a stuck WirePlumber must not freeze the
/// loop) and its answer corrects the OSD if the guess was off (R4.3).
pub fn change_volume(app: &Application, request: crate::services::audio::VolumeRequest) {
    use crate::services::audio::{
        DEFAULT_VOLUME_MAX, apply_volume_request, cached_volume_max, remember_volume_max,
        volume_max_from_preferences,
    };
    let guess_max = cached_volume_max().unwrap_or(DEFAULT_VOLUME_MAX);
    let shown = predicted_level(
        request,
        &crate::services::poll_cache::cached_audio_snapshot(),
        guess_max,
    );
    if let Some(level) = shown {
        show_level_osd(Some(app), level);
    }
    let app = app.clone();
    let generation = VOLUME_REQUESTS.with(RequestGeneration::begin);
    super::worker::spawn_blocking_then(
        move || {
            // Read fresh here, off the main thread: a preferences change
            // applies to the very next key press.
            let max = volume_max_from_preferences(&crate::config::load_global_preferences(
                &crate::config::home_dir().join(".config/zeshicast"),
            ));
            remember_volume_max(max);
            apply_volume_request(request, max)
        },
        move |result| {
            let Some(device) = result else {
                log::warn!("wpctl could not apply {request:?}");
                show_toast_osd(Some(&app), ToastKind::Error, "Could not change the volume");
                return;
            };
            // An older press answering after a newer one must not move the OSD
            // back: only the latest request reconciles.
            let latest = VOLUME_REQUESTS.with(|requests| requests.is_latest(generation));
            if latest && let Some(level) = reconcile_level(shown, device_level(request, &device)) {
                show_level_osd(Some(&app), level);
            }
            crate::services::poll_cache::refresh_now();
        },
    );
}

/// One frame of the level bar's glide from `shown` toward `target`: an
/// eased step, the target itself once close, or at once when animations are
/// off (gtk-enable-animations).
pub(crate) fn glide_toward(shown: f64, target: f64, elapsed_ms: f64, animate: bool) -> f64 {
    if !animate || (target - shown).abs() <= 0.001 {
        return target;
    }
    let step = (elapsed_ms / LEVEL_GLIDE_MS).clamp(0.0, 1.0);
    shown + (target - shown) * step.max(0.18)
}

fn build_level_osd(app: &Application) -> LevelOsd {
    let window = Window::builder()
        .application(app)
        .decorated(false)
        .resizable(false)
        .build();
    window.add_css_class("osd-window");
    keep_cached(&window, || LEVEL_OSD.with(drop_cached));
    super::layer_shell::configure_level_osd(&window);

    let icon = gtk::Image::from_icon_name("audio-volume-medium-symbolic");
    icon.set_pixel_size(22);
    icon.add_css_class("osd-level-icon");

    let bar = std::rc::Rc::new(std::cell::Cell::new((0.0_f64, 0.0_f64)));
    let area = gtk::DrawingArea::new();
    area.set_content_width(220);
    area.set_content_height(8);
    area.set_valign(Align::Center);
    area.add_css_class("osd-level-bar");
    {
        let bar = std::rc::Rc::clone(&bar);
        area.set_draw_func(move |area, cr, width, height| {
            let (shown, _) = bar.get();
            let (w, h) = (f64::from(width), f64::from(height));
            let radius = h / 2.0;
            let rounded = |cr: &gtk::cairo::Context, width: f64| {
                cr.new_sub_path();
                cr.arc(
                    width - radius,
                    radius,
                    radius,
                    -std::f64::consts::FRAC_PI_2,
                    std::f64::consts::FRAC_PI_2,
                );
                cr.arc(
                    radius,
                    radius,
                    radius,
                    std::f64::consts::FRAC_PI_2,
                    3.0 * std::f64::consts::FRAC_PI_2,
                );
                cr.close_path();
            };
            // `WidgetExt::color` needs GTK 4.10; the style context gives the
            // same CSS colour (accent, dimmed when muted) on 4.6.
            #[allow(deprecated)]
            let color = area.style_context().color();
            cr.set_source_rgba(
                f64::from(color.red()),
                f64::from(color.green()),
                f64::from(color.blue()),
                0.18,
            );
            rounded(cr, w);
            let _ = cr.fill();
            if shown > 0.0 {
                cr.set_source_rgba(
                    f64::from(color.red()),
                    f64::from(color.green()),
                    f64::from(color.blue()),
                    0.92,
                );
                rounded(cr, (w * shown).max(h));
                let _ = cr.fill();
            }
        });
    }
    {
        // Ease the shown fraction toward the target, one frame at a time.
        let bar = std::rc::Rc::clone(&bar);
        let last = std::cell::Cell::new(None::<i64>);
        area.add_tick_callback(move |area, clock| {
            let now = clock.frame_time();
            let elapsed_ms = last
                .replace(Some(now))
                .map_or(16.0, |before| (now - before) as f64 / 1000.0);
            let (shown, target) = bar.get();
            // R7.11: with animations off the bar snaps to the level.
            let animate =
                gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
            let next = glide_toward(shown, target, elapsed_ms, animate);
            if next != shown {
                bar.set((next, target));
                area.queue_draw();
            }
            glib::ControlFlow::Continue
        });
    }

    let value = Label::new(None);
    value.add_css_class("osd-level-value");
    value.set_width_chars(5);
    value.set_xalign(1.0);

    let pill = GtkBox::new(Orientation::Horizontal, 14);
    pill.add_css_class("osd-level");
    pill.set_halign(Align::Center);
    pill.set_valign(Align::End);
    pill.append(&icon);
    pill.append(&area);
    pill.append(&value);

    window.set_child(Some(&pill));

    LevelOsd {
        window,
        pill,
        icon,
        value,
        bar,
        area,
        generation: 0,
    }
}

// ── Toast OSD (transient operational feedback) ──────────────────────────────

#[derive(Clone)]
struct ToastOsd {
    window: Window,
    label: Label,
    revealer: Revealer,
    generation: u64,
}

/// R3.1: how a toast reads at a glance: neutral information, a success, or an
/// error (the last one is drawn in `@ac_red`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Neutral,
    Success,
    Error,
}

/// R3.1: how long a toast stays fully shown: 1.2 s plus 50 ms per character,
/// capped at 5 s, so a longer message is readable without a wall of text
/// hanging around.
pub(crate) fn toast_duration_ms(text: &str) -> u64 {
    (1200 + 50 * text.chars().count() as u64).min(5000)
}

thread_local! {
    static TOAST_OSD: RefCell<Option<ToastOsd>> = const { RefCell::new(None) };
}

/// R3.1: show a toast with a kind; a default duration derived from its length.
pub fn show_toast_osd(app: Option<&Application>, kind: ToastKind, message: &str) {
    show_toast_for(app, kind, message, None);
}

/// R3.1: like [`show_toast_osd`], with a fixed duration (e.g. 5 s for a toast
/// that offers Ctrl+Z undo).
pub fn show_toast_for(
    app: Option<&Application>,
    kind: ToastKind,
    message: &str,
    duration_ms: Option<u64>,
) {
    let message = message.trim();
    if message.is_empty() {
        return;
    }
    let Some(app) = app
        .cloned()
        .or_else(|| gio::Application::default().and_then(|a| a.downcast::<Application>().ok()))
    else {
        return;
    };

    let visible_ms = duration_ms.unwrap_or_else(|| toast_duration_ms(message));
    let Some(osd) = update_cached(
        &TOAST_OSD,
        || build_toast_osd(&app),
        |osd| osd.generation = osd.generation.wrapping_add(1),
    ) else {
        return;
    };
    let generation = osd.generation;
    osd.label.set_text(message);
    osd.label.remove_css_class("success");
    osd.label.remove_css_class("error");
    match kind {
        ToastKind::Neutral => {}
        ToastKind::Success => osd.label.add_css_class("success"),
        ToastKind::Error => osd.label.add_css_class("error"),
    }
    osd.window.set_visible(true);
    osd.revealer.set_reveal_child(true);

    glib::timeout_add_local_once(Duration::from_millis(visible_ms), move || {
        let Some(osd) = cached_if(&TOAST_OSD, |osd| osd.generation == generation) else {
            return;
        };
        osd.revealer.set_reveal_child(false);
        glib::timeout_add_local_once(Duration::from_millis(FADE_MS as u64 + 40), move || {
            if let Some(osd) = cached_if(&TOAST_OSD, |osd| osd.generation == generation) {
                osd.window.set_visible(false);
            }
        });
    });
}

fn build_toast_osd(app: &Application) -> ToastOsd {
    let window = Window::builder()
        .application(app)
        .decorated(false)
        .resizable(false)
        .build();
    window.add_css_class("osd-window");
    keep_cached(&window, || TOAST_OSD.with(drop_cached));
    super::layer_shell::configure_osd(&window);

    let label = Label::new(None);
    label.add_css_class("osd-toast-label");
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(48);

    let pill = GtkBox::new(Orientation::Horizontal, 0);
    pill.add_css_class("osd-toast-pill");
    pill.set_halign(Align::Center);
    pill.set_valign(Align::Center);
    pill.append(&label);

    let revealer = Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(FADE_MS)
        .reveal_child(false)
        .child(&pill)
        .build();

    window.set_child(Some(&revealer));

    ToastOsd {
        window,
        label,
        revealer,
        generation: 0,
    }
}

// ── Notification OSD (toast in top-right corner) ─────────────────────────────

struct NotificationOsd {
    view: CardView,
    state: CardState,
}

/// The toast's widgets: cheap to clone out of the cell before calling GTK.
#[derive(Clone)]
struct CardView {
    window: Window,
    revealer: Revealer,
    card: GtkBox,
    icon_box: GtkBox,
    app_label: Label,
    summary_label: Label,
    body_label: Label,
    overflow_label: Label,
    is_hovered: std::rc::Rc<std::cell::Cell<bool>>,
}

/// What the toast is showing and what waits behind it. No widgets in here.
#[derive(Default)]
struct CardState {
    generation: u64,
    /// R3.7: the notification currently on screen (0 = none).
    current_id: u32,
    /// R3.7: a `timeout 0` notification never auto-dismisses; hover/leave must
    /// not start a timer for it.
    sticky: bool,
    /// R3.7: what is stacked behind the visible card, newest last.
    stack: Vec<NotificationToast>,
    /// R3.7: how many more arrived after the stack was full (the `+N` badge).
    overflow: u32,
}

/// Everything needed to draw the next card.
struct Frame {
    entry: NotificationToast,
    badge: Option<String>,
    generation: u64,
}

/// What became of a new notification.
enum Offer {
    Show(Frame),
    /// Waits behind the visible card.
    Waiting(Option<String>),
    /// The stack is full: it is only counted, and its toast never comes.
    Overflow(u32, Option<String>),
}

impl CardState {
    fn badge(&self) -> Option<String> {
        notification_badge(self.stack.len(), self.overflow)
    }

    fn begin(&mut self, entry: NotificationToast) -> Frame {
        self.generation = self.generation.wrapping_add(1);
        self.current_id = entry.id;
        self.sticky = entry.expire_timeout_ms == 0;
        Frame {
            badge: self.badge(),
            generation: self.generation,
            entry,
        }
    }

    fn offer(&mut self, entry: NotificationToast, on_screen: bool) -> Offer {
        let id = entry.id;
        if !on_screen {
            // A replacement of one still waiting must not show twice.
            self.stack.retain(|waiting| id == 0 || waiting.id != id);
            return Offer::Show(self.begin(entry));
        }
        if id != 0 && self.current_id == id {
            return Offer::Show(self.begin(entry));
        }
        if id != 0
            && let Some(position) = self.stack.iter().position(|waiting| waiting.id == id)
        {
            self.stack[position] = entry;
            return Offer::Waiting(self.badge());
        }
        if self.stack.len() < MAX_NOTIFICATION_STACK - 1 {
            self.stack.push(entry);
            Offer::Waiting(self.badge())
        } else {
            self.overflow = self.overflow.saturating_add(1);
            Offer::Overflow(id, self.badge())
        }
    }

    /// The card is leaving the screen; the new generation stops old timers.
    fn hide(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.sticky = false;
        self.current_id = 0;
        self.generation
    }

    fn advance(&mut self) -> Option<Frame> {
        if self.stack.is_empty() {
            self.overflow = 0;
            return None;
        }
        let next = self.stack.remove(0);
        Some(self.begin(next))
    }

    /// Drop a waiting notification; `false` if `id` was not waiting.
    fn remove_waiting(&mut self, id: u32) -> bool {
        let before = self.stack.len();
        self.stack.retain(|waiting| waiting.id != id);
        self.stack.len() != before
    }
}

/// R3.7: one notification on its way to the toast. The same shape is used for
/// the card on screen and for the ones waiting behind it.
#[derive(Clone)]
pub struct NotificationToast {
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    pub body: String,
    pub app_icon: String,
    pub expire_timeout_ms: i32,
    pub critical: bool,
}

/// R3.7: how many notification toasts can stack; more are counted in a `+N`
/// badge on the visible card.
const MAX_NOTIFICATION_STACK: usize = 3;

thread_local! {
    static NOTIFICATION_OSD: RefCell<Option<NotificationOsd>> = const { RefCell::new(None) };
}

/// Show a notification toast anchored in the top-right corner.
/// Reuses a single surface to prevent stacking windows on high notification volume.
pub fn show_notification_osd(
    app: Option<&Application>,
    app_name: &str,
    summary: &str,
    body: &str,
    app_icon: &str,
    expire_timeout_ms: i32,
) {
    show_notification_toast(
        app,
        NotificationToast {
            id: 0,
            app_name: app_name.to_string(),
            summary: summary.to_string(),
            body: body.to_string(),
            app_icon: app_icon.to_string(),
            expire_timeout_ms,
            critical: false,
        },
    );
}

/// R3.7: show a notification with its server id and urgency. A replacement of
/// the notification already on screen updates the same card; every other new
/// one waits its turn (up to [`MAX_NOTIFICATION_STACK`] on screen at once, the
/// rest counted in a `+N` badge).
pub fn show_notification_toast(app: Option<&Application>, entry: NotificationToast) {
    let default_app = gio::Application::default().and_then(|a| a.downcast::<Application>().ok());
    let app = app.or(default_app.as_ref());
    let built = NOTIFICATION_OSD
        .with(|cell| cell.borrow().is_none())
        .then(|| build_notification_osd(app));
    let offered = NOTIFICATION_OSD.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(built) = built {
            *slot = Some(built);
        }
        let osd = slot.as_mut()?;
        let on_screen = osd.view.revealer.reveals_child();
        Some((osd.view.clone(), osd.state.offer(entry, on_screen)))
    });
    match offered {
        Some((view, Offer::Show(frame))) => show_frame(&view, frame),
        Some((view, Offer::Waiting(badge))) => show_badge(&view, badge),
        Some((view, Offer::Overflow(id, badge))) => {
            show_badge(&view, badge);
            crate::services::notifications::expire_transient(id);
        }
        None => {}
    }
}

/// R3.7: the badge on the visible card: how many notifications wait behind it.
fn notification_badge(waiting: usize, overflow: u32) -> Option<String> {
    let total = waiting as u32 + overflow;
    (total > 0).then(|| format!("+{total}"))
}

fn notification_dwell_ms(expire_timeout_ms: i32) -> Option<u64> {
    // freedesktop: 0 means "the notification never expires on its own" (the
    // server would be free to choose a timeout); a negative value means the
    // server decides. Used to treat 0 as 8 s, which silently dismissed
    // notifications the sender asked to keep.
    match expire_timeout_ms {
        ms if ms > 0 => Some((ms as u64).clamp(1500, 30_000)),
        0 => None,
        _ => Some(4_500),
    }
}

fn show_badge(view: &CardView, badge: Option<String>) {
    match badge {
        Some(text) => {
            view.overflow_label.set_text(&text);
            view.overflow_label.set_visible(true);
        }
        None => view.overflow_label.set_visible(false),
    }
}

/// Draw `frame` on the card and start its dwell.
fn show_frame(view: &CardView, frame: Frame) {
    let Frame {
        entry,
        badge,
        generation,
    } = frame;
    let app_display = if entry.app_name.trim().is_empty() {
        "Notification"
    } else {
        entry.app_name.trim()
    };
    view.app_label.set_text(app_display);

    let summary_trimmed = entry.summary.trim();
    view.summary_label.set_text(summary_trimmed);
    view.summary_label.set_visible(!summary_trimmed.is_empty());

    let body_trimmed = entry.body.trim();
    view.body_label.set_text(body_trimmed);
    view.body_label.set_visible(!body_trimmed.is_empty());

    if entry.critical {
        view.card.add_css_class("critical");
    } else {
        view.card.remove_css_class("critical");
    }
    show_badge(view, badge);

    update_icon(
        &view.icon_box,
        &entry.app_name,
        &entry.app_icon,
        move || is_current_notification_generation(generation),
    );

    view.window.set_visible(true);
    view.revealer.set_reveal_child(true);
    schedule_dismiss(generation, notification_dwell_ms(entry.expire_timeout_ms));
}

/// R3.7: tell the server a visible notification was closed (expired, dismissed
/// by the user) and move on to the next waiting one.
fn close_visible_notification(reason: Option<crate::services::notifications::CloseReason>) {
    let visible = NOTIFICATION_OSD.with(|cell| {
        let mut slot = cell.borrow_mut();
        let osd = slot.as_mut()?;
        if !osd.view.revealer.reveals_child() {
            return None;
        }
        let id = osd.state.current_id;
        let generation = osd.state.hide();
        Some((osd.view.clone(), id, generation))
    });
    let Some((view, id, generation)) = visible else {
        return;
    };
    view.is_hovered.set(false);
    view.revealer.set_reveal_child(false);
    if let Some(reason) = reason {
        crate::services::notifications::toast_closed(id, reason);
    }
    glib::timeout_add_local_once(Duration::from_millis(FADE_MS as u64 + 40), move || {
        let next = NOTIFICATION_OSD.with(|cell| {
            let mut slot = cell.borrow_mut();
            let osd = slot.as_mut()?;
            (osd.state.generation == generation).then(|| (osd.view.clone(), osd.state.advance()))
        });
        match next {
            Some((view, Some(frame))) => show_frame(&view, frame),
            Some((view, None)) => {
                show_badge(&view, None);
                view.window.set_visible(false);
            }
            None => {}
        }
    });
}

/// Dismiss the currently displayed notification toast with a smooth crossfade.
/// The user closing the toast counts as dismissed (reason 2).
pub fn dismiss_notification_osd() {
    close_visible_notification(Some(crate::services::notifications::CloseReason::Dismissed));
}

/// R3.7: hide the toast of notification `id` only: a `CloseNotification` for
/// another id (or another sender's notification) must leave the card alone.
/// The close signal was already sent by the store.
pub fn hide_notification_toast(id: u32) {
    let on_screen = NOTIFICATION_OSD.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|osd| osd.view.revealer.reveals_child() && osd.state.current_id == id)
    });
    if on_screen {
        close_visible_notification(None);
        return;
    }
    let waiting = NOTIFICATION_OSD.with(|cell| {
        let mut slot = cell.borrow_mut();
        let osd = slot.as_mut()?;
        osd.state
            .remove_waiting(id)
            .then(|| (osd.view.clone(), osd.state.badge()))
    });
    if let Some((view, badge)) = waiting {
        show_badge(&view, badge);
    }
}

fn schedule_dismiss(generation: u64, delay_ms: Option<u64>) {
    let Some(delay_ms) = delay_ms else {
        return;
    };
    glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
        let (still_current, hovered) = NOTIFICATION_OSD.with(|cell| {
            if let Some(osd) = cell.borrow().as_ref()
                && osd.state.generation == generation
            {
                (true, osd.view.is_hovered.get())
            } else {
                (false, false)
            }
        });

        if !still_current || hovered {
            return;
        }

        close_visible_notification(Some(crate::services::notifications::CloseReason::Expired));
    });
}

/// Icon directories an `app_icon` *path* may live in (M-14).
fn icon_search_dirs() -> Vec<std::path::PathBuf> {
    let home = crate::config::home_dir();
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let mut dirs = vec![data_home.join("icons"), home.join(".icons")];
    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS") {
        for dir in data_dirs.to_string_lossy().split(':') {
            if !dir.is_empty() {
                dirs.push(std::path::PathBuf::from(dir).join("icons"));
            }
        }
    }
    dirs
}

/// Validate an `app_icon` value that names a *file* (M-14).
///
/// An untrusted notification is free to send any `app_icon`: a path outside the
/// icon directories (or a symlink, directory or FIFO) must not make the main
/// loop read an arbitrary file — a FIFO would block it forever.
fn safe_icon_path(app_icon: &str) -> Option<std::path::PathBuf> {
    safe_icon_path_in(&icon_search_dirs(), app_icon)
}

/// The testable core of [`safe_icon_path`]: `icon_dirs` replaces the search path.
fn safe_icon_path_in(
    icon_dirs: &[std::path::PathBuf],
    app_icon: &str,
) -> Option<std::path::PathBuf> {
    safe_icon_path_with_store(icon_dirs, std::path::Path::new("/nix/store"), app_icon)
}

/// [`safe_icon_path_in`] with the read-only store a link may point into.
///
/// The real target must lie in an icon dir (the dirs are canonicalized too:
/// `/home` is a link to `/var/home` on Silverblue). A link out of the icon
/// dirs is refused, except one into `store`: on NixOS every icon dir on
/// `XDG_DATA_DIRS` is a tree of links into per-package store paths, so no
/// icon sent by path was ever accepted there. The store is root-owned and
/// immutable, and the link itself must sit in an icon dir.
fn safe_icon_path_with_store(
    icon_dirs: &[std::path::PathBuf],
    store: &std::path::Path,
    app_icon: &str,
) -> Option<std::path::PathBuf> {
    let trimmed = app_icon.trim();
    let raw = trimmed.strip_prefix("file://").unwrap_or(trimmed);
    if !raw.starts_with('/') {
        return None;
    }
    let lexical = std::path::Path::new(raw);
    // `canonicalize` resolves symlinks, so the check below is about the real
    // target, not the link the sender provided.
    let canonical = lexical.canonicalize().ok()?;
    if !std::fs::metadata(&canonical).ok()?.is_file() {
        return None;
    }
    let in_icon_dir = icon_dirs.iter().any(|dir| {
        canonical.starts_with(dir)
            || dir
                .canonicalize()
                .is_ok_and(|dir| canonical.starts_with(dir))
    });
    // `..` would let the link's own path climb out of the icon dir.
    let plain = lexical.components().all(|part| {
        matches!(
            part,
            std::path::Component::RootDir | std::path::Component::Normal(_)
        )
    });
    let store_link = plain
        && canonical.starts_with(store)
        && icon_dirs.iter().any(|dir| lexical.starts_with(dir));
    (in_icon_dir || store_link).then_some(canonical)
}

/// Whether the notification toast still shows the generation that asked for an
/// icon. `false` when there is no toast at all: nothing should be applied to a
/// surface that has already been dismissed (P2.5b).
fn is_current_notification_generation(generation: u64) -> bool {
    NOTIFICATION_OSD.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|osd| osd.state.generation == generation)
    })
}

/// Check, read and decode an icon file. Blocking: every step of it touches the
/// disk or burns CPU on a file the sender chose.
fn load_icon(app_icon: &str) -> Option<super::thumbnails::Thumb> {
    use std::io::Read as _;
    let path = safe_icon_path(app_icon)?;
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .ok()?
        .take(MAX_ICON_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_ICON_BYTES {
        return None;
    }
    super::thumbnails::decode_icon(&bytes)
        .inspect_err(|error| log::debug!("notification icon {}: {error}", path.display()))
        .ok()
}

/// Load an icon without blocking the main loop (P2.5b): path checks, read and
/// decode all run on a worker. The generation check keeps a slow one from
/// overwriting the icon of a notification that has replaced it.
fn load_icon_async(icon_box: &GtkBox, app_icon: String, is_current: impl Fn() -> bool + 'static) {
    let icon_box = icon_box.clone();
    crate::ui::worker::spawn_blocking_then(
        move || load_icon(&app_icon),
        move |thumb| {
            let Some(thumb) = thumb else { return };
            if !is_current() {
                return;
            }
            let img = gtk::Image::from_paintable(Some(&thumb.into_loaded().texture));
            img.set_pixel_size(32);
            while let Some(child) = icon_box.first_child() {
                icon_box.remove(&child);
            }
            icon_box.append(&img);
        },
    );
}

fn update_icon(
    icon_box: &GtkBox,
    app_name: &str,
    app_icon: &str,
    is_current: impl Fn() -> bool + 'static,
) {
    while let Some(child) = icon_box.first_child() {
        icon_box.remove(&child);
    }

    let icon_trimmed = app_icon.trim();
    if !icon_trimmed.is_empty() {
        if icon_trimmed.starts_with('/') || icon_trimmed.starts_with("file://") {
            // The fallback below is drawn now and replaced when the icon is
            // decoded.
            load_icon_async(icon_box, icon_trimmed.to_string(), is_current);
        }
        let display = gtk::gdk::Display::default();
        let has_theme_icon = display
            .as_ref()
            .map(|d| gtk::IconTheme::for_display(d).has_icon(icon_trimmed))
            .unwrap_or(false);
        if has_theme_icon {
            let img = gtk::Image::from_icon_name(icon_trimmed);
            img.set_pixel_size(32);
            icon_box.append(&img);
            return;
        }
    }

    let name = if app_name.trim().is_empty() {
        "App"
    } else {
        app_name.trim()
    };
    let letter = crate::ui::letter_icon(name, 32);
    icon_box.append(&letter);
}

/// The card's box as an integer rectangle that covers it fully.
pub(crate) fn input_rect(x: f32, y: f32, width: f32, height: f32) -> (i32, i32, i32, i32) {
    let left = x.floor() as i32;
    let top = y.floor() as i32;
    let right = (x + width).ceil() as i32;
    let bottom = (y + height).ceil() as i32;
    (left, top, (right - left).max(0), (bottom - top).max(0))
}

/// The card's CSS margin and shadow are transparent but still part of the
/// window: without an input region they swallow clicks meant for what is
/// underneath. Restrict input to the card, re-applied after every layout.
fn keep_input_on_card(window: &Window, card: &GtkBox) {
    fn apply(window: &Window, card: &GtkBox) {
        let Some(surface) = window.surface() else {
            return;
        };
        let Some(bounds) = card.compute_bounds(window) else {
            return;
        };
        let (x, y, w, h) = input_rect(bounds.x(), bounds.y(), bounds.width(), bounds.height());
        let region =
            gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(x, y, w, h));
        surface.set_input_region(Some(&region));
    }
    let card = card.clone();
    window.connect_realize(move |window| {
        let Some(surface) = window.surface() else {
            return;
        };
        let window = window.clone();
        let card = card.clone();
        surface.connect_layout(move |_, _, _| {
            // After the layout pass, so the card's allocation is current.
            let window = window.clone();
            let card = card.clone();
            glib::idle_add_local_once(move || apply(&window, &card));
        });
    });
}

fn build_notification_osd(app: Option<&Application>) -> NotificationOsd {
    let mut builder = Window::builder().decorated(false).resizable(false);
    if let Some(app) = app {
        builder = builder.application(app);
    }
    let window = builder.build();
    window.set_default_size(1, 1);
    window.add_css_class("osd-window");
    keep_cached(&window, || NOTIFICATION_OSD.with(drop_cached));
    super::layer_shell::configure_notification(&window);

    let card = GtkBox::new(Orientation::Horizontal, 12);
    card.add_css_class("osd-notification");
    card.set_halign(Align::End);
    card.set_valign(Align::Start);

    let icon_box = GtkBox::new(Orientation::Vertical, 0);
    icon_box.set_valign(Align::Start);
    icon_box.set_size_request(32, 32);
    card.append(&icon_box);

    let text_col = GtkBox::new(Orientation::Vertical, 2);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Center);

    let header_row = GtkBox::new(Orientation::Horizontal, 6);
    let app_label = Label::new(None);
    app_label.add_css_class("osd-notification-app");
    app_label.set_xalign(0.0);
    app_label.set_hexpand(true);
    app_label.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let close_btn = Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text("Dismiss notification")
        .has_frame(false)
        .valign(Align::Center)
        .halign(Align::End)
        .build();
    close_btn.add_css_class("osd-notification-close");
    crate::ui::a11y::name(&close_btn, "Dismiss notification", None);
    close_btn.connect_clicked(|_| {
        dismiss_notification_osd();
    });

    header_row.append(&app_label);
    header_row.append(&close_btn);
    text_col.append(&header_row);

    let title_row = GtkBox::new(Orientation::Horizontal, 6);
    let summary_label = Label::new(None);
    summary_label.add_css_class("osd-notification-title");
    summary_label.set_xalign(0.0);
    summary_label.set_hexpand(true);
    summary_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    summary_label.set_max_width_chars(38);
    let overflow_label = Label::new(None);
    overflow_label.add_css_class("osd-notification-badge");
    overflow_label.set_valign(Align::Center);
    overflow_label.set_visible(false);
    title_row.append(&summary_label);
    title_row.append(&overflow_label);
    text_col.append(&title_row);

    let body_label = Label::new(None);
    body_label.add_css_class("osd-notification-body");
    body_label.set_xalign(0.0);
    body_label.set_wrap(true);
    body_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    body_label.set_lines(4);
    body_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    body_label.set_max_width_chars(38);
    text_col.append(&body_label);

    card.append(&text_col);

    let click = gtk::GestureClick::new();
    click.connect_released(|_, _, _, _| {
        dismiss_notification_osd();
    });
    card.add_controller(click);

    let is_hovered = std::rc::Rc::new(std::cell::Cell::new(false));
    let motion = gtk::EventControllerMotion::new();
    {
        let is_hovered = is_hovered.clone();
        motion.connect_enter(move |_, _, _| {
            is_hovered.set(true);
        });
    }
    {
        let is_hovered = is_hovered.clone();
        motion.connect_leave(move |_| {
            is_hovered.set(false);
            // R3.7: a `timeout 0` notification never auto-dismisses, so leaving
            // it must not start a timer — only a normal one resumes its dwell.
            // `try_borrow`: GTK can emit this from inside another call.
            let current = NOTIFICATION_OSD.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|slot| {
                        slot.as_ref()
                            .filter(|osd| !osd.state.sticky)
                            .map(|osd| osd.state.generation)
                    })
                    .unwrap_or(0)
            });
            if current > 0 {
                schedule_dismiss(current, Some(1800));
            }
        });
    }
    card.add_controller(motion);

    let revealer = Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(FADE_MS)
        .reveal_child(false)
        .child(&card)
        .build();
    revealer.set_halign(Align::End);
    revealer.set_valign(Align::Start);

    window.set_child(Some(&revealer));
    keep_input_on_card(&window, &card);

    NotificationOsd {
        view: CardView {
            window,
            revealer,
            card,
            icon_box,
            app_label,
            summary_label,
            body_label,
            overflow_label,
            is_hovered,
        },
        state: CardState::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_request_may_reconcile() {
        let requests = RequestGeneration::default();
        let first = requests.begin();
        let second = requests.begin();
        assert!(!requests.is_latest(first));
        assert!(requests.is_latest(second));
    }

    #[test]
    fn a_brightness_burst_steps_from_the_last_requested_value() {
        use crate::services::brightness::BrightnessRequest::{Down, Set, Up};
        // sysfs still says 50 while two presses are in flight.
        let (first, aimed) = resolve_brightness(Some(50), Up(10));
        assert_eq!((first, aimed), (Set(60), Some(60)));
        let (second, aimed) = resolve_brightness(aimed, Up(10));
        assert_eq!((second, aimed), (Set(70), Some(70)));
        // Bounds hold, and no base leaves the request as it was.
        assert_eq!(resolve_brightness(Some(3), Down(10)).0, Set(1));
        assert_eq!(resolve_brightness(Some(95), Up(10)).0, Set(100));
        assert_eq!(resolve_brightness(None, Up(10)), (Up(10), None));
    }

    #[test]
    fn the_input_region_covers_the_card_exactly_and_never_goes_negative() {
        assert_eq!(input_rect(40.0, 40.0, 320.5, 80.2), (40, 40, 321, 81));
        assert_eq!(input_rect(40.4, 40.0, 100.0, 50.0), (40, 40, 101, 50));
        assert_eq!(input_rect(0.0, 0.0, -5.0, 0.0), (0, 0, 0, 0));
    }
    use crate::services::audio::{AudioDeviceSnapshot, AudioSnapshot, VolumeRequest};

    fn cached(volume_percent: u8, muted: bool) -> AudioSnapshot {
        AudioSnapshot {
            output: Some(AudioDeviceSnapshot {
                name: None,
                volume_percent,
                muted,
            }),
            ..AudioSnapshot::default()
        }
    }

    #[test]
    fn the_osd_shows_the_target_volume_before_wpctl_answers() {
        assert_eq!(
            predicted_level(VolumeRequest::Up(5), &cached(40, false), 100),
            Some(volume(45, false))
        );
        assert_eq!(
            predicted_level(VolumeRequest::ToggleMute, &cached(40, false), 100),
            Some(volume(40, true))
        );
        assert_eq!(
            predicted_level(VolumeRequest::Up(5), &AudioSnapshot::default(), 100),
            None,
            "nothing cached: wait for the reply instead of guessing"
        );
    }

    #[test]
    fn the_reply_corrects_the_osd_only_when_the_guess_was_off() {
        let guess = Some(volume(45, false));
        assert_eq!(reconcile_level(guess, volume(45, false)), None);
        assert_eq!(
            reconcile_level(guess, volume(44, false)),
            Some(volume(44, false))
        );
        assert_eq!(
            reconcile_level(None, volume(44, false)),
            Some(volume(44, false))
        );
    }

    fn volume(percent: u16, muted: bool) -> Level {
        Level {
            kind: LevelKind::Volume,
            percent,
            muted,
        }
    }

    #[test]
    fn the_level_bar_glides_and_snaps_when_animations_are_off() {
        let step = glide_toward(0.0, 1.0, 16.0, true);
        assert!(step > 0.0 && step < 1.0, "an eased step, not a jump");
        assert_eq!(glide_toward(0.0, 1.0, 16.0, false), 1.0);
        assert_eq!(glide_toward(0.9995, 1.0, 16.0, true), 1.0);
        assert_eq!(glide_toward(0.4, 0.4, 16.0, true), 0.4);
    }

    #[test]
    fn a_toast_stays_longer_for_longer_text_and_never_more_than_five_seconds() {
        assert_eq!(toast_duration_ms("short"), 1450);
        assert_eq!(toast_duration_ms("x".repeat(10).as_str()), 1700);
        assert_eq!(toast_duration_ms("x".repeat(200).as_str()), 5000);
    }

    #[test]
    fn a_level_a_key_just_showed_is_not_shown_again() {
        let level = volume(45, false);
        let now = crate::clock::origin() + Duration::from_secs(10);
        assert!(is_new_level_at(None, level, now));
        assert!(
            !is_new_level_at(Some((level, now)), level, now),
            "the echo of our own change"
        );
        assert!(
            is_new_level_at(Some((level, now)), volume(50, false), now),
            "a different level"
        );
        let long_ago = now - Duration::from_secs(5);
        assert!(
            is_new_level_at(Some((level, long_ago)), level, now),
            "the same level later is news"
        );
    }

    #[test]
    fn a_level_picks_its_icon_fill_and_text() {
        assert_eq!(volume(0, false).icon_name(), "audio-volume-muted-symbolic");
        assert_eq!(volume(20, false).icon_name(), "audio-volume-low-symbolic");
        assert_eq!(
            volume(50, false).icon_name(),
            "audio-volume-medium-symbolic"
        );
        assert_eq!(volume(100, false).icon_name(), "audio-volume-high-symbolic");
        assert_eq!(
            volume(130, false).icon_name(),
            "audio-volume-overamplified-symbolic"
        );
        assert_eq!(volume(70, true).icon_name(), "audio-volume-muted-symbolic");
        assert_eq!(
            volume(130, false).fraction(),
            1.0,
            "boost fills the bar, no more"
        );
        assert_eq!(volume(70, true).fraction(), 0.0);
        assert_eq!(volume(70, true).text(), "Muted");
        assert_eq!(volume(45, false).text(), "45%");
        let mic = Level {
            kind: LevelKind::Microphone,
            percent: 80,
            muted: true,
        };
        assert_eq!(mic.icon_name(), "microphone-sensitivity-muted-symbolic");
        let light = Level {
            kind: LevelKind::Brightness,
            percent: 30,
            muted: false,
        };
        assert_eq!(light.icon_name(), "display-brightness-symbolic");
    }

    #[test]
    fn app_icon_outside_icon_dirs_is_ignored() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().to_path_buf();
        let icons = root.join("icons");
        std::fs::create_dir_all(&icons).unwrap();
        let inside = icons.join("app.png");
        std::fs::write(&inside, b"not really a png").unwrap();
        let outside = root.join("secret.png");
        std::fs::write(&outside, b"secret").unwrap();
        let link = icons.join("link.png");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let a_directory = icons.join("a-directory");
        std::fs::create_dir_all(&a_directory).unwrap();

        let dirs = vec![icons];
        assert_eq!(
            safe_icon_path_in(&dirs, &inside.to_string_lossy()),
            Some(inside.canonicalize().unwrap()),
            "a regular file inside the icon dirs is accepted"
        );
        assert!(
            safe_icon_path_in(&dirs, &format!("file://{}", inside.display())).is_some(),
            "the file:// form works too"
        );

        // Theme names fall through to the icon theme, everything else is ignored.
        assert!(safe_icon_path_in(&dirs, "firefox").is_none());
        assert!(safe_icon_path_in(&dirs, &outside.to_string_lossy()).is_none());
        assert!(
            safe_icon_path_in(&dirs, &link.to_string_lossy()).is_none(),
            "a symlink is resolved and then rejected"
        );
        assert!(safe_icon_path_in(&dirs, &a_directory.to_string_lossy()).is_none());
        assert!(safe_icon_path_in(&dirs, "/etc/hostname").is_none());
    }

    #[test]
    fn an_icon_linked_into_the_store_is_accepted() {
        // NixOS: the icon dir is a tree of links into per-package store paths.
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let store = root.join("store");
        let icons = root.join("profile/share/icons");
        std::fs::create_dir_all(store.join("pkg/share/icons")).unwrap();
        std::fs::create_dir_all(&icons).unwrap();
        let target = store.join("pkg/share/icons/app.png");
        std::fs::write(&target, b"png").unwrap();
        let link = icons.join("app.png");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let elsewhere = root.join("secret.png");
        std::fs::write(&elsewhere, b"secret").unwrap();
        let other_link = icons.join("secret.png");
        std::os::unix::fs::symlink(&elsewhere, &other_link).unwrap();
        let dirs = vec![icons.clone()];

        assert_eq!(
            safe_icon_path_with_store(&dirs, &store, &link.to_string_lossy()),
            Some(target.clone())
        );
        // A link elsewhere is still refused, and so is a store file named
        // through `..` or from outside the icon dirs.
        assert!(safe_icon_path_with_store(&dirs, &store, &other_link.to_string_lossy()).is_none());
        let climbing = format!("{}/../../../store/pkg/share/icons/app.png", icons.display());
        assert!(safe_icon_path_with_store(&dirs, &store, &climbing).is_none());
        assert!(safe_icon_path_with_store(&dirs, &store, &target.to_string_lossy()).is_none());
    }

    #[test]
    fn an_icon_dir_reached_through_a_link_is_canonicalized() {
        // Silverblue: /home links to /var/home, so the dir named on the search
        // path is not a prefix of the icon's real path.
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let real = root.join("var/home/icons");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(root.join("var/home"), root.join("home")).unwrap();
        let icon = real.join("app.png");
        std::fs::write(&icon, b"png").unwrap();
        let dirs = vec![root.join("home/icons")];

        assert_eq!(
            safe_icon_path_in(&dirs, &root.join("home/icons/app.png").to_string_lossy()),
            Some(icon)
        );
    }
    #[test]
    fn the_exit_timer_is_pushed_back_by_every_key_press() {
        let first = crate::clock::origin();
        let held = first + Duration::from_millis(900);
        assert!(exit_deadline(held) > exit_deadline(first));
        // The timer armed by the first press fires before the second press's
        // deadline: it must not quit.
        assert!(!exit_is_due(exit_deadline(held), exit_deadline(first)));
        assert!(exit_is_due(exit_deadline(held), exit_deadline(held)));
        assert!(
            exit_deadline(first) - first >= Duration::from_millis(LEVEL_VISIBLE_MS),
            "the OSD is never cut short"
        );
    }

    #[test]
    fn dropping_a_cache_slot_empties_it_and_tolerates_a_borrowed_one() {
        let cell = RefCell::new(Some(1));
        drop_cached(&cell);
        assert!(cell.borrow().is_none());
        let cell = RefCell::new(Some(1));
        let _held = cell.borrow();
        drop_cached(&cell);
        assert!(_held.is_some(), "a borrowed slot is left alone, no panic");
    }

    #[test]
    fn an_icon_load_is_refused_when_its_toast_is_gone() {
        // No OSD has been built in this process (building one needs a display),
        // so the fail-closed direction is what can be asserted here: a load whose
        // generation no longer matches must not touch the surface.
        assert!(!is_current_notification_generation(0));
        assert!(!is_current_notification_generation(7));
    }

    fn toast(id: u32) -> NotificationToast {
        NotificationToast {
            id,
            app_name: String::new(),
            summary: format!("n{id}"),
            body: String::new(),
            app_icon: String::new(),
            expire_timeout_ms: -1,
            critical: false,
        }
    }

    #[test]
    fn the_card_stacks_replaces_and_reports_what_overflows() {
        let mut card = CardState::default();
        assert!(matches!(card.offer(toast(1), false), Offer::Show(_)));
        assert!(matches!(card.offer(toast(2), true), Offer::Waiting(_)));
        assert!(matches!(card.offer(toast(3), true), Offer::Waiting(_)));
        // A waiting one is replaced in place, the visible one redrawn.
        assert!(matches!(card.offer(toast(2), true), Offer::Waiting(_)));
        assert!(matches!(card.offer(toast(1), true), Offer::Show(_)));
        assert!(matches!(
            card.offer(toast(4), true),
            Offer::Overflow(4, Some(badge)) if badge == "+3"
        ));

        card.hide();
        // While the card fades out, a replacement of a waiting one jumps in
        // and does not show a second time later.
        assert!(matches!(card.offer(toast(2), false), Offer::Show(_)));
        assert_eq!(card.advance().map(|frame| frame.entry.id), Some(3));
        assert!(card.advance().is_none());
        assert_eq!(card.badge(), None);
    }
}
