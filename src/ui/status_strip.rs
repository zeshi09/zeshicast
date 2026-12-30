use chrono::Local;
use gtk::glib;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Label, Orientation};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use crate::services::audio::AudioSnapshot;
use crate::services::battery::BatterySnapshot;
use crate::services::media::MediaSnapshot;
use crate::services::network::NetworkSnapshot;

#[derive(Clone)]
pub struct StatusStrip {
    /// Holds the clock and the date: hidden with them, or its spacing shifts
    /// the first chip off the edge.
    left: GtkBox,
    root: GtkBox,
    clock: Label,
    date: Label,
    network: Chip,
    battery: Chip,
    audio: Chip,
    media: Chip,
    layout: Chip,
    /// What the current view's list holds or where it acts, in place of the
    /// chips (see `set_footer_context`).
    context: Label,
    /// The chips enabled through the `status_items` preference.
    items: Rc<RefCell<HashSet<String>>>,
    /// In a sub-view the footer keeps the clock and one chip (`set_compact`):
    /// `Some(own)`, where `own` is the chip the view itself is about.
    compact: Rc<Cell<Option<Option<&'static str>>>>,
}

/// The chips a sub-view's footer may keep, most telling first, for the
/// chip the view is about (direction C mocks): the volume under the player
/// and the networks, the track under the volume, the connection elsewhere.
fn compact_order(own: Option<&str>) -> [&'static str; 3] {
    match own {
        Some("media" | "network") => ["audio", "media", "network"],
        Some("audio") => ["media", "network", "audio"],
        _ => ["network", "media", "audio"],
    }
}

/// The one chip a sub-view's footer keeps: the first of [`compact_order`]
/// that has something to show, skipping the one the view is about (Audio
/// does not repeat the volume it shows in large).
fn compact_chip<'a>(shown: impl Fn(&str) -> bool, own: Option<&str>) -> Option<&'a str> {
    compact_order(own)
        .into_iter()
        .find(|name| Some(*name) != own && shown(name))
}

/// Whether a chip should be on screen. `has_data` is what the latest snapshot
/// says; the preference wins, so a snapshot can never resurrect a chip the user
/// turned off (M-8).
fn chip_visible(enabled: &HashSet<String>, name: &str, has_data: bool) -> bool {
    has_data && enabled.contains(name)
}

impl StatusStrip {
    pub fn new() -> Self {
        // Direction C: the left half of the one footer — the time, then the
        // status items, all on the left.
        let root = GtkBox::new(Orientation::Horizontal, 14);
        root.add_css_class("status-strip");
        root.set_valign(gtk::Align::Center);

        // Left side: clock + date
        let left = GtkBox::new(Orientation::Horizontal, 6);
        left.set_valign(gtk::Align::Center);

        let clock = Label::new(None);
        clock.add_css_class("status-time");
        clock.set_xalign(0.0);
        clock.set_valign(gtk::Align::Center);

        let date = Label::new(None);
        date.add_css_class("status-date");
        date.set_xalign(0.0);
        date.set_valign(gtk::Align::Center);

        left.append(&clock);
        left.append(&date);

        // Status chips
        let right = GtkBox::new(Orientation::Horizontal, 14);
        right.set_valign(gtk::Align::Center);

        let network = status_chip();
        let battery = status_chip();
        let audio = status_chip();
        let media = status_chip();
        let layout = status_chip();

        right.append(&network.root);
        right.append(&battery.root);
        right.append(&audio.root);
        right.append(&media.root);
        right.append(&layout.root);

        let context = Label::new(None);
        context.add_css_class("status-context");
        context.set_valign(gtk::Align::Center);
        context.set_ellipsize(gtk::pango::EllipsizeMode::End);
        context.set_visible(false);

        root.append(&left);
        root.append(&context);
        root.append(&right);

        let strip = Self {
            root,
            left,
            clock,
            date,
            network,
            battery,
            audio,
            media,
            layout,
            context,
            items: Rc::new(RefCell::new(default_items())),
            compact: Rc::new(Cell::new(None)),
        };
        strip.refresh();
        strip.start_clock();
        // A view's own context replaces the chips while it is shown.
        let strip_cb = strip.clone();
        strip
            .context
            .connect_visible_notify(move |_| strip_cb.apply_chips());
        strip
    }

    /// The label a view's footer context is shown in.
    pub(crate) fn context_label(&self) -> &Label {
        &self.context
    }

    /// Append the strip to `parent`, keeping the root box private.
    pub fn attach_to(&self, parent: &impl IsA<GtkBox>) {
        parent.as_ref().append(&self.root);
    }

    /// Show or hide the whole strip (the `show_status_strip` preference).
    pub fn set_shown(&self, shown: bool) {
        self.root.set_visible(shown);
    }

    pub fn set_items(&self, items: &[String]) {
        self.items.replace(items.iter().cloned().collect());
        let compact = self.compact.get().is_some();
        self.clock
            .set_visible(self.items.borrow().contains("clock"));
        self.date
            .set_visible(!compact && self.items.borrow().contains("date"));
        self.collapse_clock();
        self.apply_chips();
    }

    fn named_chips(&self) -> [(&Chip, &'static str); 5] {
        [
            (&self.network, "network"),
            (&self.battery, "battery"),
            (&self.audio, "audio"),
            (&self.media, "media"),
            (&self.layout, "layout"),
        ]
    }

    /// Show each chip that is enabled and has data; in a sub-view, only the
    /// one [`compact_chip`] picks.
    fn apply_chips(&self) {
        let items = self.items.borrow();
        let wanted = |chip: &Chip, name: &str| chip_visible(&items, name, chip.has_data.get());
        let chips = self.named_chips();
        let kept = self.compact.get().map(|own| {
            compact_chip(
                |name| chips.iter().any(|(chip, n)| *n == name && wanted(chip, n)),
                own,
            )
        });
        let context_shown = self.context.is_visible();
        for (chip, name) in chips {
            let shown = !context_shown
                && match kept {
                    None => wanted(chip, name),
                    Some(kept) => kept == Some(name),
                };
            chip.root.set_visible(shown);
        }
    }

    /// Hide the clock and date where the view shows them in large (the
    /// dashboard); elsewhere they follow `status_items`.
    pub fn show_clock(&self, shown: bool) {
        let items = self.items.borrow();
        self.clock.set_visible(shown && items.contains("clock"));
        self.date.set_visible(shown && items.contains("date"));
        self.collapse_clock();
    }

    fn collapse_clock(&self) {
        let shown = self.clock.get_visible() || self.date.get_visible();
        self.left.set_visible(shown);
        // A chip first in the strip puts its ink on the edge, not its padding.
        if shown {
            self.root.remove_css_class("chips-first");
        } else {
            self.root.add_css_class("chips-first");
        }
    }

    /// A sub-view's key hints share the footer: keep the clock and one chip
    /// there, never `own_chip` (the one the view shows in large). `None`
    /// shows every enabled chip again (Root, the dashboard).
    pub fn set_compact(&self, compact: Option<Option<&'static str>>) {
        self.compact.set(compact);
        if compact.is_some() {
            self.date.set_visible(false);
            self.collapse_clock();
        }
        self.apply_chips();
    }

    fn show_chip(&self, chip: &Chip, _name: &str, has_data: bool) {
        chip.has_data.set(has_data);
        self.apply_chips();
    }

    fn refresh(&self) {
        let now = Local::now();
        self.clock.set_text(&now.format("%H:%M").to_string());
        self.date.set_text(&now.format("%a %d %b").to_string());
    }

    /// The time is right in the first frame after showing (L1): redraw on
    /// map, then on each minute boundary while mapped. Unmapping cancels the
    /// pending tick (R4.7), so a hidden palette does not wake the main loop.
    fn start_clock(&self) {
        let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        {
            let strip = self.clone();
            let timer = Rc::clone(&timer);
            self.root.connect_map(move |_| {
                strip.refresh();
                schedule_minute_tick(strip.clone(), Rc::clone(&timer));
            });
        }
        {
            let timer = Rc::clone(&timer);
            self.root.connect_unmap(move |_| {
                if let Some(id) = timer.borrow_mut().take() {
                    id.remove();
                }
            });
        }
    }

    pub fn set_network_snapshot(&self, snapshot: &NetworkSnapshot) {
        let iface = snapshot
            .interfaces
            .iter()
            .find(|i| i.name != "lo" && i.state == "up")
            .or_else(|| snapshot.interfaces.iter().find(|i| i.name != "lo"));
        let Some(iface) = iface else {
            self.show_chip(&self.network, "network", false);
            return;
        };
        let connected = iface.state == "up";
        let label = if iface.is_wireless {
            "Wi-Fi"
        } else {
            "Ethernet"
        };
        let icon = if iface.is_wireless {
            "network-wireless-symbolic"
        } else {
            "network-wired-symbolic"
        };
        self.network.set(icon, label);
        self.show_chip(&self.network, "network", true);
        if connected {
            self.network.root.add_css_class("active");
        } else {
            self.network.root.remove_css_class("active");
        }
    }

    pub fn set_battery_snapshot(&self, snapshot: &BatterySnapshot) {
        let Some(battery) = snapshot.primary() else {
            self.show_chip(&self.battery, "battery", false);
            return;
        };
        let capacity = battery
            .capacity_percent
            .map(|v| format!("{v}%"))
            .unwrap_or_else(|| "?".to_string());
        let charging = battery.status.as_deref() == Some("Charging");
        let icon = if charging {
            "battery-good-charging-symbolic"
        } else {
            "battery-good-symbolic"
        };
        self.battery.set(icon, &capacity);
        self.show_chip(&self.battery, "battery", true);
        if charging {
            self.battery.root.add_css_class("active");
        } else {
            self.battery.root.remove_css_class("active");
        }
    }

    pub fn set_audio_snapshot(&self, snapshot: &AudioSnapshot) {
        let Some(output) = &snapshot.output else {
            self.show_chip(&self.audio, "audio", false);
            return;
        };
        let (icon, text) = if output.muted {
            ("audio-volume-muted-symbolic", "Muted".to_string())
        } else {
            (
                "audio-volume-high-symbolic",
                format!("{}%", output.volume_percent),
            )
        };
        self.audio.set(icon, &text);
        self.show_chip(&self.audio, "audio", true);
        if !output.muted {
            self.audio.root.add_css_class("active");
        } else {
            self.audio.root.remove_css_class("active");
        }
    }

    pub fn set_media_snapshot(&self, snapshot: &MediaSnapshot) {
        if snapshot.is_active() {
            let title = snapshot
                .title
                .as_deref()
                .or(snapshot.artist.as_deref())
                .unwrap_or("Media");
            let playing = snapshot.status.as_deref() == Some("Playing");
            let icon = if playing {
                "media-playback-start-symbolic"
            } else {
                "media-playback-pause-symbolic"
            };
            // Truncate by chars, not bytes — byte slicing panics on multi-byte
            // UTF-8 (e.g. Cyrillic track titles).
            let short_title = if title.chars().count() > 18 {
                let head: String = title.chars().take(16).collect();
                format!("{head}…")
            } else {
                title.to_string()
            };
            self.media.set(icon, &short_title);
            self.show_chip(&self.media, "media", true);
            if playing {
                self.media.root.add_css_class("active");
            } else {
                self.media.root.remove_css_class("active");
            }
        } else {
            self.show_chip(&self.media, "media", false);
        }
    }

    pub fn set_keyboard_layout(&self, code: Option<&str>) {
        let Some(code) = code.filter(|c| !c.is_empty()) else {
            self.show_chip(&self.layout, "layout", false);
            return;
        };
        self.layout
            .set("input-keyboard-symbolic", &code.to_uppercase());
        self.show_chip(&self.layout, "layout", true);
        self.layout.root.add_css_class("active");
    }
}

impl Default for StatusStrip {
    fn default() -> Self {
        Self::new()
    }
}

fn default_items() -> HashSet<String> {
    [
        "clock", "date", "network", "battery", "audio", "media", "layout",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// One chip: a theme icon and its text. Unicode glyphs (✻ ♦ ♩ ⌨) used to
/// stand in for the icons and did not say what the chip was about.
#[derive(Clone)]
struct Chip {
    root: GtkBox,
    icon: gtk::Image,
    text: Label,
    /// The latest snapshot has something for this chip to show.
    has_data: Rc<Cell<bool>>,
}

impl Chip {
    fn set(&self, icon: &str, text: &str) {
        self.icon.set_icon_name(Some(icon));
        self.text.set_text(text);
    }
}

fn status_chip() -> Chip {
    let root = GtkBox::new(Orientation::Horizontal, 5);
    root.add_css_class("status-chip");
    root.set_valign(gtk::Align::Center);
    root.set_visible(false);
    let icon = gtk::Image::new();
    icon.set_pixel_size(12);
    let text = Label::new(None);
    // At a large font size the chip gives way, not the window's width.
    text.set_ellipsize(gtk::pango::EllipsizeMode::End);
    root.append(&icon);
    root.append(&text);
    Chip {
        root,
        icon,
        text,
        has_data: Rc::new(Cell::new(false)),
    }
}

/// Milliseconds from `now` to the next minute boundary, plus a little so
/// the tick lands after it, not just before.
fn ms_until_next_minute(now: chrono::DateTime<Local>) -> u64 {
    use chrono::Timelike;
    let into_minute =
        u64::from(now.second()) * 1000 + u64::from(now.timestamp_subsec_millis().min(999));
    60_000 - into_minute + 50
}

fn schedule_minute_tick(strip: StatusStrip, timer: Rc<RefCell<Option<glib::SourceId>>>) {
    let delay = ms_until_next_minute(Local::now());
    let pending = Rc::clone(&timer);
    let id = glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
        pending.borrow_mut().take();
        if !crate::ui::hidden() {
            strip.refresh();
        }
        schedule_minute_tick(strip, Rc::clone(&pending));
    });
    // A tick still pending is stopped, not orphaned: an overwritten id
    // would leave it rescheduling itself with nothing able to remove it.
    let previous = timer.borrow_mut().replace(id);
    if let Some(previous) = previous {
        previous.remove();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_ticks_just_after_each_minute() {
        use chrono::TimeZone;
        let at = |s: u32, ms: u32| {
            Local.with_ymd_and_hms(2026, 11, 3, 12, 30, s).unwrap()
                + chrono::Duration::milliseconds(i64::from(ms))
        };
        assert_eq!(ms_until_next_minute(at(0, 0)), 60_050);
        assert_eq!(ms_until_next_minute(at(59, 900)), 150);
        assert_eq!(ms_until_next_minute(at(30, 0)), 30_050);
    }

    #[test]
    fn a_disabled_chip_stays_hidden_when_a_snapshot_arrives() {
        let enabled = ["clock", "date"]
            .into_iter()
            .map(String::from)
            .collect::<HashSet<_>>();

        assert!(chip_visible(&enabled, "clock", true));
        assert!(!chip_visible(&enabled, "clock", false), "no data, no chip");
        assert!(
            !chip_visible(&enabled, "network", true),
            "arriving data must not override the status_items preference"
        );
    }

    #[test]
    fn a_sub_view_keeps_one_chip_and_never_its_own() {
        let all = |_: &str| true;
        assert_eq!(compact_chip(all, None), Some("network"));
        assert_eq!(compact_chip(all, Some("media")), Some("audio"));
        assert_eq!(compact_chip(all, Some("network")), Some("audio"));
        assert_eq!(compact_chip(all, Some("audio")), Some("media"));
        let no_audio = |name: &str| name != "audio";
        assert_eq!(compact_chip(no_audio, Some("network")), Some("media"));
        assert_eq!(compact_chip(no_audio, Some("media")), Some("network"));
        assert_eq!(compact_chip(|_| false, None), None);
        assert_eq!(
            compact_chip(|name| name == "battery", None),
            None,
            "battery and layout stay off a sub-view's footer"
        );
    }

    #[test]
    fn default_items_show_every_chip() {
        let enabled = default_items();
        for name in [
            "clock", "date", "network", "battery", "audio", "media", "layout",
        ] {
            assert!(
                chip_visible(&enabled, name, true),
                "{name} is on by default"
            );
        }
    }
}
