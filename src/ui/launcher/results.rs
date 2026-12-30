//! Turning actions into rows, and mapping a row back to the action it was
//! built from (P5.2, `ACTION_ROW_TAG`).

use super::*;
use crate::ui::search_flow::Phase;

/// The rows on screen and the query they were built for (R2.1, T#3).
///
/// Enter compares `entry.text()` against `query()`: if they differ the list is
/// stale and running its selected row would launch something for an older
/// query.
#[derive(Default)]
pub(crate) struct Results {
    actions: Vec<Action>,
    query: String,
    /// The Enter waiting for these rows to catch up with the entry. Weak: the
    /// gate holds the launcher context, which holds these results.
    enter_gate: std::rc::Weak<EnterGate>,
    /// The footer's "8 of 24", so every render updates it, whoever asked for
    /// the render (L2).
    counter: Option<Label>,
    /// These are the quick rows; the complete ones are on their way (P3-1).
    quick: bool,
}

/// Whether the complete rows are highlighted from the top again. The quick
/// rows did the same, so a highlight still there is not the user's choice, and
/// Enter has to run the best match however late it came.
fn starts_from_the_top(replaces_quick_rows: bool, selected: usize) -> bool {
    replaces_quick_rows && selected == 0
}

impl Results {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Ties the palette's Enter gate and footer counter to its results, so a
    /// render from any path (keystroke, show, pin, undo, forms) can complete a
    /// waiting Enter and keep the counter right.
    pub(crate) fn attach(&mut self, enter_gate: &Rc<EnterGate>, counter: &Label) {
        self.enter_gate = Rc::downgrade(enter_gate);
        self.counter = Some(counter.clone());
    }

    /// The Enter gate, if the palette still exists.
    fn enter_gate(&self) -> Option<Rc<EnterGate>> {
        self.enter_gate.upgrade()
    }

    pub(crate) fn replace(&mut self, actions: Vec<Action>, query: &str) {
        self.actions = actions;
        self.query = query.to_string();
        self.quick = false;
    }

    fn mark_quick(&mut self) {
        self.quick = true;
    }

    fn has_quick_rows_of(&self, query: &str) -> bool {
        self.quick && self.query == query
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Action> {
        self.actions.get(index)
    }

    pub(crate) fn len(&self) -> usize {
        self.actions.len()
    }

    pub(crate) fn query(&self) -> &str {
        &self.query
    }
}

/// How long Enter waits for a freshly typed query to finish searching before
/// it gives up and runs a synchronous search (R2.1).
pub(crate) const ENTER_DEFER_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(300);

/// The decision half of [`EnterGate`] (R2.1): which text a deferred Enter was
/// pressed for. Kept free of GTK and timers so every transition is testable.
///
/// The Enter belongs to the text it was pressed on. It runs only when a render
/// for exactly that text lands while the entry still holds it; Esc, hiding the
/// palette or leaving the root view cancel it, and a changed query never
/// inherits it (pressing Enter again defers for the new text).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct PendingEnter {
    text: Option<String>,
}

impl PendingEnter {
    /// Whether an Enter is already waiting for `entry_text`.
    pub(crate) fn waiting_for(&self, entry_text: &str) -> bool {
        self.text.as_deref() == Some(entry_text)
    }

    /// Records an Enter pressed on `entry_text`. Returns false when one is
    /// already waiting for that very text (the existing timer stays armed).
    pub(crate) fn defer(&mut self, entry_text: &str) -> bool {
        if self.waiting_for(entry_text) {
            return false;
        }
        self.text = Some(entry_text.to_string());
        true
    }

    /// Drops the waiting Enter, if any.
    pub(crate) fn cancel(&mut self) {
        self.text = None;
    }

    /// A render of `rendered_query` landed while the entry holds `entry_text`:
    /// true means run the selected row now (and the wait is over).
    pub(crate) fn take_on_render(&mut self, rendered_query: &str, entry_text: &str) -> bool {
        let ready = self
            .text
            .as_deref()
            .is_some_and(|text| text == rendered_query && text == entry_text);
        if ready {
            self.text = None;
        }
        ready
    }

    /// The timeout fired: true means render `entry_text` synchronously and run
    /// it. The wait ends either way.
    pub(crate) fn take_on_timeout(&mut self, entry_text: &str) -> bool {
        self.text.take().is_some_and(|text| text == entry_text)
    }
}

/// A press of Enter on a stale list (R2.1, T#3). While it is pending, the next
/// render for the text Enter was pressed on runs the selected row at once;
/// after [`ENTER_DEFER_TIMEOUT`] the gate renders that text synchronously and
/// runs it. [`PendingEnter`] decides; this wraps it with the timer and widgets.
pub(crate) struct EnterGate {
    pending: RefCell<PendingEnter>,
    timer: RefCell<Option<glib::SourceId>>,
    entry: Entry,
    render_now: Rc<dyn Fn()>,
    run_selected: Rc<dyn Fn()>,
}

impl EnterGate {
    pub(crate) fn new(entry: &Entry, render_now: Rc<dyn Fn()>, run_selected: Rc<dyn Fn()>) -> Self {
        Self {
            pending: RefCell::new(PendingEnter::default()),
            timer: RefCell::new(None),
            entry: entry.clone(),
            render_now,
            run_selected,
        }
    }

    /// Whether an Enter is already waiting for what the entry holds now.
    pub(crate) fn waiting_for_entry(&self) -> bool {
        self.pending
            .borrow()
            .waiting_for(self.entry.text().as_str())
    }

    fn cancel_timer(&self) {
        if let Some(id) = self.timer.borrow_mut().take() {
            id.remove();
        }
    }

    /// Arms the deferred run for the text the entry holds now. Returns whether
    /// Enter was actually deferred.
    pub(crate) fn defer(self: &Rc<Self>) -> bool {
        if !self.pending.borrow_mut().defer(self.entry.text().as_str()) {
            return false;
        }
        self.cancel_timer();
        let gate = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(ENTER_DEFER_TIMEOUT, move || {
            if let Some(gate) = gate.upgrade() {
                gate.on_timeout();
            }
        });
        *self.timer.borrow_mut() = Some(id);
        true
    }

    /// Esc, hide, a view change, a new show: the Enter no longer applies.
    pub(crate) fn cancel(&self) {
        self.pending.borrow_mut().cancel();
        self.cancel_timer();
    }

    fn on_timeout(&self) {
        // The source is finished; removing it again would be an error.
        self.timer.borrow_mut().take();
        let run = self
            .pending
            .borrow_mut()
            .take_on_timeout(self.entry.text().as_str());
        if run {
            (self.render_now)();
            (self.run_selected)();
        }
    }

    /// Called after every render of the root list: if Enter is waiting for
    /// `rendered_query` and the entry still holds it, run the selection.
    pub(crate) fn after_render(&self, rendered_query: &str) {
        let run = self
            .pending
            .borrow_mut()
            .take_on_render(rendered_query, self.entry.text().as_str());
        if run {
            self.cancel_timer();
            (self.run_selected)();
        }
    }
}

pub(crate) fn empty_state_fallback_actions(query: &str) -> Vec<Action> {
    let query_trimmed = query.trim();
    if query_trimmed.is_empty() {
        return Vec::new();
    }

    let display_query = if query_trimmed.chars().count() > 36 {
        let truncated: String = query_trimmed.chars().take(36).collect();
        format!("{truncated}…")
    } else {
        query_trimmed.to_string()
    };

    vec![
        Action::new(
            "AI assistant",
            format!("Ask AI: \"{display_query}\""),
            ActionKind::Launcher(crate::action::LauncherCommand::AiChatWithPrompt(
                query_trimmed.to_string(),
            )),
            100,
        )
        .with_subtitle("Stream answer from local Ollama model")
        .with_icon("face-smile-symbolic"),
        Action::new(
            "Web search",
            format!("Search web for \"{display_query}\""),
            ActionKind::OpenUrl(format!(
                "https://www.google.com/search?q={}",
                crate::action::percent_encode(query_trimmed)
            )),
            90,
        )
        .with_subtitle("Search Google in default browser")
        .with_icon("system-search-symbolic"),
        Action::new(
            "Snippets",
            format!("Create snippet with \"{display_query}\""),
            ActionKind::Launcher(crate::action::LauncherCommand::CreateSnippet(
                query_trimmed.to_string(),
            )),
            80,
        )
        .with_subtitle("Save text as a reusable snippet")
        .with_icon("document-edit-symbolic"),
    ]
}

/// Refreshes the list for `query` without blocking the main thread (R4.6, G7):
/// the search goes through the shared [`SearchFlow`](crate::ui::search_flow),
/// so it is debounced, runs on a worker, and a newer keystroke or refresh
/// drops its result. Used by show, hide, Ctrl+P, pin/unpin, forms and undo.
/// `counter: None` updates the footer counter attached to `results`.
pub(crate) fn refresh_results(
    launcher: &Rc<RefCell<Zeshicast>>,
    results: &Rc<RefCell<Results>>,
    list: &ListBox,
    query: &str,
    counter: Option<&Label>,
) {
    let launcher = Rc::clone(launcher);
    let snapshot_source = Rc::clone(&launcher);
    let results = Rc::clone(results);
    let list = list.clone();
    let counter = counter.cloned();
    let displayed_query = query.to_string();
    crate::ui::search_flow::shared().request_root_search(
        query.to_string(),
        move || snapshot_source.borrow().search_data(),
        move |actions, phase| {
            // The complete rows of this query are on screen already: swapping
            // in the quick ones would only drop the highlighted row for a blink.
            if phase == Phase::Quick && results.borrow().query() == displayed_query {
                return;
            }
            deliver_results(
                &launcher,
                &results,
                &list,
                &displayed_query,
                counter.as_ref(),
                actions,
                phase,
            );
        },
    );
}

/// The end of every asynchronous search of the root list, keystroke or
/// refresh (L1): render the rows, then let a waiting Enter run if they are the
/// rows it was pressed for. A refresh shares the keystroke's generation and can
/// supersede it, so it has to complete the Enter as well; otherwise Enter
/// waited the full timeout and fell back to a blocking search.
///
/// An Enter pressed before any row was on screen means "the best match", which
/// only the complete list knows, so the quick one leaves it waiting (P3-1).
pub(crate) fn deliver_results(
    launcher: &Rc<RefCell<Zeshicast>>,
    results: &Rc<RefCell<Results>>,
    list: &ListBox,
    query: &str,
    counter: Option<&Label>,
    actions: Vec<Action>,
    phase: Phase,
) {
    let selected = list
        .selected_row()
        .and_then(|row| action_index_for_row(&row))
        .unwrap_or(0);
    let from_the_top = {
        let results = results.borrow();
        starts_from_the_top(results.has_quick_rows_of(query), selected)
    };
    render_results(&launcher.borrow(), results, list, query, counter, actions);
    if phase == Phase::Quick {
        results.borrow_mut().mark_quick();
        return;
    }
    if from_the_top {
        select_first_action_row(list);
    }
    // Upgraded into a local so no borrow of `results` is held while the
    // selected row runs (it may refresh the list again).
    let gate = results.borrow().enter_gate();
    if let Some(gate) = gate {
        gate.after_render(query);
    }
}

/// Searches and renders on the calling thread. Only for the hidden first
/// render at startup and the Enter fallback after [`ENTER_DEFER_TIMEOUT`],
/// where the caller needs the list *now*; everything else uses
/// [`refresh_results`].
pub(crate) fn render_results_blocking(
    launcher: &Zeshicast,
    results: &Rc<RefCell<Results>>,
    list: &ListBox,
    query: &str,
    counter: Option<&Label>,
) {
    render_results(
        launcher,
        results,
        list,
        query,
        counter,
        launcher.search(query),
    );
}

/// The mode badge follows every keystroke immediately: it is cheap, and the
/// debounced search must not delay visible feedback (M-1).
pub(crate) fn update_mode_badge(mode_badge: &Label, query: &str) {
    if query.starts_with('=') {
        mode_badge.set_text("Calculator");
        mode_badge.set_visible(true);
    } else if query.starts_with("file ") || query.starts_with("find ") {
        mode_badge.set_text("File search");
        mode_badge.set_visible(true);
    } else {
        mode_badge.set_visible(false);
    }
}

/// The rendering half of the search flow: everything that touches widgets.
///
/// Split out of [`render_results_blocking`] so the search itself can run later (debounced
/// and, eventually, off the main loop) while rendering happens on the main
/// thread (M-1).
pub(crate) fn render_results(
    launcher: &Zeshicast,
    results: &Rc<RefCell<Results>>,
    list: &ListBox,
    query: &str,
    counter: Option<&Label>,
    actions: Vec<Action>,
) {
    // R2.12: remember what was selected so a refresh (Pin, Delete, a timer)
    // keeps the highlight where it was instead of jumping back to the top.
    let previous_query = results.borrow().query().to_string();
    let previous_identity = list
        .selected_row()
        .and_then(|row| action_for_row(results, &row))
        .map(|action| action.identity());
    let previous_index = list
        .selected_row()
        .and_then(|row| action_index_for_row(&row))
        .unwrap_or(0);

    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    // Calculator inline result. It is appended here (so it is the first row) and
    // prepended to `displayed_actions` below, which is what keeps `results[i]`
    // aligned with the row the user highlighted.
    let calc = calc_row_action(query);
    if let Some(action) = &calc {
        list.append(&crate::ui::result_row(action));
    }

    let displayed_actions = if query.trim().is_empty() {
        append_grouped_root_actions(launcher, list, actions)
    } else if !actions.is_empty() {
        append_typed_groups(list, actions)
    } else if !query.starts_with('=') {
        let header_row = gtk::ListBoxRow::new();
        header_row.set_selectable(false);
        header_row.set_activatable(false);

        let header_box = GtkBox::new(Orientation::Vertical, 4);
        header_box.set_margin_top(16);
        header_box.set_margin_bottom(8);
        header_box.set_margin_start(crate::ui::GUTTER);
        header_box.set_margin_end(crate::ui::GUTTER);

        let title_lbl = Label::new(Some(&format!("No results for \"{query}\"")));
        title_lbl.add_css_class("no-results-label");
        title_lbl.set_halign(gtk::Align::Start);

        let subtitle_lbl = Label::new(Some("Quick actions"));
        subtitle_lbl.add_css_class("section-header");
        subtitle_lbl.set_halign(gtk::Align::Start);

        header_box.append(&title_lbl);
        header_box.append(&subtitle_lbl);
        header_row.set_child(Some(&header_box));
        list.append(&header_row);

        let fallbacks = empty_state_fallback_actions(query);
        for action in &fallbacks {
            list.append(&crate::ui::result_row(action));
        }
        fallbacks
    } else {
        Vec::new()
    };

    let displayed_actions = with_calc_row_first(calc, displayed_actions);
    if ROW_ENTRANCE.with(RowEntrance::take) {
        mark_row_entrance(list);
    }

    let total = displayed_actions.len();
    results.borrow_mut().replace(displayed_actions, query);
    tag_action_rows(list, results);
    let same_query = previous_query == query;
    let anchor = if same_query {
        previous_identity.as_deref()
    } else {
        None
    };
    let fallback = if same_query { previous_index } else { 0 };
    select_action_row(list, results, anchor, fallback);

    // The search's count, "33 results", while there is a query (direction
    // C). Without an explicit counter the search bar's own is used, so no
    // refresh skips it (L2).
    let attached = results.borrow().counter.clone();
    if let Some(ctr) = counter.or(attached.as_ref()) {
        match result_count_text(query, total) {
            Some(text) => {
                ctr.set_text(&text);
                ctr.set_visible(true);
            }
            None => ctr.set_visible(false),
        }
    }
}

/// "1 result", "33 results"; nothing for an empty query or no results.
fn result_count_text(query: &str, total: usize) -> Option<String> {
    match total {
        _ if query.trim().is_empty() => None,
        0 => None,
        1 => Some("1 result".to_string()),
        n => Some(format!("{n} results")),
    }
}

/// R7.11: the row entrance plays once per opening of the palette, on the
/// first render after it is shown, never on every keystroke.
#[derive(Debug, Default)]
pub(crate) struct RowEntrance {
    armed: std::cell::Cell<bool>,
}

impl RowEntrance {
    /// The palette is being shown: the next render animates its rows.
    pub(crate) fn arm(&self) {
        self.armed.set(true);
    }

    /// Whether this render animates, disarming for the renders after it.
    pub(crate) fn take(&self) -> bool {
        self.armed.replace(false)
    }
}

thread_local! {
    pub(crate) static ROW_ENTRANCE: RowEntrance = RowEntrance::default();
}

/// How many leading rows get a stagger step; the rest enter with the last.
const STAGGERED_ROWS: usize = 5;

/// The entrance classes for the `index`-th result row.
pub(crate) fn entrance_classes(index: usize) -> [String; 2] {
    [
        "row-enter".to_string(),
        format!("row-stagger-{}", index.min(STAGGERED_ROWS - 1)),
    ]
}

fn mark_row_entrance(list: &ListBox) {
    let mut index = 0;
    let mut child = list.first_child();
    while let Some(widget) = child {
        if widget.has_css_class("result-row") {
            for class in entrance_classes(index) {
                widget.add_css_class(&class);
            }
            index += 1;
        }
        child = widget.next_sibling();
    }
}

/// Select the action row that matches `identity`, or the row at
/// `fallback_index` (clamped to the list). R2.12: Pin and Delete rebuild the
/// list; the highlight should stay on the same action, not jump to row 0.
fn select_action_row(
    list: &ListBox,
    results: &Rc<RefCell<Results>>,
    identity: Option<&str>,
    fallback_index: usize,
) {
    let index = identity
        .and_then(|identity| {
            let results = results.borrow();
            (0..results.len()).find(|index| {
                results
                    .get(*index)
                    .is_some_and(|action| action.identity() == identity)
            })
        })
        .unwrap_or(fallback_index);
    let mut cursor = index;
    loop {
        let tag = format!("{ACTION_ROW_TAG}{cursor}");
        let mut position = 0;
        while let Some(row) = list.row_at_index(position) {
            if row.is_selectable() && row.widget_name().as_str() == tag {
                list.select_row(Some(&row));
                return;
            }
            position += 1;
        }
        if cursor == 0 {
            return;
        }
        cursor -= 1;
    }
}

pub(crate) fn set_raw_result_actions(
    results: &Rc<RefCell<Results>>,
    list: &ListBox,
    actions: Vec<Action>,
    query: &str,
    empty_message: &str,
) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    for action in &actions {
        list.append(&crate::ui::result_row(action));
    }

    if actions.is_empty() {
        let row = gtk::ListBoxRow::new();
        row.set_selectable(false);
        row.set_activatable(false);
        let lbl = Label::new(Some(empty_message));
        lbl.add_css_class("no-results-label");
        lbl.set_halign(gtk::Align::Center);
        lbl.set_hexpand(true);
        lbl.set_margin_top(30);
        lbl.set_margin_bottom(30);
        row.set_child(Some(&lbl));
        list.append(&row);
    }

    results.borrow_mut().replace(actions, query);
    tag_action_rows(list, results);
    select_first_action_row(list);
}

/// The actions the list will show, calculator row first (B-4). It has to match
/// the order in which the rows are appended above.
pub(crate) fn with_calc_row_first(calc: Option<Action>, actions: Vec<Action>) -> Vec<Action> {
    match calc {
        Some(action) => std::iter::once(action).chain(actions).collect(),
        None => actions,
    }
}

/// The calculator row for a `=…` query, as a real action (B-4).
///
/// The row used to be a hand-built widget that was *not* part of
/// `results`, while `action_index_for_row` counts selectable rows: every action
/// below it was reachable one row too high, and highlighting the calculator row
/// ran somebody else's action. The old fake "evaluator" also just echoed the
/// expression back, so `=2+2` displayed `2+2` instead of `4`.
pub(crate) fn calc_row_action(query: &str) -> Option<Action> {
    let expr = query.strip_prefix('=')?.trim();
    crate::search::calculator::calc_action(expr)
}

fn append_grouped_root_actions(
    launcher: &Zeshicast,
    list: &ListBox,
    actions: Vec<Action>,
) -> Vec<Action> {
    let recent_top: std::collections::HashSet<String> =
        launcher.recent_top_identities(8).into_iter().collect();

    let sections = [
        "Favourites",
        "Recent",
        "Command center",
        "Applications",
        "Library",
    ];
    let mut buckets = sections
        .iter()
        .map(|section| (*section, Vec::<Action>::new()))
        .collect::<Vec<_>>();

    for action in actions {
        let section = root_action_section(launcher, &action, &recent_top);
        if let Some((_, actions)) = buckets.iter_mut().find(|(name, _)| *name == section) {
            actions.push(action);
        }
    }

    let mut displayed_actions = Vec::new();
    for (section, actions) in buckets {
        if actions.is_empty() {
            continue;
        }
        list.append(&crate::ui::section_header(section));
        for action in actions {
            list.append(&crate::ui::result_row(&action));
            displayed_actions.push(action);
        }
    }
    displayed_actions
}

/// A query's results under one header per kind (Applications, Commands, …),
/// the kinds in the order their best result ranked, each kind's results in
/// rank order: the first row is still the best match (direction C).
fn append_typed_groups(list: &ListBox, actions: Vec<Action>) -> Vec<Action> {
    let mut groups: Vec<(&'static str, Vec<Action>)> = Vec::new();
    for action in actions {
        let section = typed_section(&action.category);
        match groups.iter_mut().find(|(name, _)| *name == section) {
            Some((_, members)) => members.push(action),
            None => groups.push((section, vec![action])),
        }
    }
    let mut displayed = Vec::new();
    for (section, members) in groups {
        list.append(&crate::ui::section_header(section));
        for action in members {
            list.append(&crate::ui::result_row(&action));
            displayed.push(action);
        }
    }
    displayed
}

/// The header a query's result is grouped under.
fn typed_section(category: &str) -> &'static str {
    match category {
        "App" => "Applications",
        "Zeshicast" | "System" | "Audio" | "Network" | "Media" | "Notifications" | "Binary" => {
            "Commands"
        }
        "Window" | "Niri" | "Hyprland" | "Sway" => "Windows",
        "Snippet" => "Snippets",
        "Clipboard" => "Clipboard",
        "Quicklink" => "Quicklinks",
        "Script" => "Scripts",
        "Browser tab" => "Browser tabs",
        "Ext" => "Extensions",
        "Calculator" => "Calculator",
        // Extension and custom commands name their own kind.
        _ => "Commands",
    }
}

fn root_action_section(
    launcher: &Zeshicast,
    action: &Action,
    recent_top: &std::collections::HashSet<String>,
) -> &'static str {
    if launcher.is_pinned(action) {
        return "Favourites";
    }

    let identity = launcher.usage_identity_for(action);
    if recent_top.contains(&identity) {
        return "Recent";
    }

    match action.category.as_str() {
        "Zeshicast" | "System" | "Audio" | "Network" | "Media" | "Notifications" => {
            "Command center"
        }
        "App" => "Applications",
        _ => "Library",
    }
}

pub(crate) fn selected_action(list: &ListBox, results: &Rc<RefCell<Results>>) -> Option<Action> {
    let row = list.selected_row()?;
    let index = action_index_for_row(&row)?;
    results.borrow().get(index).cloned()
}

pub(crate) fn action_for_row(
    results: &Rc<RefCell<Results>>,
    row: &gtk::ListBoxRow,
) -> Option<Action> {
    let index = action_index_for_row(row)?;
    results.borrow().get(index).cloned()
}

/// Prefix of the tag that ties a row to the action it displays (B-4).
const ACTION_ROW_TAG: &str = "zeshicast-action-row:";

/// Tie every selectable row to the action registered for it.
///
/// The row list and `results` are built by different code paths, and
/// `action_index_for_row` used to *count* selectable rows to guess which action a
/// highlighted row stood for. Whenever the two disagreed -- exactly the case with
/// the hand-built calculator row, which was in the list but not in `results` --
/// the guess was silently one off, and highlighting a row ran its neighbour's
/// action. Tagging removes the guess: a row reports the index it was registered
/// under, and a selectable row nobody registered (more rows than actions) has no
/// tag at all, so nothing runs instead of the wrong thing.
fn tag_action_rows(list: &ListBox, results: &Rc<RefCell<Results>>) {
    let registered = results.borrow().len();
    let mut next = 0usize;
    let mut index = 0;
    while let Some(row) = list.row_at_index(index) {
        if row.is_selectable() {
            row.set_widget_name(&match next < registered {
                true => format!("{ACTION_ROW_TAG}{next}"),
                false => String::new(),
            });
            next += 1;
        }
        index += 1;
    }
}

/// Which action a highlighted row displays (B-4).
fn action_index_for_row(row: &gtk::ListBoxRow) -> Option<usize> {
    action_index_from_tag(&row.widget_name())
}

/// Read the action index back out of a row tag.
pub(crate) fn action_index_from_tag(tag: &str) -> Option<usize> {
    tag.strip_prefix(ACTION_ROW_TAG)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{
        PendingEnter, Results, RowEntrance, entrance_classes, result_count_text,
        starts_from_the_top, typed_section,
    };

    #[test]
    fn a_late_best_match_is_highlighted_unless_the_user_chose_a_row() {
        let mut results = Results::new();
        results.replace(Vec::new(), "fi");
        results.mark_quick();
        assert!(starts_from_the_top(results.has_quick_rows_of("fi"), 0));
        assert!(
            !starts_from_the_top(results.has_quick_rows_of("fi"), 2),
            "moved with the arrows"
        );
        assert!(!results.has_quick_rows_of("fir"));
        results.replace(Vec::new(), "fi");
        assert!(
            !results.has_quick_rows_of("fi"),
            "a refresh of the complete rows keeps the highlight"
        );
    }

    #[test]
    fn a_query_counts_its_results() {
        assert_eq!(result_count_text("fi", 33).as_deref(), Some("33 results"));
        assert_eq!(result_count_text("fi", 1).as_deref(), Some("1 result"));
        assert_eq!(result_count_text("fi", 0), None);
        assert_eq!(
            result_count_text("  ", 12),
            None,
            "no count without a query"
        );
    }

    #[test]
    fn query_results_group_by_kind() {
        assert_eq!(typed_section("App"), "Applications");
        assert_eq!(typed_section("Zeshicast"), "Commands");
        assert_eq!(typed_section("Network"), "Commands");
        assert_eq!(typed_section("Niri"), "Windows");
        assert_eq!(typed_section("Deploy"), "Commands");
    }

    #[test]
    fn rows_enter_once_per_show_not_per_keystroke() {
        let entrance = RowEntrance::default();
        assert!(!entrance.take(), "no entrance before the palette is shown");
        entrance.arm();
        assert!(entrance.take(), "the first render after a show animates");
        assert!(!entrance.take(), "typing re-renders without the entrance");
        entrance.arm();
        assert!(entrance.take(), "the next show animates again");
    }

    #[test]
    fn the_stagger_stops_after_five_rows() {
        assert_eq!(entrance_classes(0), ["row-enter", "row-stagger-0"]);
        assert_eq!(entrance_classes(4), ["row-enter", "row-stagger-4"]);
        assert_eq!(entrance_classes(9), ["row-enter", "row-stagger-4"]);
    }

    #[test]
    fn a_deferred_enter_runs_once_on_the_matching_render() {
        let mut pending = PendingEnter::default();
        assert!(pending.defer("fire"));
        assert!(
            !pending.take_on_render("fir", "fire"),
            "an older query's rows are not the ones Enter was pressed for"
        );
        assert!(pending.take_on_render("fire", "fire"));
        assert!(
            !pending.take_on_render("fire", "fire"),
            "a second render of the same query must not run it again"
        );
        assert!(
            !pending.take_on_timeout("fire"),
            "the timeout after a run does nothing"
        );
    }

    #[test]
    fn a_cancelled_enter_never_runs() {
        // Esc clears the entry: the empty-query render must not launch the
        // top root row.
        let mut pending = PendingEnter::default();
        pending.defer("fire");
        pending.cancel();
        assert!(!pending.take_on_render("", ""));
        assert!(!pending.take_on_render("fire", "fire"));
        assert!(!pending.take_on_timeout("fire"), "timeout after cancel");
    }

    #[test]
    fn esc_clearing_the_entry_does_not_run_the_root_list_even_uncancelled() {
        // Belt and braces: the rows must be for the text Enter was pressed on.
        let mut pending = PendingEnter::default();
        pending.defer("fire");
        assert!(!pending.take_on_render("", ""));
        assert!(!pending.take_on_timeout(""));
    }

    #[test]
    fn a_changed_query_does_not_inherit_the_enter() {
        let mut pending = PendingEnter::default();
        pending.defer("fire");
        assert!(!pending.take_on_render("firef", "firef"));
        assert!(!pending.waiting_for("firef"));
        assert!(
            pending.defer("firef"),
            "Enter on the new text defers again, for that text"
        );
        assert!(pending.take_on_render("firef", "firef"));
    }

    #[test]
    fn the_timeout_runs_once_and_ends_the_wait() {
        let mut pending = PendingEnter::default();
        pending.defer("fire");
        assert!(pending.take_on_timeout("fire"));
        assert!(
            !pending.take_on_render("fire", "fire"),
            "the late async render must not run it a second time"
        );
        assert!(!pending.take_on_timeout("fire"));
    }

    #[test]
    fn the_timeout_with_a_changed_entry_does_nothing() {
        let mut pending = PendingEnter::default();
        pending.defer("fire");
        assert!(!pending.take_on_timeout("firefox"));
        assert_eq!(pending, PendingEnter::default());
    }

    #[test]
    fn a_second_enter_on_the_same_text_keeps_the_first_waiting() {
        let mut pending = PendingEnter::default();
        assert!(pending.defer("fire"));
        assert!(pending.waiting_for("fire"));
        assert!(!pending.defer("fire"));
    }
}
