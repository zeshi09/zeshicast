//! The extension browser: Enter on a row explains its permissions (Q5.5).

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let extension_view = &ctx.views.extension_view;
    let entry = ctx.entry.clone();
    let action_bar = ctx.action_bar.clone();
    let navigation = ctx.navigation.clone();
    let window = ctx.window.clone();
    let launcher = Rc::clone(&ctx.launcher);
    let row_extensions = Rc::clone(&extension_view.row_extensions);
    extension_view.list.connect_row_activated(move |_, row| {
        // Q5.5: Enter on an extension's row explains its permissions.
        let id = usize::try_from(row.index())
            .ok()
            .and_then(|index| row_extensions.get(index).cloned().flatten());
        match id.and_then(|id| launcher.borrow().extension_detail(&id)) {
            Some(detail) => crate::ui::show_extension_detail_panel(&window, &detail),
            None => show_root_view(&navigation, &entry, &action_bar),
        }
    });
}
