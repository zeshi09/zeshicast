use gtk::prelude::*;
use gtk::{Box as GtkBox, Entry, ListBox};

/// Where a view's first paint reads from. Production is the poll cache;
/// tests inject a fake to prove opening a view never calls the services (R4.3).
pub(crate) trait SnapshotSource {
    fn network(&self) -> crate::services::network::NetworkSnapshot;
    fn audio(&self) -> crate::services::audio::AudioSnapshot;
    /// Ask for fresh data; the poller answers through its change listener.
    fn request_refresh(&self);
}

struct PollCacheSource;

impl SnapshotSource for PollCacheSource {
    fn network(&self) -> crate::services::network::NetworkSnapshot {
        crate::services::poll_cache::cached_network_snapshot()
    }
    fn audio(&self) -> crate::services::audio::AudioSnapshot {
        crate::services::poll_cache::cached_audio_snapshot()
    }
    fn request_refresh(&self) {
        crate::services::poll_cache::refresh_now();
    }
}

/// The network and audio snapshots a view opens with: cached, with a refresh
/// requested so the real values replace them without blocking the open.
pub(crate) fn first_paint(
    source: &dyn SnapshotSource,
) -> (
    crate::services::network::NetworkSnapshot,
    crate::services::audio::AudioSnapshot,
) {
    let painted = (source.network(), source.audio());
    source.request_refresh();
    painted
}

pub(super) fn show_font_browser_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    font_view: &crate::ui::FontBrowserView,
) {
    navigation.push(crate::ui::LauncherView::Fonts);
    font_view.search.grab_focus();
}

pub(super) fn show_emoji_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    emoji_view: &crate::ui::EmojiPickerView,
) {
    navigation.push(crate::ui::LauncherView::Emoji);
    emoji_view.reset_cursor();
    emoji_view.search.grab_focus();
}

pub(super) fn show_dashboard_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    dashboard_view: &crate::ui::DashboardView,
) {
    let (network, audio) = first_paint(&PollCacheSource);
    crate::ui::set_dashboard_snapshot(
        dashboard_view,
        &crate::services::poll_cache::cached_system_snapshot(),
    );
    crate::ui::set_dashboard_thermal(
        dashboard_view,
        crate::services::poll_cache::cached_thermal_snapshot()
            .hottest_zone()
            .map(|z| z.temperature_c),
    );
    crate::ui::set_dashboard_network_snapshot(dashboard_view, &network);
    crate::ui::set_dashboard_battery_snapshot(
        dashboard_view,
        &crate::services::poll_cache::cached_battery_snapshot(),
    );
    crate::ui::set_dashboard_audio_snapshot(dashboard_view, &audio);
    crate::ui::set_dashboard_media_snapshot(
        dashboard_view,
        &crate::services::poll_cache::cached_media_snapshot(),
    );
    crate::ui::set_dashboard_notification_snapshot(
        dashboard_view,
        &crate::services::notifications::notification_snapshot(),
    );
    crate::ui::reset_dashboard_focus(dashboard_view);
    navigation.push(crate::ui::LauncherView::Dashboard);
}

pub(super) fn show_system_monitor_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    system_monitor_view: &crate::ui::SystemMonitorView,
) {
    crate::ui::set_system_monitor_snapshot(
        system_monitor_view,
        &crate::services::poll_cache::cached_system_snapshot(),
        &crate::services::poll_cache::cached_top_processes(),
    );
    navigation.push(crate::ui::LauncherView::SystemMonitor);
    if let Some(row) = system_monitor_view.list.row_at_index(0) {
        system_monitor_view.list.select_row(Some(&row));
    }
    system_monitor_view.list.grab_focus();
}

pub(super) fn show_ai_chat_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    ai_chat_view: &crate::ui::AiChatView,
) {
    navigation.push(crate::ui::LauncherView::AiChat);
    ai_chat_view.input.grab_focus();
}

pub(super) fn show_audio_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    audio_view: &crate::ui::AudioView,
) {
    crate::ui::set_audio_snapshot(audio_view, &first_paint(&PollCacheSource).1);
    navigation.push(crate::ui::LauncherView::Audio);
    if let Some(row) = audio_view.output_devices.row_at_index(0) {
        audio_view.output_devices.select_row(Some(&row));
    }
    audio_view.output_devices.grab_focus();
}

pub(super) fn show_network_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    network_list: &ListBox,
) {
    crate::ui::set_network_snapshot(network_list, &first_paint(&PollCacheSource).0);
    navigation.push(crate::ui::LauncherView::Network);
    if let Some(row) = network_list.row_at_index(0) {
        network_list.select_row(Some(&row));
    }
    network_list.grab_focus();
}

pub(super) fn show_notifications_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    notifications_view: &crate::ui::NotificationsView,
) {
    crate::ui::set_notification_snapshot(
        notifications_view,
        &crate::services::notifications::notification_snapshot(),
    );
    navigation.push(crate::ui::LauncherView::Notifications);
    if let Some(row) = notifications_view.history.row_at_index(0) {
        notifications_view.history.select_row(Some(&row));
    }
    notifications_view.history.grab_focus();
}

pub(super) fn show_media_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    media_view: &crate::ui::MediaView,
) {
    crate::ui::set_media_snapshot(
        media_view,
        &crate::services::poll_cache::cached_media_snapshot(),
    );
    navigation.push(crate::ui::LauncherView::Media);
    // Without a player the button is insensitive and nothing takes the focus.
    media_view.play_pause.grab_focus();
}

/// Open the script result view and claim it for the run that is about to
/// start. The returned token identifies that run (R3.5).
pub(super) fn show_script_output_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &gtk::Entry,
    _action_bar: &gtk::Box,
    view: &crate::ui::ScriptOutputView,
    script_title: &str,
) -> u64 {
    let token = crate::ui::begin_script_output(view, script_title);
    navigation.push(crate::ui::LauncherView::ScriptOutput);
    token
}

pub(super) fn show_window_grid_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    _grid_view: &crate::ui::WindowGridView,
) {
    navigation.push(crate::ui::LauncherView::WindowGrid);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Counts what a first paint asks for; it has no way to reach a service.
    #[derive(Default)]
    struct FakeSource {
        reads: Cell<u32>,
        refreshes: Cell<u32>,
    }

    impl SnapshotSource for FakeSource {
        fn network(&self) -> crate::services::network::NetworkSnapshot {
            self.reads.set(self.reads.get() + 1);
            crate::services::network::NetworkSnapshot::default()
        }
        fn audio(&self) -> crate::services::audio::AudioSnapshot {
            self.reads.set(self.reads.get() + 1);
            crate::services::audio::AudioSnapshot::default()
        }
        fn request_refresh(&self) {
            self.refreshes.set(self.refreshes.get() + 1);
        }
    }

    #[test]
    fn first_paint_reads_the_cached_snapshots_and_asks_for_one_refresh() {
        let source = FakeSource::default();
        first_paint(&source);
        assert_eq!(source.reads.get(), 2);
        assert_eq!(source.refreshes.get(), 1);
    }

    #[test]
    fn views_open_from_the_cache_not_from_the_services() {
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/ui/launcher_views.rs"
        ))
        .expect("source readable");
        let production = source.split("#[cfg(test)]").next().unwrap_or_default();
        for call in ["audio::audio_snapshot()", "network::network_snapshot()"] {
            assert!(
                !production.contains(call),
                "{call} would run on the main thread"
            );
        }
    }
}
