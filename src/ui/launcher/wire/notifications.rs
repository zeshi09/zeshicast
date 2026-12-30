//! The notification history view: Do not disturb and Clear all.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let notifications_view = &ctx.views.notifications_view;
    {
        let notifications_view = notifications_view.clone();
        notifications_view
            .toggle_dnd
            .clone()
            .connect_active_notify(move |switch| {
                // A snapshot refresh sets the switch to the service's state;
                // only a change by the user differs from it.
                if switch.is_active() == crate::services::notifications::is_dnd_enabled() {
                    return;
                }
                crate::services::notifications::toggle_dnd();
                crate::ui::set_notification_snapshot(
                    &notifications_view,
                    &crate::services::notifications::notification_snapshot(),
                );
            });
    }

    // The search command clears the same history, so it gets the same undo.
    crate::services::notifications::set_undo_offer(|dismissal| {
        gtk::glib::MainContext::default().invoke(move || {
            crate::ui::undo::offer_notification_restore(dismissal, true);
        });
    });

    {
        let notifications_view = notifications_view.clone();
        notifications_view
            .close_all
            .clone()
            .connect_clicked(move |_| {
                // Undo for five seconds instead of a confirmation.
                if let Some(dismissal) = crate::services::notifications::clear_for_undo() {
                    crate::ui::undo::offer_notification_restore(dismissal, true);
                }
                crate::ui::set_notification_snapshot(
                    &notifications_view,
                    &crate::services::notifications::notification_snapshot(),
                );
            });
    }
}
