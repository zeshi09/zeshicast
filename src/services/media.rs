#[derive(Debug, Clone, Default)]
pub struct MediaSnapshot {
    pub player: Option<String>,
    pub status: Option<String>,
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
    pub art_url: Option<String>,
    pub position_secs: Option<f64>,
    pub length_secs: Option<f64>,
}

impl MediaSnapshot {
    pub fn is_active(&self) -> bool {
        self.player.is_some() || self.title.is_some()
    }
}

/// Cap and deadline for a remote artwork download (N-7).
pub(crate) const ART_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub(crate) const ART_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Resolve a `file://` artwork URI to a readable path, or `None`.
///
/// A session-bus peer chooses `mpris:artUrl`, so reading it must not block the
/// main loop on a FIFO, follow a symlink out of the user's own storage, or read
/// files outside it (N-7).
pub(crate) fn confine_art_path(uri: &str) -> Option<std::path::PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    // A URI escapes spaces and non-ASCII ("My%20Album"); the file has the
    // decoded name.
    let decoded = crate::services::clipboard_formats::percent_decode(raw);
    let canonical = std::path::Path::new(&decoded).canonicalize().ok()?;
    if !std::fs::metadata(&canonical).ok()?.is_file() {
        return None;
    }
    // The roots are canonical too: where /home is a link (/var/home on
    // Silverblue), every cover would otherwise fall outside them.
    let roots = [crate::config::home_dir(), std::env::temp_dir()];
    roots
        .iter()
        .any(|root| {
            canonical.starts_with(root)
                || root
                    .canonicalize()
                    .is_ok_and(|root| canonical.starts_with(root))
        })
        .then_some(canonical)
}

/// Read at most `cap + 1` bytes, so the caller can tell an over-cap response
/// from a complete one. Works on a boxed trait object, which `Read::take`
/// cannot (its `Self` must be `Sized`).
pub(crate) fn read_capped(reader: &mut dyn std::io::Read, cap: u64) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    while (buf.len() as u64) <= cap {
        let want = ((cap + 1) - buf.len() as u64).min(chunk.len() as u64) as usize;
        let read = std::io::Read::read(reader, &mut chunk[..want])?;
        if read == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..read]);
    }
    Ok(buf)
}

/// A playback control routed to the active MPRIS player over D-Bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaControl {
    PlayPause,
    Next,
    Previous,
    Stop,
    /// Seek by a relative offset in microseconds (negative = backwards).
    SeekBy(i64),
}

pub fn media_snapshot() -> MediaSnapshot {
    #[cfg(feature = "desktop")]
    {
        mpris::snapshot().unwrap_or_default()
    }
    #[cfg(not(feature = "desktop"))]
    {
        // No gio in this build, so MPRIS is out of reach (P5.1). Silent: the
        // poller asks every second, and a log line per second is noise.
        MediaSnapshot::default()
    }
}

pub fn media_control(control: MediaControl) {
    // The gateway tests execute a media action: with a session bus that would
    // pause the music of whoever runs them.
    if cfg!(test) {
        return;
    }
    #[cfg(feature = "desktop")]
    {
        mpris::control(control);
    }
    #[cfg(not(feature = "desktop"))]
    {
        // A control that does nothing looks like a broken player, so say why
        // instead of dropping it (P5.1).
        log::warn!("cannot send {control:?}: media control needs the `desktop` feature (or `gui`)");
    }
}

/// Direct MPRIS (org.mpris.MediaPlayer2) access over the session bus via gio —
/// no external `playerctl` dependency. Part of the `desktop` feature, not of the
/// widgets: the headless CLI controls players through this same path (P5.1).
#[cfg(feature = "desktop")]
mod mpris {
    use super::{MediaControl, MediaSnapshot};
    use crate::services::variant::{children, property_from_reply, unboxed};
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use glib::variant::ToVariant;

    const PREFIX: &str = "org.mpris.MediaPlayer2.";
    const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
    const APP_IFACE: &str = "org.mpris.MediaPlayer2";
    const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
    const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

    /// Per-call budget: a player that is hung (or being stopped) answers in
    /// milliseconds or not at all, and the poller runs every second (M-2).
    const CALL_TIMEOUT_MS: i32 = 250;
    /// Consecutive timeouts after which a player is parked.
    const STUCK_AFTER: u32 = 2;
    /// How long a parked player is left alone before it is tried again.
    const STUCK_RECHECK: Duration = Duration::from_secs(30);

    #[derive(Debug, Default)]
    struct PlayerHealth {
        timeouts: u32,
        parked_until: Option<Instant>,
    }

    /// Per-player health, so one hung player cannot hold the poller hostage.
    ///
    /// `ListNames` still lists a hung player; asking it for `PlaybackStatus`
    /// would then burn the whole timeout on every tick. After `STUCK_AFTER`
    /// consecutive timeouts the player is skipped until `STUCK_RECHECK` elapses.
    #[derive(Debug, Default)]
    struct HealthBook {
        entries: HashMap<String, PlayerHealth>,
    }

    impl HealthBook {
        fn should_query(&self, player: &str, now: Instant) -> bool {
            match self
                .entries
                .get(player)
                .and_then(|entry| entry.parked_until)
            {
                Some(until) => now >= until,
                None => true,
            }
        }

        fn record(&mut self, player: &str, timed_out: bool, now: Instant) {
            let entry = self.entries.entry(player.to_string()).or_default();
            if !timed_out {
                *entry = PlayerHealth::default();
                return;
            }
            entry.timeouts += 1;
            if entry.timeouts >= STUCK_AFTER {
                entry.timeouts = 0;
                entry.parked_until = Some(now + STUCK_RECHECK);
            }
        }

        /// Forget players that are no longer on the bus.
        fn retain(&mut self, players: &[String]) {
            self.entries.retain(|name, _| players.contains(name));
        }
    }

    fn health_book() -> &'static Mutex<HealthBook> {
        static BOOK: OnceLock<Mutex<HealthBook>> = OnceLock::new();
        BOOK.get_or_init(|| Mutex::new(HealthBook::default()))
    }

    /// Run `f` on the health book, locked only for that call. Never hold the
    /// lock across a D-Bus call: the UI thread takes it in `control_async`,
    /// and a hung player would freeze the UI while the poller waits on it.
    fn with_book<R>(f: impl FnOnce(&mut HealthBook) -> R) -> Option<R> {
        health_book().lock().ok().map(|mut book| f(&mut book))
    }

    fn is_timeout(error: &glib::Error) -> bool {
        error.matches(gio::IOErrorEnum::TimedOut)
    }

    fn session_bus() -> Option<gio::DBusConnection> {
        gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()
    }

    /// All `org.mpris.MediaPlayer2.*` bus names currently present.
    fn list_players(conn: &gio::DBusConnection) -> Vec<String> {
        let Ok(reply) = conn.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "ListNames",
            None,
            None,
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
        ) else {
            return Vec::new();
        };

        players_from_reply(&reply)
    }

    /// The MPRIS names in a `ListNames` reply (`(as,)`).
    fn players_from_reply(reply: &glib::Variant) -> Vec<String> {
        let Some(names) = reply.try_child_value(0) else {
            return Vec::new();
        };
        children(&names)
            .filter_map(|name| name.str().map(str::to_string))
            .filter(|name| name.starts_with(PREFIX))
            .collect()
    }

    /// Read one property and unbox its `v` wrapper.
    /// Read one property, unboxing its `v` wrapper. `Err` distinguishes a
    /// timeout (the player is hung) from a missing property, which the health
    /// book needs (M-2).
    fn get_prop(
        conn: &gio::DBusConnection,
        dest: &str,
        iface: &str,
        prop: &str,
    ) -> Result<Option<glib::Variant>, glib::Error> {
        let params = (iface, prop).to_variant();
        let reply = conn.call_sync(
            Some(dest),
            OBJECT_PATH,
            PROPS_IFACE,
            "Get",
            Some(&params),
            None,
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT_MS,
            gio::Cancellable::NONE,
        )?;
        Ok(property_from_reply(&reply))
    }

    /// MPRIS time values are spec'd as `x` (i64) but some players (Spotify) use
    /// `t` (u64) or `d` (f64) — accept any.
    fn variant_to_micros(value: &glib::Variant) -> Option<i64> {
        value
            .get::<i64>()
            .or_else(|| value.get::<u64>().map(|v| v as i64))
            .or_else(|| value.get::<f64>().map(|v| v as i64))
    }

    fn playback_status(
        conn: &gio::DBusConnection,
        dest: &str,
    ) -> Result<Option<String>, glib::Error> {
        Ok(get_prop(conn, dest, PLAYER_IFACE, "PlaybackStatus")?
            .and_then(|value| value.str().map(str::to_string)))
    }

    /// Pick the most relevant player: a Playing one first, otherwise the first
    /// that exists.
    fn pick_active(conn: &gio::DBusConnection, players: &[String], now: Instant) -> Option<String> {
        let mut fallback = None;
        for dest in players {
            if !with_book(|book| book.should_query(dest, now)).unwrap_or(true) {
                continue;
            }
            match playback_status(conn, dest) {
                Ok(status) => {
                    with_book(|book| book.record(dest, false, now));
                    if consider(&mut fallback, dest, status.as_deref()) {
                        return Some(dest.clone());
                    }
                }
                Err(error) => {
                    with_book(|book| book.record(dest, is_timeout(&error), now));
                }
            }
        }
        fallback
    }

    /// One step of the player choice: `true` when `dest` is Playing (the
    /// search ends), otherwise remember the first player as the fallback.
    fn consider(fallback: &mut Option<String>, dest: &str, status: Option<&str>) -> bool {
        if status == Some("Playing") {
            return true;
        }
        if fallback.is_none() {
            *fallback = Some(dest.to_string());
        }
        false
    }

    /// Friendly player name: the `Identity` property, else the bus-name suffix.
    fn display_name(conn: &gio::DBusConnection, dest: &str) -> String {
        if let Some(identity) = get_prop(conn, dest, APP_IFACE, "Identity")
            .ok()
            .flatten()
            .and_then(|v| {
                let s = v.str().map(str::to_string);
                s.filter(|s| !s.is_empty())
            })
        {
            return identity;
        }
        dest.strip_prefix(PREFIX).unwrap_or(dest).to_string()
    }

    pub fn snapshot() -> Option<MediaSnapshot> {
        let conn = session_bus()?;
        let players = list_players(&conn);
        with_book(|book| book.retain(&players));
        let now = Instant::now();

        let dest = pick_active(&conn, &players, now)?;

        let mut snapshot = MediaSnapshot {
            player: Some(display_name(&conn, &dest)),
            status: playback_status(&conn, &dest).ok().flatten(),
            ..Default::default()
        };

        let mut timed_out = false;
        match get_prop(&conn, &dest, PLAYER_IFACE, "Metadata") {
            Ok(Some(metadata)) => parse_metadata(&metadata, &mut snapshot),
            Ok(None) => {}
            Err(error) => timed_out |= is_timeout(&error),
        }
        match get_prop(&conn, &dest, PLAYER_IFACE, "Position") {
            Ok(position) => {
                snapshot.position_secs = position
                    .as_ref()
                    .and_then(variant_to_micros)
                    .filter(|&us| us >= 0)
                    .map(|us| us as f64 / 1_000_000.0);
            }
            Err(error) => timed_out |= is_timeout(&error),
        }
        with_book(|book| book.record(&dest, timed_out, Instant::now()));

        Some(snapshot)
    }

    /// Fill title/artist/album/art/length from an `a{sv}` MPRIS metadata dict.
    fn parse_metadata(metadata: &glib::Variant, snapshot: &mut MediaSnapshot) {
        for entry in children(metadata) {
            let Some(key_variant) = entry.try_child_value(0) else {
                continue;
            };
            let Some(key) = key_variant.str() else {
                continue;
            };
            let Some(value) = entry.try_child_value(1).as_ref().and_then(unboxed) else {
                continue;
            };

            match key {
                "xesam:title" => snapshot.title = value.str().map(str::to_string),
                "xesam:album" => snapshot.album = value.str().map(str::to_string),
                "mpris:artUrl" => snapshot.art_url = value.str().map(str::to_string),
                "xesam:artist" | "xesam:albumArtist" if snapshot.artist.is_none() => {
                    // An array of strings by the spec, a plain string from
                    // some players. The first non-empty one.
                    let listed = children(&value).find_map(|artist| {
                        artist.str().filter(|a| !a.is_empty()).map(String::from)
                    });
                    snapshot.artist = value
                        .str()
                        .filter(|artist| !artist.is_empty())
                        .map(String::from)
                        .or(listed);
                }
                "mpris:length" => {
                    snapshot.length_secs = variant_to_micros(&value)
                        .filter(|&us| us > 0)
                        .map(|us| us as f64 / 1_000_000.0);
                }
                _ => {}
            }
        }
    }

    /// Send `control` to the active player without ever blocking a running
    /// main loop. On the loop's own thread (the GTK UI) the whole chain
    /// (ListNames, status probes, the call) runs as futures; elsewhere (a
    /// worker, or the headless CLI, where no loop spins to drive a future)
    /// the blocking path is the right one and costs no UI frame. The app is
    /// held until the call went out (M2): without a daemon, closing the
    /// palette would otherwise end the loop before the player is asked.
    pub fn control(control: MediaControl) {
        if glib::MainContext::default().is_owner() {
            crate::services::app_hold::spawn_held(
                gio::Application::default(),
                control_async(control),
            );
        } else {
            control_blocking(control);
        }
    }

    fn control_blocking(control: MediaControl) {
        let Some(conn) = session_bus() else { return };
        let players = list_players(&conn);
        with_book(|book| book.retain(&players));
        let Some(dest) = pick_active(&conn, &players, Instant::now()) else {
            return;
        };

        let (method, params) = control_call(control);

        if let Err(error) = conn.call_sync(
            Some(&dest),
            OBJECT_PATH,
            PLAYER_IFACE,
            method,
            params.as_ref(),
            None,
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT_MS,
            gio::Cancellable::NONE,
        ) {
            log::warn!("media: {method} on {dest} failed: {error}");
        }
    }

    async fn control_async(control: MediaControl) {
        let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else {
            return;
        };
        let players = match conn
            .call_future(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "ListNames",
                None,
                None,
                gio::DBusCallFlags::NONE,
                1000,
            )
            .await
        {
            Ok(reply) => players_from_reply(&reply),
            Err(error) => {
                log::warn!("media: ListNames failed: {error}");
                return;
            }
        };
        let now = Instant::now();
        if let Ok(mut book) = health_book().lock() {
            book.retain(&players);
        }
        // The book is locked only around each lookup/record, never across an
        // await, so a slow player cannot hold the poller's lock.
        let mut fallback = None;
        let mut chosen = None;
        for dest in &players {
            if !health_book()
                .lock()
                .is_ok_and(|book| book.should_query(dest, now))
            {
                continue;
            }
            let status = get_prop_async(&conn, dest, PLAYER_IFACE, "PlaybackStatus").await;
            let timed_out = status.as_ref().err().is_some_and(is_timeout);
            if let Ok(mut book) = health_book().lock() {
                book.record(dest, timed_out, now);
            }
            if let Ok(status) = status {
                let status = status.and_then(|value| value.str().map(str::to_string));
                if consider(&mut fallback, dest, status.as_deref()) {
                    chosen = Some(dest.clone());
                    break;
                }
            }
        }
        let Some(dest) = chosen.or(fallback) else {
            return;
        };

        let (method, params) = control_call(control);
        if let Err(error) = conn
            .call_future(
                Some(&dest),
                OBJECT_PATH,
                PLAYER_IFACE,
                method,
                params.as_ref(),
                None,
                gio::DBusCallFlags::NONE,
                CALL_TIMEOUT_MS,
            )
            .await
        {
            log::warn!("media: {method} on {dest} failed: {error}");
        }
    }

    async fn get_prop_async(
        conn: &gio::DBusConnection,
        dest: &str,
        iface: &str,
        prop: &str,
    ) -> Result<Option<glib::Variant>, glib::Error> {
        let params = (iface, prop).to_variant();
        let reply = conn
            .call_future(
                Some(dest),
                OBJECT_PATH,
                PROPS_IFACE,
                "Get",
                Some(&params),
                None,
                gio::DBusCallFlags::NONE,
                CALL_TIMEOUT_MS,
            )
            .await?;
        Ok(property_from_reply(&reply))
    }

    /// The D-Bus method a control maps to, and its arguments. Split out so the
    /// mapping is tested without a session bus (P5.1).
    fn control_call(control: MediaControl) -> (&'static str, Option<glib::Variant>) {
        match control {
            MediaControl::PlayPause => ("PlayPause", None),
            MediaControl::Next => ("Next", None),
            MediaControl::Previous => ("Previous", None),
            MediaControl::Stop => ("Stop", None),
            MediaControl::SeekBy(offset) => ("Seek", Some((offset,).to_variant())),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_mpris_names_are_players() {
            let reply = (vec![
                "org.freedesktop.DBus",
                "org.mpris.MediaPlayer2.mpv",
                ":1.42",
                "org.mpris.MediaPlayer2.spotify",
            ],)
                .to_variant();
            assert_eq!(
                players_from_reply(&reply),
                [
                    "org.mpris.MediaPlayer2.mpv",
                    "org.mpris.MediaPlayer2.spotify"
                ]
            );
        }

        #[test]
        fn a_malformed_player_list_has_no_players() {
            for reply in [
                ().to_variant(),
                (5u32,).to_variant(),
                ("org.mpris.MediaPlayer2.mpv",).to_variant(),
                7u32.to_variant(),
            ] {
                assert!(players_from_reply(&reply).is_empty(), "{reply:?}");
            }
        }

        fn parsed(metadata: &str) -> MediaSnapshot {
            let metadata = glib::Variant::parse(None, metadata).expect("valid GVariant text");
            let mut snapshot = MediaSnapshot::default();
            parse_metadata(&metadata, &mut snapshot);
            snapshot
        }

        #[test]
        fn an_artist_may_be_a_list_or_a_plain_string() {
            for metadata in [
                "{'xesam:artist': <['', 'Band']>}",
                "{'xesam:artist': <'Band'>}",
            ] {
                assert_eq!(
                    parsed(metadata).artist.as_deref(),
                    Some("Band"),
                    "{metadata}"
                );
            }
        }

        #[test]
        fn malformed_metadata_is_ignored() {
            for metadata in [
                "()",
                "'text'",
                "uint32 5",
                "[1, 2]",
                "[()]",
                "('xesam:title',)",
                "{'xesam:title': 'unboxed'}",
                "{'xesam:artist': <uint32 5>, 'mpris:length': <()>}",
                "{'xesam:artist': <()>, 'xesam:albumArtist': <[1]>}",
            ] {
                let snapshot = parsed(metadata);
                assert_eq!(snapshot.title, None, "{metadata}");
                assert_eq!(snapshot.artist, None, "{metadata}");
                assert_eq!(snapshot.length_secs, None, "{metadata}");
            }
        }

        #[test]
        fn a_playing_player_beats_the_first_paused_one() {
            let mut fallback = None;
            assert!(!consider(&mut fallback, "a", Some("Paused")));
            assert!(!consider(&mut fallback, "b", None));
            assert_eq!(fallback.as_deref(), Some("a"), "first player is kept");
            assert!(consider(&mut fallback, "c", Some("Playing")));
        }

        #[test]
        fn every_control_maps_to_the_mpris_method_it_claims() {
            assert_eq!(control_call(MediaControl::PlayPause).0, "PlayPause");
            assert_eq!(control_call(MediaControl::Next).0, "Next");
            assert_eq!(control_call(MediaControl::Previous).0, "Previous");
            assert_eq!(control_call(MediaControl::Stop).0, "Stop");

            let (method, params) = control_call(MediaControl::SeekBy(-10_000_000));
            assert_eq!(method, "Seek");
            assert_eq!(
                params.expect("Seek carries an offset").get::<(i64,)>(),
                Some((-10_000_000,))
            );
        }

        #[test]
        fn stuck_player_is_skipped_after_two_timeouts() {
            let mut book = HealthBook::default();
            let now = crate::clock::origin();
            let player = "org.mpris.MediaPlayer2.stuck";

            assert!(book.should_query(player, now));

            book.record(player, true, now);
            assert!(
                book.should_query(player, now),
                "a single timeout is not enough to park a player"
            );

            book.record(player, true, now);
            assert!(
                !book.should_query(player, now),
                "a player that timed out twice in a row is parked"
            );
            assert!(
                !book.should_query(player, now + STUCK_RECHECK - Duration::from_secs(1)),
                "still parked just before the recheck"
            );
            assert!(
                book.should_query(player, now + STUCK_RECHECK),
                "tried again once the park expires"
            );

            // A player that answers again starts from a clean slate.
            book.record(player, false, now);
            book.record(player, true, now);
            assert!(
                book.should_query(player, now),
                "a successful read clears the timeout history"
            );
        }

        #[test]
        fn players_that_left_the_bus_are_forgotten() {
            let mut book = HealthBook::default();
            let now = crate::clock::origin();
            book.record("gone", true, now);
            book.retain(&[]);

            assert!(book.entries.is_empty());
        }
    }
}

#[cfg(test)]
mod art_tests {
    use super::*;

    #[test]
    fn art_path_is_confined_to_local_storage() {
        assert!(confine_art_path("file:///etc/passwd").is_none());
        assert!(confine_art_path("https://example.com/a.png").is_none());

        let dir = std::env::temp_dir().join(format!("zeshicast-art-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cover.png");
        std::fs::write(&file, b"png").unwrap();
        let uri = format!("file://{}", file.display());
        assert_eq!(confine_art_path(&uri), Some(file.canonicalize().unwrap()));

        // Players escape spaces in the URI.
        let spaced = dir.join("My Album cover.png");
        std::fs::write(&spaced, b"png").unwrap();
        let uri = format!("file://{}/My%20Album%20cover.png", dir.display());
        assert_eq!(confine_art_path(&uri), Some(spaced.canonicalize().unwrap()));

        // A symlink pointing outside the allowed roots is rejected.
        #[cfg(unix)]
        {
            let link = dir.join("escape.png");
            std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
            assert!(confine_art_path(&format!("file://{}", link.display())).is_none());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_capped_stops_at_the_cap() {
        let mut large = std::io::Cursor::new(vec![b'a'; 100]);
        let buf = read_capped(&mut large, 10).unwrap();
        assert_eq!(buf.len(), 11, "reads cap + 1 so overflow is detectable");

        let mut small = std::io::Cursor::new(vec![b'a'; 5]);
        assert_eq!(read_capped(&mut small, 10).unwrap().len(), 5);
    }
}
