//! The action panel (Ctrl+K): its search and its rows.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let action_panel_view = &ctx.views.action_panel_view;
    {
        let action_panel_list = action_panel_view.list.clone();
        let action_panel_items = Rc::clone(&ctx.action_panel_items);
        let filtered_action_panel_items = Rc::clone(&ctx.filtered_action_panel_items);
        let displayed_action_panel_rows = Rc::clone(&ctx.displayed_action_panel_rows);
        action_panel_view.search.connect_changed(move |search| {
            filter_action_panel_items(
                search.text().as_str(),
                &action_panel_items,
                &filtered_action_panel_items,
                &displayed_action_panel_rows,
                &action_panel_list,
            );
        });
    }

    {
        let ctx = ctx.clone();
        action_panel_view.list.connect_row_activated(move |_, row| {
            run_action_panel_row(&ctx, row.index() as usize);
        });
    }
}
