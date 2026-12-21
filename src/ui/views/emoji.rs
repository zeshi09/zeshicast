use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Entry, Orientation};
use std::cell::RefCell;
use std::rc::Rc;

use crate::action::Action;

#[derive(Default)]
struct EmojiState {
    entries: Vec<(&'static str, &'static str, &'static str)>,
    cursor: usize,
}

#[derive(Clone)]
pub struct EmojiPickerView {
    pub root: GtkBox,
    pub search: Entry,
    pub flow: gtk::FlowBox,
    state: Rc<RefCell<EmojiState>>,
    pick: Rc<dyn Fn(Action)>,
}

pub fn emoji_picker_view(pick: impl Fn(Action) + 'static) -> EmojiPickerView {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);
    let pick: Rc<dyn Fn(Action)> = Rc::new(pick);
    let state = Rc::new(RefCell::new(EmojiState::default()));

    // Search row
    let search_row = GtkBox::new(Orientation::Horizontal, 0);
    search_row.add_css_class("search-bar");
    let search = Entry::builder()
        .placeholder_text("Search emoji")
        .hexpand(true)
        .build();
    search.add_css_class("search-entry");
    search_row.append(&search);
    root.append(&search_row);

    // Category tab bar (horizontally scrollable)
    let cat_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let cat_bar = GtkBox::new(Orientation::Horizontal, 4);
    cat_bar.set_margin_top(6);
    cat_bar.set_margin_bottom(6);
    cat_bar.set_margin_start(crate::ui::EDGE);
    cat_bar.set_margin_end(crate::ui::EDGE);
    cat_scroll.set_child(Some(&cat_bar));
    root.append(&cat_scroll);

    // Emoji grid (FlowBox)
    let flow_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .build();
    let flow = gtk::FlowBox::new();
    flow.set_homogeneous(true);
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_max_children_per_line(12);
    flow.set_min_children_per_line(6);
    flow.set_column_spacing(2);
    flow.set_row_spacing(2);
    flow.set_margin_start(12);
    flow.set_margin_end(12);
    flow.set_margin_top(4);
    flow_scroll.set_child(Some(&flow));
    root.append(&flow_scroll);

    // A search with no hits is a message, not a blank grid.
    let empty = crate::ui::empty_state::empty_state(
        "edit-find-symbolic",
        "No emoji found",
        "Try a different word, or pick a category",
    );
    empty.set_visible(false);
    root.append(&empty);

    // Build category buttons and initial grid
    const CATEGORIES: &[(&str, &str)] = &[
        ("all", "All"),
        ("smileys", "Smileys"),
        ("gestures", "Gestures"),
        ("body", "Body"),
        ("symbols", "Symbols"),
        ("celebration", "Celebration"),
        ("travel", "Travel"),
        ("food", "Food"),
        ("animals", "Animals"),
        ("nature", "Nature"),
        ("music", "Music"),
        ("sports", "Sports"),
        ("technology", "Technology"),
        ("tools", "Tools"),
        ("office", "Office"),
        ("communication", "Communication"),
        ("weather", "Weather"),
    ];

    let active_cat = Rc::new(RefCell::new("all".to_string()));

    for &(cat_id, cat_label) in CATEGORIES {
        let btn = Button::with_label(cat_label);
        btn.add_css_class("ai-model-btn");
        // R3.8: the active category carries a text marker, not only colour.
        crate::ui::a11y::set_active_button(&btn, cat_label, cat_id == "all");
        // R2.9: categories stay clickable but out of the Tab chain, so Tab
        // no longer walks seventeen buttons before reaching anything else.
        btn.set_can_focus(false);
        let flow_c = flow.clone();
        let state_c = Rc::clone(&state);
        let pick_c = Rc::clone(&pick);
        let active_cat_c = Rc::clone(&active_cat);
        let cat_bar_c = cat_bar.clone();
        let scroll_c = flow_scroll.clone();
        let empty_c = empty.clone();
        let cat_id_s = cat_id.to_string();
        let search_c = search.clone();
        btn.connect_clicked(move |clicked_btn| {
            // Update active category
            *active_cat_c.borrow_mut() = cat_id_s.clone();
            // Update button styles
            let mut child = cat_bar_c.first_child();
            while let Some(w) = child {
                if let Some(b) = w.downcast_ref::<Button>() {
                    let label = b.label().unwrap_or_default();
                    crate::ui::a11y::set_active_button(
                        b,
                        crate::ui::a11y::active_base(label.as_str()),
                        false,
                    );
                }
                child = w.next_sibling();
            }
            let base_label = clicked_btn.label().unwrap_or_default();
            crate::ui::a11y::set_active_button(
                clicked_btn,
                crate::ui::a11y::active_base(base_label.as_str()),
                true,
            );
            // Repopulate the grid with the typed search still applied: the
            // field kept its text while the grid showed the whole category.
            let query = search_c.text().to_string();
            populate_emoji_flow(&flow_c, &cat_id_s, &query, &state_c, &pick_c);
            show_results(&scroll_c, &empty_c, state_c.borrow().entries.len());
        });
        cat_bar.append(&btn);
    }

    // Initial population
    populate_emoji_flow(&flow, "all", "", &state, &pick);

    // Search updates grid
    {
        let flow_c = flow.clone();
        let state_c = Rc::clone(&state);
        let pick_c = Rc::clone(&pick);
        let active_cat_c = Rc::clone(&active_cat);
        let scroll_c = flow_scroll.clone();
        let empty_c = empty.clone();
        search.connect_changed(move |entry| {
            let query = entry.text().to_string();
            populate_emoji_flow(&flow_c, &active_cat_c.borrow(), &query, &state_c, &pick_c);
            show_results(&scroll_c, &empty_c, state_c.borrow().entries.len());
        });
    }

    EmojiPickerView {
        root,
        search,
        flow,
        state,
        pick,
    }
}

impl EmojiPickerView {
    /// The emoji under the keyboard cursor (R2.9).
    pub fn selected_action(&self) -> Option<Action> {
        let state = self.state.borrow();
        let &(emoji, name, category) = state.entries.get(state.cursor)?;
        Some(crate::search::emoji::emoji_action(
            emoji, name, category, 100,
        ))
    }

    /// Run the shared pick path (paste-or-copy and close) for `action`.
    pub fn pick(&self, action: Action) {
        (self.pick)(action);
    }

    /// Put the cursor back on the first cell when the view opens again.
    pub fn reset_cursor(&self) {
        self.state.borrow_mut().cursor = 0;
    }

    /// Whether focus sits inside the emoji grid.
    pub fn grid_focused(&self, window: &gtk::ApplicationWindow) -> bool {
        gtk::prelude::RootExt::focus(window)
            .is_some_and(|focused| focused == self.flow || self.flow.is_ancestor(&focused))
    }

    /// Move focus from the search box into the grid at the cursor (Down).
    pub fn focus_grid(&self) -> bool {
        let cursor = self.state.borrow().cursor;
        self.focus_button(cursor)
    }

    /// Move the cursor by `(dx, dy)` cells; returns false when there is no
    /// such cell (the caller decides where focus goes, e.g. back to search).
    pub fn step_grid(&self, dx: isize, dy: isize) -> bool {
        let focused = self.focused_button_index();
        let (total, columns, current) = {
            let mut state = self.state.borrow_mut();
            if let Some(index) = focused {
                state.cursor = index;
            }
            (
                state.entries.len(),
                self.column_count(state.entries.len()),
                state.cursor,
            )
        };
        let Some(next) = grid_target(current, total, columns, dx, dy) else {
            return false;
        };
        self.state.borrow_mut().cursor = next;
        self.focus_button(next)
    }

    fn column_count(&self, total: usize) -> usize {
        if total == 0 {
            return 1;
        }
        let first = self
            .flow
            .child_at_index(0)
            .and_then(|child| child.compute_bounds(&self.flow))
            .map(|bounds| bounds.y());
        let Some(first_y) = first else {
            return self.flow.max_children_per_line().max(1) as usize;
        };
        let mut columns = 0;
        for index in 0..total {
            let Some(bounds) = self
                .flow
                .child_at_index(index as i32)
                .and_then(|child| child.compute_bounds(&self.flow))
            else {
                break;
            };
            if (bounds.y() - first_y).abs() > 1.0 {
                break;
            }
            columns += 1;
        }
        columns.max(1)
    }

    fn focused_button_index(&self) -> Option<usize> {
        let total = self.state.borrow().entries.len();
        for index in 0..total {
            let Some(child) = self.flow.child_at_index(index as i32) else {
                continue;
            };
            let button_focused =
                child.has_focus() || child.child().is_some_and(|widget| widget.has_focus());
            if button_focused {
                return Some(index);
            }
        }
        None
    }

    fn focus_button(&self, index: usize) -> bool {
        let Some(child) = self.flow.child_at_index(index as i32) else {
            return false;
        };
        let ok = match child.child() {
            Some(button) => button.grab_focus(),
            None => child.grab_focus(),
        };
        if ok {
            scroll_flow_child_into_view(&self.flow, &child);
        }
        ok
    }
}

/// Next cell in a homogeneous grid, or `None` when the edge is reached.
/// Cells are laid out left to right in rows of `columns`; moves never wrap to
/// another row.
pub(crate) fn grid_target(
    current: usize,
    total: usize,
    columns: usize,
    dx: isize,
    dy: isize,
) -> Option<usize> {
    if total == 0 || (dx != 0 && dy != 0) {
        return None;
    }
    let columns = columns.max(1) as isize;
    let current = current.min(total - 1) as isize;
    let target = current + dy * columns + dx;
    if target < 0 || target >= total as isize {
        return None;
    }
    if dy == 0 && target / columns != current / columns {
        return None;
    }
    Some(target as usize)
}

fn scroll_flow_child_into_view(flow: &gtk::FlowBox, child: &gtk::FlowBoxChild) {
    let Some(scroller) = flow
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
    else {
        return;
    };
    let Some(bounds) = child.compute_bounds(flow) else {
        return;
    };
    let vadj = scroller.vadjustment();
    let top = bounds.y() as f64;
    let bottom = top + bounds.height() as f64;
    let view_top = vadj.value();
    let view_bottom = view_top + vadj.page_size();
    if top < view_top {
        vadj.set_value(top);
    } else if bottom > view_bottom {
        vadj.set_value(bottom - vadj.page_size());
    }
}

/// The grid when there are emoji, the empty state when there are none.
fn show_results(grid: &gtk::ScrolledWindow, empty: &GtkBox, count: usize) {
    grid.set_visible(count > 0);
    empty.set_visible(count == 0);
}

fn populate_emoji_flow(
    flow: &gtk::FlowBox,
    category: &str,
    query: &str,
    state: &Rc<RefCell<EmojiState>>,
    pick: &Rc<dyn Fn(Action)>,
) {
    while let Some(child) = flow.first_child() {
        flow.remove(&child);
    }
    *state.borrow_mut() = EmojiState::default();

    let emoji_data = crate::search::emoji::emoji_data();
    let query_lower = query.to_lowercase();

    for &(emoji, name, cat) in emoji_data {
        let cat_match = category == "all" || cat == category;
        let query_match = query_lower.is_empty()
            || emoji.contains(&*query_lower)
            || name.contains(&*query_lower)
            || cat.contains(&*query_lower);
        if !cat_match || !query_match {
            continue;
        }
        state.borrow_mut().entries.push((emoji, name, cat));

        let btn = Button::with_label(emoji);
        btn.add_css_class("emoji-btn");
        btn.set_width_request(36);
        btn.set_height_request(36);
        btn.set_tooltip_text(Some(name));
        crate::ui::a11y::name(&btn, name, None);

        let pick_c = Rc::clone(pick);
        btn.connect_clicked(move |_| {
            let action = crate::search::emoji::emoji_action(emoji, name, cat, 100);
            pick_c(action);
        });

        flow.insert(&btn, -1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_target_moves_within_rows_and_columns() {
        // 3x2 grid (6 cells): 0 1 2 / 3 4 5
        assert_eq!(grid_target(0, 6, 3, 1, 0), Some(1));
        assert_eq!(grid_target(0, 6, 3, 0, 1), Some(3));
        assert_eq!(grid_target(4, 6, 3, 0, -1), Some(1));
        assert_eq!(grid_target(2, 6, 3, 1, 0), None);
        assert_eq!(grid_target(0, 6, 3, -1, 0), None);
        assert_eq!(grid_target(3, 6, 3, 0, -1), Some(0));
        assert_eq!(grid_target(0, 6, 3, 0, -1), None);
        assert_eq!(grid_target(3, 6, 3, 0, 1), None);
        assert_eq!(grid_target(0, 0, 3, 0, 1), None);
    }

    #[test]
    fn grid_target_keeps_the_column_on_vertical_moves() {
        assert_eq!(grid_target(1, 10, 4, 0, 1), Some(5));
        assert_eq!(grid_target(5, 10, 4, 0, -1), Some(1));
        // The shortened last row has no cell under column 2.
        assert_eq!(grid_target(6, 10, 4, 0, 1), None);
        assert_eq!(grid_target(2, 10, 4, 0, 1), Some(6));
        assert_eq!(grid_target(1, 10, 4, 0, 1), Some(5));
        assert_eq!(grid_target(5, 10, 4, 0, -1), Some(1));
    }
}
