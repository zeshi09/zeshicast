//! The snippet manager: Enter copies a snippet and goes back to the search.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let entry = ctx.entry.clone();
    let action_bar = ctx.action_bar.clone();
    let navigation = ctx.navigation.clone();
    let snippet_items = Rc::clone(&ctx.snippet_items);
    ctx.views
        .snippet_view
        .list
        .connect_row_activated(move |_, row| {
            copy_snippet_row(row.index() as usize, &snippet_items);
            show_root_view(&navigation, &entry, &action_bar);
        });
}
