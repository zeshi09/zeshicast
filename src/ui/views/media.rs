use crate::services::media::MediaSnapshot;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Image, Label, Orientation};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The centred column the cover, the track and the transport share (px).
const MEDIA_COLUMN_WIDTH: i32 = 520;
/// The cover's edge (px): the view's one large element.
const MEDIA_ART_SIZE: i32 = 220;

/// How long a seek may take to show up in the player's position before the
/// scrubber gives up on it (M-8).
const SEEK_SETTLE: Duration = Duration::from_millis(1_500);
/// A position this close to the requested one counts as "the seek landed".
const SEEK_TOLERANCE_SECS: f64 = 0.5;

/// Keeps the player's position from fighting the user's finger.
///
/// The refresh tick writes `snapshot.position_secs` into the scrubber, but a
/// seek takes up to a second to be reflected by the player -- and until then the
/// snapshot still holds the *old* position. So every seek was immediately undone
/// on screen: the knob snapped back under the finger and only jumped forward once
/// the player caught up.
#[derive(Default)]
struct ScrubState {
    /// Position the user asked for, and when the request went out.
    pending: RefCell<Option<(f64, Instant)>>,
}

impl ScrubState {
    fn requested(&self, now: Instant, target: f64) {
        *self.pending.borrow_mut() = Some((target, now));
    }

    /// Whether a snapshot position should be written into the slider.
    fn accepts_snapshot(&self, now: Instant, position: f64) -> bool {
        let mut pending = self.pending.borrow_mut();
        let Some((target, requested_at)) = *pending else {
            return true;
        };

        if (position - target).abs() <= SEEK_TOLERANCE_SECS {
            // The player caught up; from here its position is the truth again.
            *pending = None;
            return true;
        }
        if now.duration_since(requested_at) >= SEEK_SETTLE {
            // The seek never landed (unsupported by the player, or it failed).
            // Freezing the scrubber forever would be worse than a wrong position.
            *pending = None;
            return true;
        }
        false
    }
}

#[derive(Clone)]
pub struct MediaView {
    pub root: GtkBox,
    pub player: Label,
    pub status: Label,
    pub title: Label,
    pub previous: Button,
    pub play_pause: Button,
    pub next: Button,
    pub scrubber: gtk::Scale,
    pub time_pos: Label,
    pub time_total: Label,
    pub art_picture: Image,
    pub art_icon: Image,
    /// The player block (art, track, scrubber, transport); hidden when no player runs.
    player_box: GtkBox,
    /// Shown instead of `player_box` when no player runs.
    empty: GtkBox,
    /// Last art URL we loaded, so we don't refetch on every refresh tick.
    art_url: Rc<RefCell<Option<String>>>,
    scrub: Rc<ScrubState>,
}

impl MediaView {
    /// Whether a player is shown (the transport keys have something to drive).
    pub fn has_player(&self) -> bool {
        // `get_visible`, not `is_visible` (which also needs the page shown).
        self.player_box.get_visible()
    }

    /// Calls `f` whenever a player appears or goes away, so whatever depends on
    /// [`Self::has_player`] (the footer hints) can follow.
    pub fn connect_player_changed(&self, f: impl Fn() + 'static) {
        self.player_box.connect_visible_notify(move |_| f());
    }
}

pub fn media_view(snapshot: &MediaSnapshot) -> MediaView {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);
    root.set_margin_top(20);
    root.set_margin_bottom(18);
    root.set_margin_start(crate::ui::EDGE);
    root.set_margin_end(crate::ui::EDGE);

    // The player block is one widget so it can give way to the empty state.
    // Direction C: a large cover, the track and the transport, centred in the
    // view as one column.
    let player_box = GtkBox::new(Orientation::Vertical, 0);
    player_box.set_vexpand(true);
    player_box.set_valign(gtk::Align::Center);
    player_box.set_halign(gtk::Align::Center);
    player_box.set_width_request(MEDIA_COLUMN_WIDTH);
    root.append(&player_box);
    let empty = crate::ui::empty_state::empty_state(
        "audio-x-generic-symbolic",
        "No active player",
        "Start a media player and it appears here",
    );
    root.append(&empty);

    // ── Album art + track info ───────────────────────────────────────────────
    let info_row = GtkBox::new(Orientation::Vertical, 24);
    info_row.set_margin_bottom(24);

    let art = GtkBox::new(Orientation::Vertical, 0);
    art.set_width_request(MEDIA_ART_SIZE);
    art.set_height_request(MEDIA_ART_SIZE);
    art.add_css_class("media-art");
    // Clip the cover to the art box's rounded corners.
    art.set_overflow(gtk::Overflow::Hidden);
    art.set_valign(gtk::Align::Start);
    art.set_halign(gtk::Align::Center);
    // Block the inner icon's expand (used to centre the glyph) from propagating
    // out and stretching the art box / info row.
    art.set_hexpand(false);
    art.set_vexpand(false);
    let art_icon = Image::from_icon_name("audio-x-generic-symbolic");
    art_icon.set_pixel_size(64);
    art_icon.set_vexpand(true);
    art_icon.set_hexpand(true);
    art_icon.set_valign(gtk::Align::Center);
    art_icon.set_halign(gtk::Align::Center);
    art_icon.add_css_class("media-art-icon");
    art.append(&art_icon);

    // Real album art (shown instead of the generic icon once loaded). A fixed-size
    // Image scales the (large) cover texture to the art box.
    let art_picture = Image::new();
    art_picture.set_pixel_size(MEDIA_ART_SIZE);
    art_picture.add_css_class("media-art-image");
    art_picture.set_visible(false);
    art.append(&art_picture);
    info_row.append(&art);

    let track_info = GtkBox::new(Orientation::Vertical, 4);
    track_info.set_valign(gtk::Align::Center);
    track_info.set_hexpand(true);

    let title = Label::new(Some("No active player"));
    title.add_css_class("media-title");
    title.set_xalign(0.5);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);

    // Artist line.
    let player = Label::new(None);
    player.add_css_class("media-artist");
    player.set_xalign(0.5);
    player.set_ellipsize(gtk::pango::EllipsizeMode::End);

    // "album · player" meta line.
    let status = Label::new(None);
    status.add_css_class("media-meta");
    status.set_xalign(0.5);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);

    track_info.append(&title);
    track_info.append(&player);
    track_info.append(&status);
    info_row.append(&track_info);
    player_box.append(&info_row);

    // ── Scrubber (GtkScale) ──────────────────────────────────────────────────
    let scrubber = gtk::Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    scrubber.set_draw_value(false);
    scrubber.set_hexpand(true);
    scrubber.set_margin_bottom(4);
    player_box.append(&scrubber);

    // Time labels
    let time_row = GtkBox::new(Orientation::Horizontal, 0);
    // Line the times up with the scrubber's track, not its outer box.
    time_row.set_margin_start(12);
    time_row.set_margin_end(12);
    let time_pos = Label::new(Some("0:00"));
    time_pos.add_css_class("clipboard-time");
    time_pos.set_xalign(0.0);
    let time_spacer = GtkBox::new(Orientation::Horizontal, 0);
    time_spacer.set_hexpand(true);
    let time_total = Label::new(Some("0:00"));
    time_total.add_css_class("clipboard-time");
    time_total.set_xalign(1.0);
    time_row.append(&time_pos);
    time_row.append(&time_spacer);
    time_row.append(&time_total);
    player_box.append(&time_row);

    // ── Playback controls ────────────────────────────────────────────────────
    let controls = GtkBox::new(Orientation::Horizontal, 24);
    controls.set_halign(gtk::Align::Center);
    controls.set_margin_top(18);

    let previous = media_ctrl_btn("media-skip-backward-symbolic", "Previous", "media-btn-skip");
    let seek_back = media_ctrl_btn(
        "media-seek-backward-symbolic",
        "Seek back 10s",
        "media-btn-seek",
    );
    let play_pause = media_play_btn("media-playback-start-symbolic");
    let seek_fwd = media_ctrl_btn(
        "media-seek-forward-symbolic",
        "Seek forward 10s",
        "media-btn-seek",
    );
    let next = media_ctrl_btn("media-skip-forward-symbolic", "Next", "media-btn-skip");

    // Wire MPRIS controls (direct D-Bus, no playerctl).
    previous.connect_clicked(|_| {
        crate::services::media::media_control(crate::services::media::MediaControl::Previous)
    });
    next.connect_clicked(|_| {
        crate::services::media::media_control(crate::services::media::MediaControl::Next)
    });
    play_pause.connect_clicked(|_| {
        crate::services::media::media_control(crate::services::media::MediaControl::PlayPause)
    });
    seek_back.connect_clicked(|_| {
        crate::services::media::media_control(crate::services::media::MediaControl::SeekBy(
            -10_000_000,
        ))
    });
    seek_fwd.connect_clicked(|_| {
        crate::services::media::media_control(crate::services::media::MediaControl::SeekBy(
            10_000_000,
        ))
    });
    let scrub_state = Rc::new(ScrubState::default());
    scrubber.connect_change_value({
        let state = Rc::clone(&scrub_state);
        move |scale, _, val| {
            // Relative seek by the delta between the dragged value and the value
            // currently on screen. That base is our own, not the player's: while a
            // seek is pending `accepts_snapshot` keeps the snapshots out, so the
            // delta cannot be measured against a position the user never saw.
            let offset = ((val - scale.value()) * 1_000_000.0).round() as i64;
            state.requested(Instant::now(), val);
            crate::services::media::media_control(crate::services::media::MediaControl::SeekBy(
                offset,
            ));
            gtk::glib::Propagation::Proceed
        }
    });

    controls.append(&previous);
    controls.append(&seek_back);
    controls.append(&play_pause);
    controls.append(&seek_fwd);
    controls.append(&next);
    player_box.append(&controls);

    let view = MediaView {
        root,
        player,
        status,
        title,
        previous,
        play_pause,
        next,
        scrubber,
        time_pos,
        time_total,
        art_picture,
        art_icon,
        player_box,
        empty,
        art_url: Rc::new(RefCell::new(None)),
        scrub: scrub_state,
    };
    set_media_snapshot(&view, snapshot);
    view
}

fn media_ctrl_btn(icon_name: &str, tooltip: &str, css_class: &str) -> Button {
    // Symbolic icons (not emoji glyphs) so buttons stay crisp and recolour via
    // CSS. A square size_request keeps them perfectly round (border-radius 50%)
    // — otherwise a wide icon + button padding makes them oval.
    let btn = Button::from_icon_name(icon_name);
    btn.add_css_class(css_class);
    btn.set_tooltip_text(Some(tooltip));
    crate::ui::a11y::name(&btn, tooltip, None);
    let size = if css_class == "media-btn-seek" {
        36
    } else {
        32
    };
    btn.set_size_request(size, size);
    btn.set_halign(gtk::Align::Center);
    btn.set_valign(gtk::Align::Center);
    btn
}

fn media_play_btn(_icon: &str) -> Button {
    let btn = Button::from_icon_name("media-playback-pause-symbolic");
    btn.add_css_class("media-btn-primary");
    btn.set_tooltip_text(Some("Play or pause"));
    crate::ui::a11y::name(&btn, "Play or pause", None);
    btn.set_size_request(60, 60);
    btn.set_halign(gtk::Align::Center);
    btn.set_valign(gtk::Align::Center);
    btn
}

/// Swap the album art when the URL changes. `file://` loads synchronously;
/// `http(s)://` is fetched on a background thread (cached by URL so we don't
/// refetch on every refresh tick). Falls back to the generic audio icon when absent.
fn update_media_art(view: &MediaView, art_url: Option<&str>) {
    update_art(&view.art_picture, &view.art_icon, &view.art_url, art_url);
}

/// Show the cover at `art_url` in `picture`, or `icon` while there is none;
/// `current` remembers the URL so an unchanged one is not loaded again, and
/// so a late result for a track that moved on is dropped. The dashboard's
/// media card shares it.
pub(crate) fn update_art(
    picture: &Image,
    icon: &Image,
    current: &Rc<RefCell<Option<String>>>,
    art_url: Option<&str>,
) {
    if current.borrow().as_deref() == art_url {
        return; // unchanged — nothing to do
    }
    *current.borrow_mut() = art_url.map(str::to_string);

    let show_placeholder = || {
        picture.clear();
        picture.set_visible(false);
        icon.set_visible(true);
    };

    let Some(url) = art_url else {
        show_placeholder();
        return;
    };

    if url.starts_with("file://") {
        let Some(path) = crate::services::media::confine_art_path(url) else {
            show_placeholder();
            return;
        };
        // Decoded off the main thread; skip the result if the track moved on.
        let view_picture = picture.clone();
        let view_icon = icon.clone();
        let expected = url.to_string();
        let art_url = Rc::clone(current);
        crate::ui::thumbnails::load_file_async(
            path,
            crate::services::media::ART_MAX_BYTES,
            false,
            move |loaded| {
                if art_url.borrow().as_deref() != Some(expected.as_str()) {
                    return;
                }
                match loaded {
                    Some(loaded) => {
                        view_picture.set_property("paintable", &loaded.texture);
                        view_picture.set_visible(true);
                        view_icon.set_visible(false);
                    }
                    None => {
                        view_picture.clear();
                        view_picture.set_visible(false);
                        view_icon.set_visible(true);
                    }
                }
            },
        );
        return;
    }

    if !(url.starts_with("http://") || url.starts_with("https://")) {
        show_placeholder();
        return;
    }

    // Remote art: fetch off-thread under a deadline and a size cap (N-7), then
    // deliver bytes back to the UI thread.
    let fetch_url = url.to_string();
    let picture = picture.clone();
    let icon = icon.clone();
    let expected = url.to_string();
    let art_url = Rc::clone(current);
    crate::ui::worker::spawn_blocking_then(
        move || {
            ureq::get(&fetch_url)
                .timeout(crate::services::media::ART_TIMEOUT)
                .call()
                .ok()
                .and_then(|resp| {
                    let mut reader = resp.into_reader();
                    let buf = crate::services::media::read_capped(
                        &mut reader,
                        crate::services::media::ART_MAX_BYTES,
                    )
                    .ok()?;
                    (buf.len() as u64 <= crate::services::media::ART_MAX_BYTES).then_some(buf)
                })
        },
        move |bytes| {
            // Ignore if the track already moved on while we were fetching.
            if art_url.borrow().as_deref() != Some(expected.as_str()) {
                return;
            }
            // A failed fetch or decode shows the placeholder: the previous
            // track's cover must not stay up as this one's.
            let show = move |picture: &Image, icon: &Image, texture: Option<gtk::gdk::Texture>| {
                match texture {
                    Some(texture) => picture.set_property("paintable", &texture),
                    None => picture.clear(),
                }
                picture.set_visible(picture.paintable().is_some());
                icon.set_visible(picture.paintable().is_none());
            };
            let Some(bytes) = bytes else {
                show(&picture, &icon, None);
                return;
            };
            let picture = picture.clone();
            let icon = icon.clone();
            crate::ui::thumbnails::load_bytes_async(bytes, move |loaded| {
                // The decode is asynchronous too: check the track again.
                if art_url.borrow().as_deref() == Some(expected.as_str()) {
                    show(&picture, &icon, loaded.map(|loaded| loaded.texture));
                }
            });
        },
    );
}

fn fmt_secs(s: f64) -> String {
    let total = s as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// The line under the artist: the album, or the player when there is none.
/// (The player always stays in the title's tooltip; no dot-joined strings.)
fn meta_line(album: Option<&str>, player: &str) -> String {
    match album {
        Some(album) if !album.is_empty() => album.to_string(),
        _ => player.to_string(),
    }
}

/// Whether the player block or the empty state is on screen.
fn shows_player(snapshot: &MediaSnapshot) -> bool {
    snapshot.is_active()
}

pub fn set_media_snapshot(view: &MediaView, snapshot: &MediaSnapshot) {
    let active = shows_player(snapshot);
    view.player_box.set_visible(active);
    view.empty.set_visible(!active);
    // Accent only when a player is ready to be controlled.
    view.play_pause.set_sensitive(active);
    if active {
        view.play_pause.add_css_class("ready");
    } else {
        view.play_pause.remove_css_class("ready");
    }
    if active {
        // Title (bold) · artist · "album · player" — matches the mockup.
        view.title
            .set_text(snapshot.title.as_deref().unwrap_or("Unknown track"));
        view.player
            .set_text(snapshot.artist.as_deref().unwrap_or(""));

        let player = snapshot.player.as_deref().unwrap_or("");
        let meta = meta_line(snapshot.album.as_deref(), player);
        view.title
            .set_tooltip_text((!player.is_empty()).then_some(player));
        view.status.set_text(&meta);

        update_media_art(view, snapshot.art_url.as_deref());

        let is_playing = snapshot.status.as_deref() == Some("Playing");
        view.play_pause.set_icon_name(if is_playing {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        });

        if let Some(len) = snapshot.length_secs {
            view.scrubber.set_range(0.0, len);
            view.time_total.set_text(&fmt_secs(len));
        }
        if let Some(pos) = snapshot.position_secs
            && view.scrub.accepts_snapshot(Instant::now(), pos)
        {
            view.scrubber.set_value(pos);
            view.time_pos.set_text(&fmt_secs(pos));
        }
        view.scrubber.set_sensitive(snapshot.length_secs.is_some());
    } else {
        view.title.set_text("No active player");
        view.player
            .set_text("Start a media player to see MPRIS status");
        view.status.set_text("");
        update_media_art(view, None);
        view.play_pause
            .set_icon_name("media-playback-start-symbolic");
        view.scrubber.set_sensitive(false);
        view.time_pos.set_text("0:00");
        view.time_total.set_text("0:00");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_does_not_yank_the_scrubber_while_a_seek_is_in_flight() {
        let state = ScrubState::default();
        let requested_at = crate::clock::origin();
        state.requested(requested_at, 100.0);

        assert!(
            !state.accepts_snapshot(requested_at + Duration::from_millis(200), 12.0),
            "the player is still reporting the pre-seek position"
        );
        assert!(
            state.accepts_snapshot(requested_at + Duration::from_millis(600), 100.2),
            "the player caught up, so its position is the truth again"
        );
        assert!(
            state.accepts_snapshot(requested_at + Duration::from_secs(2), 100.9),
            "and later snapshots flow normally"
        );
    }

    #[test]
    fn a_player_that_never_catches_up_does_not_freeze_the_scrubber() {
        let state = ScrubState::default();
        let requested_at = crate::clock::origin();
        state.requested(requested_at, 100.0);

        assert!(!state.accepts_snapshot(requested_at, 12.0));
        assert!(
            state.accepts_snapshot(requested_at + SEEK_SETTLE, 12.0),
            "a seek that never landed must not block the UI for good"
        );
    }

    #[test]
    fn the_meta_line_is_the_album_or_else_the_player() {
        assert_eq!(meta_line(Some("Kind of Blue"), "mpv"), "Kind of Blue");
        assert_eq!(meta_line(Some(""), "mpv"), "mpv");
        assert_eq!(meta_line(None, "mpv"), "mpv");
    }

    #[test]
    fn no_player_and_no_title_means_the_empty_state() {
        let idle = MediaSnapshot::default();
        assert!(!shows_player(&idle));
        let playing = MediaSnapshot {
            player: Some("mpv".into()),
            ..MediaSnapshot::default()
        };
        assert!(shows_player(&playing));
    }

    #[test]
    fn snapshots_are_accepted_when_nothing_is_pending() {
        let state = ScrubState::default();
        assert!(state.accepts_snapshot(crate::clock::origin(), 42.0));
    }
}
