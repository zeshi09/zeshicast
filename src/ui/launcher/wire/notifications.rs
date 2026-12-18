//! The notification history view: Do not disturb and Close all.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let notifications_view = &ctx.views.notifications_view;
    {
        let notifications_view = notifications_view.clone();
        notifications_view
            .toggle_dnd
            .clone()
            .connect_clicked(move |_| {
                crate::services::notifications::toggle_dnd();
                crate::ui::set_notification_snapshot(
                    &notifications_view,
                    &crate::services::notifications::notification_snapshot(),
                );
            });
    }

    {
        let notifications_view = notifications_view.clone();
        notifications_view
            .close_all
            .clone()
            .connect_clicked(move |_| {
                crate::services::notifications::clear_notifications();
                crate::ui::set_notification_snapshot(
                    &notifications_view,
                    &crate::services::notifications::notification_snapshot(),
                );
            });
    }
}
