//! The dashboard's quick toggles and the cards that open other views.

use super::*;
use crate::ui::LauncherView;

pub(crate) fn wire(ctx: &LauncherContext) {
    let dashboard_view = &ctx.views.dashboard_view;
    wire_toggles(&ctx.window, dashboard_view, &ctx.views.audio_view);

    open_on_click(&dashboard_view.open_network, ctx, LauncherView::Network);
    open_on_click(&dashboard_view.open_audio, ctx, LauncherView::Audio);
    open_on_click(&dashboard_view.open_media, ctx, LauncherView::Media);
    open_on_click(&dashboard_view.open_ai, ctx, LauncherView::AiChat);
    open_on_click(
        &dashboard_view.open_system,
        ctx,
        LauncherView::SystemMonitor,
    );
    open_on_click(
        &dashboard_view.open_notifications,
        ctx,
        LauncherView::Notifications,
    );
}

/// A card that opens `view`, through the same dispatch as everything else.
fn open_on_click(button: &Button, ctx: &LauncherContext, view: crate::ui::LauncherView) {
    let ctx = ctx.clone();
    button.connect_clicked(move |_| show_view(&ctx, view));
}

/// Wi-Fi, Bluetooth, Do not disturb, power profile, mute, lock and suspend.
fn wire_toggles(
    window: &ApplicationWindow,
    dashboard_view: &crate::ui::DashboardView,
    audio_view: &crate::ui::AudioView,
) {
    dashboard_view.toggle_wifi.connect_clicked(move |_| {
        run_command_request("nmcli", ["radio", "wifi", "toggle"]);
    });

    dashboard_view.toggle_bluetooth.connect_clicked(move |_| {
        run_shell_request(
            "if bluetoothctl show | grep -q 'Powered: yes'; then bluetoothctl power off; else bluetoothctl power on; fi",
        );
    });

    dashboard_view.toggle_dnd.connect_clicked(move |_| {
        crate::services::notifications::toggle_dnd();
    });

    {
        let next = Rc::clone(&dashboard_view.next_power_profile);
        dashboard_view.power_profile.connect_clicked(move |_| {
            if let Some(profile) = next.borrow().clone() {
                run_command_request("powerprofilesctl", ["set", profile.as_str()]);
            }
        });
    }

    {
        // Same path as the mixer's button: off the UI thread, the chip
        // repaints from the fresh snapshot and a failure is a toast.
        let audio_view = audio_view.clone();
        dashboard_view.toggle_mute.connect_clicked(move |_| {
            crate::ui::toggle_default_mute(&audio_view, "@DEFAULT_AUDIO_SINK@");
        });
    }

    dashboard_view.lock.connect_clicked(move |_| {
        run_command_request("loginctl", ["lock-session"]);
    });

    {
        let window = window.clone();
        dashboard_view.suspend.connect_clicked(move |_| {
            let window = window.clone();
            crate::ui::show_confirmation_panel(
                &window,
                "Suspend?",
                "Running programs pause until the machine wakes up.",
                "Suspend",
                move || run_command_request("systemctl", ["suspend"]),
            );
        });
    }
}
