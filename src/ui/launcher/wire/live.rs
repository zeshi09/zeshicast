//! Live data: the status strip and the open view repaint when the poller
//! reports a change (R4.7), the dashboard and process list on their own timer.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    wire_poll_wakeup(ctx);
    wire_dashboard_timer(ctx);
}

/// R4.7: polled data wakes the main loop when it changes instead of a
/// 100 ms timer asking whether anything moved.
fn wire_poll_wakeup(ctx: &LauncherContext) {
    let navigation_changed = ctx.navigation.clone();
    let refresh = poll_refresh(ctx);
    let wake = {
        let refresh = Rc::clone(&refresh);
        crate::ui::worker::coalesced_wakeup(move || refresh())
    };
    let on_change = {
        let wake = std::sync::Arc::clone(&wake);
        move || wake.wake()
    };
    crate::services::poll_cache::on_change(on_change.clone());
    crate::services::notifications::on_change(on_change);
    // Showing the palette (or switching views) is a reason to repaint now.
    ctx.window.connect_visible_notify({
        let wake = std::sync::Arc::clone(&wake);
        move |_| wake.wake()
    });
    navigation_changed.connect_view_changed({
        let wake = std::sync::Arc::clone(&wake);
        move |_| wake.wake()
    });
}

/// Repaints the status strip and the open view from the poll cache.
fn poll_refresh(ctx: &LauncherContext) -> Rc<dyn Fn()> {
    let navigation = ctx.navigation.clone();
    let media_view = ctx.views.media_view.clone();
    let audio_view = ctx.views.audio_view.clone();
    let dashboard_view = ctx.views.dashboard_view.clone();
    let status_strip = ctx.status_strip.clone();
    let network_list = ctx.views.network_view.list.clone();
    let notifications_view = ctx.views.notifications_view.clone();
    let launcher = Rc::clone(&ctx.launcher);
    // Re-render the audio device list only when it actually changed, so a
    // tick doesn't rebuild (and visibly flicker) the list every second.
    let last_audio = Rc::new(RefCell::new(
        crate::services::audio::AudioSnapshot::default(),
    ));
    // Only rebuild these lists when their data changed (no per-second flicker).
    let last_network = Rc::new(RefCell::new(
        crate::services::network::NetworkSnapshot::default(),
    ));
    let last_notifications = Rc::new(RefCell::new(
        crate::services::notifications::NotificationSnapshot::default(),
    ));
    Rc::new(move || {
        if crate::ui::hidden() {
            return;
        }
        if preference_enabled(&launcher, "show_status_strip", true) {
            status_strip
                .set_network_snapshot(&crate::services::poll_cache::cached_network_snapshot());
            status_strip
                .set_battery_snapshot(&crate::services::poll_cache::cached_battery_snapshot());
            status_strip.set_audio_snapshot(&crate::services::poll_cache::cached_audio_snapshot());
            status_strip.set_media_snapshot(&crate::services::poll_cache::cached_media_snapshot());
            status_strip.set_keyboard_layout(
                crate::services::poll_cache::cached_keyboard_layout().as_deref(),
            );
        }
        match navigation.current() {
            crate::ui::LauncherView::Media => {
                crate::ui::set_media_snapshot(
                    &media_view,
                    &crate::services::poll_cache::cached_media_snapshot(),
                );
            }
            crate::ui::LauncherView::Audio => {
                let snapshot = crate::services::poll_cache::cached_audio_snapshot();
                if *last_audio.borrow() != snapshot {
                    *last_audio.borrow_mut() = snapshot.clone();
                    crate::ui::set_audio_snapshot(&audio_view, &snapshot);
                }
            }
            crate::ui::LauncherView::Dashboard => refresh_dashboard_live(&dashboard_view),
            crate::ui::LauncherView::Network => {
                let snapshot = crate::services::poll_cache::cached_network_snapshot();
                if *last_network.borrow() != snapshot {
                    *last_network.borrow_mut() = snapshot.clone();
                    crate::ui::set_network_snapshot(&network_list, &snapshot);
                }
            }
            crate::ui::LauncherView::Notifications => {
                let snapshot = crate::services::notifications::notification_snapshot();
                if *last_notifications.borrow() != snapshot {
                    *last_notifications.borrow_mut() = snapshot.clone();
                    crate::ui::set_notification_snapshot(&notifications_view, &snapshot);
                }
            }
            _ => {}
        }
    })
}

/// The dashboard's media, network, battery, audio and notification cards.
fn refresh_dashboard_live(dashboard_view: &crate::ui::DashboardView) {
    crate::ui::set_dashboard_media_snapshot(
        dashboard_view,
        &crate::services::poll_cache::cached_media_snapshot(),
    );
    crate::ui::set_dashboard_network_snapshot(
        dashboard_view,
        &crate::services::poll_cache::cached_network_snapshot(),
    );
    crate::ui::set_dashboard_battery_snapshot(
        dashboard_view,
        &crate::services::poll_cache::cached_battery_snapshot(),
    );
    crate::ui::set_dashboard_audio_snapshot(
        dashboard_view,
        &crate::services::poll_cache::cached_audio_snapshot(),
    );
    crate::ui::set_dashboard_notification_snapshot(
        dashboard_view,
        &crate::services::notifications::notification_snapshot(),
    );
}

/// The dashboard/system monitor refresh keeps its own interval from the
/// preferences; the timer only lives while the window is shown (R4.7).
fn wire_dashboard_timer(ctx: &LauncherContext) {
    let navigation = ctx.navigation.clone();
    let dashboard_view = ctx.views.dashboard_view.clone();
    let system_monitor_view = ctx.views.system_monitor_view.clone();
    let interval = preference_duration_ms(&ctx.launcher, "dashboard_poll_interval_ms", 1000);
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let arm: Rc<dyn Fn()> = {
        let timer = Rc::clone(&timer);
        let navigation = navigation.clone();
        let dashboard_view = dashboard_view.clone();
        let system_monitor_view = system_monitor_view.clone();
        Rc::new(move || {
            if timer.borrow().is_some() {
                return;
            }
            let navigation = navigation.clone();
            let dashboard_view = dashboard_view.clone();
            let system_monitor_view = system_monitor_view.clone();
            let id = glib::timeout_add_local(interval, move || {
                if crate::ui::hidden() {
                    return glib::ControlFlow::Continue;
                }
                if navigation.current() == crate::ui::LauncherView::Dashboard {
                    crate::ui::set_dashboard_snapshot(
                        &dashboard_view,
                        &crate::services::poll_cache::cached_system_snapshot(),
                    );
                    crate::ui::set_dashboard_thermal(
                        &dashboard_view,
                        crate::services::poll_cache::cached_thermal_snapshot()
                            .hottest_zone()
                            .map(|z| z.temperature_c),
                    );
                } else if navigation.current() == crate::ui::LauncherView::SystemMonitor {
                    crate::ui::set_system_monitor_snapshot(
                        &system_monitor_view,
                        &crate::services::poll_cache::cached_system_snapshot(),
                        &crate::services::poll_cache::cached_top_processes(),
                    );
                }
                glib::ControlFlow::Continue
            });
            *timer.borrow_mut() = Some(id);
        })
    };
    let disarm: Rc<dyn Fn()> = {
        let timer = Rc::clone(&timer);
        Rc::new(move || {
            if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
        })
    };
    ctx.window.connect_visible_notify({
        let arm = Rc::clone(&arm);
        let disarm = Rc::clone(&disarm);
        move |window| {
            if window.is_visible() {
                arm();
            } else {
                disarm();
            }
        }
    });
}
