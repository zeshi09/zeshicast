//! The clipboard history view: copy a row, the detail pane, the kind filter.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let clipboard_view = &ctx.views.clipboard_view;
    {
        let entry = ctx.entry.clone();
        let action_bar = ctx.action_bar.clone();
        let navigation = ctx.navigation.clone();
        let clipboard_items = Rc::clone(&ctx.clipboard_items);
        clipboard_view
            .list
            .clone()
            .connect_row_activated(move |list, row| {
                copy_clipboard_row(list, row.index() as usize, &clipboard_items);
                show_root_view(&navigation, &entry, &action_bar);
            });
    }

    {
        let entry = ctx.entry.clone();
        let action_bar = ctx.action_bar.clone();
        let navigation = ctx.navigation.clone();
        let clipboard_items = Rc::clone(&ctx.clipboard_items);
        let clipboard_list = clipboard_view.list.clone();
        clipboard_view.copy.clone().connect_clicked(move |_| {
            if let Some(row) = clipboard_list.selected_row() {
                copy_clipboard_row(&clipboard_list, row.index() as usize, &clipboard_items);
                show_root_view(&navigation, &entry, &action_bar);
            }
        });
    }

    {
        let clipboard_view = clipboard_view.clone();
        let clipboard_list = clipboard_view.list.clone();
        let clipboard_items = Rc::clone(&ctx.clipboard_items);
        clipboard_list.connect_selected_rows_changed(move |list| {
            let item = list
                .selected_row()
                .and_then(|row| clipboard_items.borrow().get(row.index() as usize).cloned());
            crate::ui::set_clipboard_detail(&clipboard_view, item.as_ref());
        });
    }

    {
        let launcher = Rc::clone(&ctx.launcher);
        let clipboard_view = clipboard_view.clone();
        let clipboard_filter = clipboard_view.filter.clone();
        let clipboard_items = Rc::clone(&ctx.clipboard_items);
        clipboard_filter.connect_selected_notify(move |filter| {
            refresh_clipboard_view(&launcher, &clipboard_view, &clipboard_items);
            // Picked from the open list: hand the keys back to the history, or
            // the next Enter would only reopen the drop-down.
            let picked_in_list = filter
                .root()
                .and_then(|root| root.focus())
                .is_some_and(|focused| focused.is_ancestor(filter));
            if picked_in_list {
                let list = clipboard_view.list.clone();
                gtk::glib::idle_add_local_once(move || {
                    list.grab_focus();
                });
            }
        });
    }
}
