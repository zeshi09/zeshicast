//! The extension browser: Enter on a row explains its permissions (Q5.5),
//! the row's switch turns its command off and on.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    wire_switches(ctx);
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

fn wire_switches(ctx: &LauncherContext) {
    for (key, switch) in ctx.views.extension_view.toggles.iter() {
        let key = key.clone();
        let launcher = Rc::clone(&ctx.launcher);
        let results = Rc::clone(&ctx.results);
        let list = ctx.list.clone();
        let entry = ctx.entry.clone();
        let summary = ctx.views.extension_view.summary.clone();
        // Weak: the list holds this switch, a strong one would never be freed.
        let toggles = Rc::downgrade(&ctx.views.extension_view.toggles);
        switch.connect_active_notify(move |switch| {
            let wanted = switch.is_active();
            // Also how putting the switch back below ends up doing nothing.
            if wanted == launcher.borrow().is_entry_enabled(&key) {
                return;
            }
            // Bound first: a borrow in the `match` head would live through the
            // arms, where the handlers borrow again.
            let saved = launcher.borrow_mut().set_entry_enabled(&key, wanted);
            match saved {
                Ok(()) => {
                    // The palette underneath still lists the old rows.
                    refresh_results(&launcher, &results, &list, entry.text().as_str(), None);
                }
                Err(error) => {
                    switch.set_active(!wanted);
                    crate::ui::show_toast_osd(
                        None,
                        crate::ui::ToastKind::Error,
                        &format!(
                            "Could not switch this entry {}: {error}",
                            if wanted { "on" } else { "off" }
                        ),
                    );
                }
            }
            if let Some(toggles) = toggles.upgrade() {
                // Entries that share a name share the setting.
                let now = launcher.borrow().is_entry_enabled(&key);
                for (_, twin) in toggles.iter().filter(|(other, _)| *other == key) {
                    if twin.is_sensitive() {
                        twin.set_active(now);
                    }
                }
                crate::ui::update_active_summary(&summary, &toggles);
            }
        });
    }
}
