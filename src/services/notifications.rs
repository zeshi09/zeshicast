use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotificationSnapshot {
    pub backend: Option<String>,
    pub count: Option<u32>,
    pub dnd: Option<bool>,
    pub history: Vec<NotificationEntrySnapshot>,
}

impl NotificationSnapshot {
    pub fn is_available(&self) -> bool {
        self.backend.is_some()
    }
}

/// A notification command-center action routed to our own store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationAction {
    ToggleDnd,
    ClearAll,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationEntrySnapshot {
    pub id: Option<u32>,
    pub app_name: Option<String>,
    pub summary: String,
    pub body: Option<String>,
    pub timestamp: Option<String>,
    /// When it arrived (Unix seconds), for the Today / Earlier groups.
    pub received_at: Option<u64>,
    /// A `critical` notification: marked in the history and in the toast.
    pub critical: bool,
}

// ── Internal store ───────────────────────────────────────────────────────────
//
// zeshicast is the notification daemon: it owns `org.freedesktop.Notifications`
// (see ui/notify_server.rs) and records every incoming notification here. No
// external daemon (swaync/dunst) is involved.
//
// The store is process-global, not thread-local: extension failures and HTTP
// errors are reported from worker threads (`action.rs`), and a thread-local
// store would silently drop those notifications (N-6). A `Mutex` keeps every
// caller on one state no matter which thread it runs on.

#[derive(Clone)]
struct StoredNotification {
    id: u32,
    app_name: String,
    summary: String,
    body: String,
    received_at: u64,
    /// The D-Bus sender that created it, when it came from the bus. Internal
    /// pushes have no sender and may act on anything.
    sender: Option<String>,
    /// A `critical` notification: always shown, marked in the UI.
    critical: bool,
    /// The client's `(key, label)` actions; the session-only part of the
    /// entry (not persisted: a restored row has no client to call back).
    actions: Vec<(String, String)>,
    /// The client keeps it after an action was invoked (`resident` hint).
    resident: bool,
    /// Arrived in private mode: its body is never written to disk, not even
    /// when an undo saves the entry again.
    private: bool,
}

/// Entries taken out of the history that an undo can still bring back. Their
/// clients hear `NotificationClosed` only when that stops being possible.
struct DismissedBatch {
    token: u64,
    entries: Vec<StoredNotification>,
}

#[derive(Default)]
struct NotificationState {
    entries: Vec<StoredNotification>,
    dismissed: Option<DismissedBatch>,
    last_token: u64,
    dnd: bool,
    next_id: u32,
    running: bool,
}

fn state() -> &'static Mutex<NotificationState> {
    static STATE: OnceLock<Mutex<NotificationState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(NotificationState {
            next_id: 1,
            dnd: load_persisted_dnd(),
            ..Default::default()
        })
    })
}

/// Lock the store, recovering the data if a previous holder panicked: a poisoned
/// notification store is still readable, and aborting on it is worse.
fn lock_state() -> std::sync::MutexGuard<'static, NotificationState> {
    state().lock().unwrap_or_else(|poison| poison.into_inner())
}

const MAX_HISTORY: usize = 100;

type ChangeListener = std::sync::Arc<dyn Fn() + Send + Sync>;

static LISTENERS: OnceLock<Mutex<Vec<ChangeListener>>> = OnceLock::new();

/// Registers a callback that runs after every change to the history or DND
/// state (R4.7): the UI wakes the main loop instead of polling on a timer.
pub fn on_change(listener: impl Fn() + Send + Sync + 'static) {
    LISTENERS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push(std::sync::Arc::new(listener));
}

fn notify_listeners() {
    let Some(listeners) = LISTENERS.get() else {
        return;
    };
    let listeners: Vec<ChangeListener> =
        listeners.lock().unwrap_or_else(|p| p.into_inner()).clone();
    for listener in listeners {
        listener();
    }
}

fn bump() {
    notify_listeners();
}

/// Where history is saved once the daemon turns persistence on (Q6.5), and
/// whether bodies are saved (not in private mode). Off for the CLI and tests.
struct Persistence {
    config_dir: std::path::PathBuf,
    keep_bodies: bool,
}

static PERSISTENCE: Mutex<Option<Persistence>> = Mutex::new(None);

fn persistence() -> std::sync::MutexGuard<'static, Option<Persistence>> {
    PERSISTENCE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
}

/// Save history under `config_dir` from now on, and load what an earlier
/// run saved. Ids continue after the stored ones, so a replacement from a
/// client that kept an old id cannot hit another app's restored entry.
pub fn enable_persistence(config_dir: &std::path::Path, keep_bodies: bool) {
    let rows = crate::services::storage::notifications_load(config_dir, MAX_HISTORY)
        .unwrap_or_else(|error| {
            log::warn!("notification history not restored: {error}");
            Vec::new()
        });
    {
        let mut state = lock_state();
        let restored = rows.into_iter().map(|row| StoredNotification {
            id: row.id,
            app_name: row.app_name,
            summary: row.summary,
            body: row.body.unwrap_or_default(),
            received_at: row.received_at,
            sender: None,
            critical: row.critical,
            actions: Vec::new(),
            resident: false,
            private: false,
        });
        for entry in restored {
            if !state.entries.iter().any(|existing| existing.id == entry.id) {
                state.entries.push(entry);
            }
        }
        state
            .entries
            .sort_by_key(|entry| std::cmp::Reverse(entry.received_at));
        state.entries.truncate(MAX_HISTORY);
        let next = state
            .entries
            .iter()
            .map(|entry| entry.id)
            .max()
            .unwrap_or(0);
        state.next_id = state.next_id.max(next.saturating_add(1)).max(1);
    }
    *persistence() = Some(Persistence {
        config_dir: config_dir.to_path_buf(),
        keep_bodies,
    });
}

/// Private mode on: new notifications are saved without their body.
pub fn set_keep_bodies(keep_bodies: bool) {
    if let Some(persistence) = persistence().as_mut() {
        persistence.keep_bodies = keep_bodies;
    }
}

fn save(entry: &StoredNotification) {
    let Some((config_dir, keep_bodies)) = persistence()
        .as_ref()
        .map(|p| (p.config_dir.clone(), p.keep_bodies))
    else {
        return;
    };
    let row = crate::services::storage::NotificationRow {
        id: entry.id,
        app_name: entry.app_name.clone(),
        summary: entry.summary.clone(),
        body: (keep_bodies && !entry.private).then(|| entry.body.clone()),
        received_at: entry.received_at,
        critical: entry.critical,
    };
    // R4.2: queued, not waited for: this runs on the GTK main thread for
    // every Notify, and the entry is already in the in-memory history.
    if let Err(error) =
        crate::services::storage::notification_save_in_background(&config_dir, &row, MAX_HISTORY)
    {
        log::warn!("could not save the notification: {error}");
    }
}

fn persisted_dir() -> Option<std::path::PathBuf> {
    persistence().as_ref().map(|p| p.config_dir.clone())
}

/// Caps for untrusted notification text (M-14): any client on the session bus
/// could otherwise make the daemon hold (and render) megabytes per notification.
const MAX_APP_NAME_BYTES: usize = 1024;
const MAX_SUMMARY_BYTES: usize = 4 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
/// Limits for `actions`, in pairs and in bytes per string.
const MAX_ACTIONS: usize = 8;
const MAX_ACTION_KEY_BYTES: usize = 256;
const MAX_ACTION_LABEL_BYTES: usize = 256;

/// Truncate `text` to at most `max_bytes`, never splitting a UTF-8 character.
fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// [`truncate_utf8`] in place, giving the rest of the allocation back.
fn cap_string(text: &mut String, max_bytes: usize) {
    if text.len() > max_bytes {
        *text = truncate_utf8(text, max_bytes).to_string();
    }
}

/// Cap the wire `actions` array, keeping pairs whole. A key is sent back to
/// the app, so an oversized one drops its pair instead of being cut; the
/// `default` action keeps a place however late it comes.
fn cap_actions(wire: &[String]) -> Vec<String> {
    let mut pairs = parse_actions(wire);
    pairs.retain(|(key, _)| key.len() <= MAX_ACTION_KEY_BYTES);
    if let Some(position) = pairs.iter().position(|(key, _)| key == DEFAULT_ACTION_KEY)
        && position >= MAX_ACTIONS
    {
        pairs.swap(MAX_ACTIONS - 1, position);
    }
    pairs.truncate(MAX_ACTIONS);
    pairs
        .into_iter()
        .flat_map(|(key, mut label)| {
            cap_string(&mut label, MAX_ACTION_LABEL_BYTES);
            [key, label]
        })
        .collect()
}

/// DND is the one piece of notification state that must survive daemon restarts,
/// so we persist it to a tiny file next to the rest of the config.
fn dnd_state_path() -> std::path::PathBuf {
    crate::config::home_dir().join(".config/zeshicast/dnd")
}

fn load_persisted_dnd() -> bool {
    std::fs::read_to_string(dnd_state_path())
        .map(|value| value.trim() == "1")
        .unwrap_or(false)
}

fn persist_dnd(dnd: bool) {
    let path = dnd_state_path();
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        log::warn!("could not create {}: {error}", parent.display());
    }
    // Losing this only means do-not-disturb is not remembered across restarts,
    // so it is a warning and not an error.
    if let Err(error) = std::fs::write(&path, if dnd { "1" } else { "0" }) {
        log::warn!(
            "could not persist do-not-disturb to {}: {error}",
            path.display()
        );
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// What a client asked us to do with a notification (G4, freedesktop spec).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotificationRequest {
    pub app_name: String,
    pub summary: String,
    pub body: String,
    pub replaces_id: u32,
    /// `hints["urgency"] == 2`: shown even under Do Not Disturb, styled red.
    pub critical: bool,
    /// `hints["transient"] == true`: shown once, never written to history.
    pub transient: bool,
    /// `hints["resident"] == true`: an invoked action does not close it.
    pub resident: bool,
    /// `expire_timeout` from the call: 0 = never expires on its own.
    pub expire_timeout: i32,
    /// The wire `actions` array: alternating key, label.
    pub actions: Vec<String>,
}

impl NotificationRequest {
    /// Cut untrusted text to the limits. The server does this before anything
    /// reads the request, so the history and the toast share the result.
    pub fn cap(&mut self) {
        cap_string(&mut self.app_name, MAX_APP_NAME_BYTES);
        cap_string(&mut self.summary, MAX_SUMMARY_BYTES);
        cap_string(&mut self.body, MAX_BODY_BYTES);
        self.actions = cap_actions(&self.actions);
    }
}

/// The key of the action Enter / click invokes (freedesktop spec).
pub const DEFAULT_ACTION_KEY: &str = "default";

/// Pair the wire `actions` array (key, label, key, label…). A trailing key
/// without a label is dropped.
pub fn parse_actions(wire: &[String]) -> Vec<(String, String)> {
    let (pairs, _trailing) = wire.as_chunks::<2>();
    pairs
        .iter()
        .map(|[key, label]| (key.clone(), label.clone()))
        .collect()
}

fn has_default_action(actions: &[(String, String)]) -> bool {
    actions.iter().any(|(key, _)| key == DEFAULT_ACTION_KEY)
}

/// Whether the stored notification `id` offers a `default` action.
pub fn notification_has_default_action(id: u32) -> bool {
    lock_state()
        .entries
        .iter()
        .find(|entry| entry.id == id)
        .is_some_and(|entry| has_default_action(&entry.actions))
}

type ActionHook = std::sync::Arc<dyn Fn(u32, &str, Option<&str>) + Send + Sync>;

static ACTION_HOOK: Mutex<Option<ActionHook>> = Mutex::new(None);

/// The D-Bus server registers how `ActionInvoked` reaches the bus.
pub fn set_action_hook(hook: impl Fn(u32, &str, Option<&str>) + Send + Sync + 'static) {
    *ACTION_HOOK.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::sync::Arc::new(hook));
}

/// Invoke the notification's `default` action: emit `ActionInvoked(id,
/// "default")` to its client. Returns false when there is no such action (or
/// no server to tell). As the spec has it, that ends the notification unless
/// it is `resident`, so the action cannot be invoked twice.
pub fn invoke_default_action(id: u32) -> bool {
    let (sender, resident) = {
        let state = lock_state();
        let Some(entry) = state.entries.iter().find(|entry| entry.id == id) else {
            return false;
        };
        if !has_default_action(&entry.actions) {
            return false;
        }
        (entry.sender.clone(), entry.resident)
    };
    let hook = ACTION_HOOK
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    match hook {
        Some(hook) => {
            hook(id, DEFAULT_ACTION_KEY, sender.as_deref());
            if !resident {
                close_notification_reason(id, None, CloseReason::Dismissed);
            }
            true
        }
        None => false,
    }
}

/// Why the server closed a notification; the wire values of `NotificationClosed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    ClosedByCall = 3,
}

impl CloseReason {
    pub fn wire(self) -> u32 {
        self as u32
    }
}

/// Record an incoming notification. Reuses `replaces_id` when non-zero (the
/// notification spec's replacement semantics); returns the resolved id.
pub fn push_notification(app_name: &str, summary: &str, body: &str, replaces_id: u32) -> u32 {
    push_notification_from(app_name, summary, body, replaces_id, None)
}

/// [`push_notification`] with the D-Bus sender of the caller.
///
/// A session-bus peer must only be able to replace its *own* notification: with
/// the sender on the entry, `replaces_id` from a different client is treated as
/// a brand-new notification instead of a hijack (Low finding, notify_server).
pub fn push_notification_from(
    app_name: &str,
    summary: &str,
    body: &str,
    replaces_id: u32,
    sender: Option<&str>,
) -> u32 {
    push_request_from(
        NotificationRequest {
            app_name: app_name.to_string(),
            summary: summary.to_string(),
            body: body.to_string(),
            replaces_id,
            ..Default::default()
        },
        sender,
    )
}

/// Record an incoming notification as the server received it: transient ones
/// stay out of the history, critical ones are kept and marked.
pub fn push_request_from(mut request: NotificationRequest, sender: Option<&str>) -> u32 {
    request.cap();
    let private = persistence().as_ref().is_some_and(|p| !p.keep_bodies);
    let mut state = lock_state();
    let id = resolve_id(&mut state, request.replaces_id, sender);
    let replaced_row = state.entries.iter().any(|entry| entry.id == id);
    state.entries.retain(|entry| entry.id != id);
    // A dismissed one that is replaced is live again: an undo must not bring
    // the old text back beside it.
    if let Some(batch) = state.dismissed.as_mut() {
        batch.entries.retain(|entry| entry.id != id);
    }
    if request.transient {
        // Shown once by the caller, never remembered. The id is still spent so
        // a later notification cannot collide with it; the toast is keyed by
        // that id until it expires or the user closes it.
        drop(state);
        transient_ids().insert(id, sender.map(str::to_string));
        // The persistent one it replaced must not return after a restart.
        if replaced_row {
            delete_saved(id);
        }
        bump();
        return id;
    }
    // A transient replaced by a persistent one is no longer transient.
    transient_ids().remove(&id);
    state.entries.insert(
        0,
        StoredNotification {
            id,
            app_name: request.app_name,
            summary: request.summary,
            body: request.body,
            received_at: now_secs(),
            sender: sender.map(str::to_string),
            critical: request.critical,
            actions: parse_actions(&request.actions),
            resident: request.resident,
            private,
        },
    );
    let evicted = evict_overflow(&mut state.entries);
    let saved = state.entries[0].clone();
    drop(state);
    bump();
    save(&saved);
    for old in evicted {
        notify_closed(old, CloseReason::Expired);
    }
    id
}

/// Drop what no longer fits in the history and name it, so its clients can
/// be told. The database applies the same limit when it saves.
fn evict_overflow(entries: &mut Vec<StoredNotification>) -> Vec<u32> {
    entries
        .split_off(entries.len().min(MAX_HISTORY))
        .into_iter()
        .map(|entry| entry.id)
        .collect()
}

/// Whether `entries` holds `id` and `sender` may act on it (an internal
/// caller, with no sender, may act on anything).
fn owns(entries: &[StoredNotification], id: u32, sender: Option<&str>) -> bool {
    entries
        .iter()
        .find(|entry| entry.id == id)
        .is_some_and(|entry| sender.is_none() || entry.sender.as_deref() == sender)
}

/// [`owns`] for the entries an undo can still bring back.
fn owns_dismissed(state: &NotificationState, id: u32, sender: Option<&str>) -> bool {
    state
        .dismissed
        .as_ref()
        .is_some_and(|batch| owns(&batch.entries, id, sender))
}

/// The id a new notification gets: `replaces_id` only when it names an entry
/// this sender owns, a fresh id otherwise (an unknown `replaces_id` must not
/// resurrect a dead id).
fn resolve_id(state: &mut NotificationState, replaces_id: u32, sender: Option<&str>) -> u32 {
    if replaces_id != 0
        && (owns(&state.entries, replaces_id, sender)
            || owns_dismissed(state, replaces_id, sender)
            || transient_ids()
                .get(&replaces_id)
                .is_some_and(|owner| sender.is_none() || owner.as_deref() == sender))
    {
        return replaces_id;
    }
    let id = state.next_id;
    state.next_id = state.next_id.checked_add(1).unwrap_or(1);
    id
}

/// R3.7: transient notifications are on screen only; these are their ids while
/// they live (so the toast can still be replaced or closed by id).
type TransientIds = std::collections::HashMap<u32, Option<String>>;

fn transient_ids() -> std::sync::MutexGuard<'static, TransientIds> {
    static TRANSIENT: OnceLock<Mutex<TransientIds>> = OnceLock::new();
    TRANSIENT
        .get_or_init(|| Mutex::new(TransientIds::new()))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
}

/// R3.7: the toast of `id` closed (expired or dismissed). Only a transient
/// one is over with it: a kept one stays in the history, where its actions
/// still work, and is reported when it leaves (`persistence` in the spec).
pub fn toast_closed(id: u32, reason: CloseReason) {
    let transient = transient_ids().remove(&id).is_some();
    if transient {
        notify_closed(id, reason);
    }
}

/// A transient notification whose toast will never be shown is over: without
/// this its id stayed for ever. Does nothing for a persistent one, which is
/// still in the history.
pub fn expire_transient(id: u32) {
    let removed = transient_ids().remove(&id).is_some();
    if removed {
        notify_closed(id, CloseReason::Expired);
    }
}

/// R3.7: a transient id lives only while its toast is on screen.
#[cfg(test)]
pub(crate) fn is_transient(id: u32) -> bool {
    transient_ids().contains_key(&id)
}

/// R3.7: everybody who closes a notification reports it here; the D-Bus
/// server installs the hook that emits `NotificationClosed(id, reason)`.
type CloseHook = std::sync::Arc<dyn Fn(u32, CloseReason) + Send + Sync>;

static CLOSE_HOOK: Mutex<Option<CloseHook>> = Mutex::new(None);

pub fn set_close_hook(hook: impl Fn(u32, CloseReason) + Send + Sync + 'static) {
    *CLOSE_HOOK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(std::sync::Arc::new(hook));
}

fn notify_closed(id: u32, reason: CloseReason) {
    let hook = CLOSE_HOOK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    if let Some(hook) = hook {
        hook(id, reason);
    }
}

/// Whether the entry with `id` belongs to `sender` (or exists at all for an
/// internal caller); the D-Bus server needs this to decide whether to echo a
/// `NotificationClosed` signal and to dismiss the toast.
pub fn notification_owned_by(id: u32, sender: Option<&str>) -> bool {
    let in_history = {
        let state = lock_state();
        owns(&state.entries, id, sender) || owns_dismissed(&state, id, sender)
    };
    // A transient one has no history row, and its sender may close it too.
    in_history || transient_owned_by(id, sender)
}

/// Whether the transient notification `id` exists and belongs to `sender`.
fn transient_owned_by(id: u32, sender: Option<&str>) -> bool {
    transient_ids()
        .get(&id)
        .is_some_and(|owner| sender.is_none() || owner.as_deref() == sender)
}

/// Close without an undo.
#[cfg(test)]
fn close_notification(id: u32) {
    close_notification_reason(id, None, CloseReason::Dismissed);
}

/// [`close_notification`] that refuses to close another sender's notification.
pub fn close_notification_from(id: u32, sender: Option<&str>) {
    close_notification_reason(id, sender, CloseReason::ClosedByCall);
}

/// Close `id` when `sender` owns it; reports whether a row was removed. The
/// caller emits `NotificationClosed(id, reason)` for a `true` answer.
pub fn close_notification_reason(id: u32, sender: Option<&str>, reason: CloseReason) -> bool {
    let mut state = lock_state();
    if !owns(&state.entries, id, sender) {
        // Its client takes back one the user just dismissed: no undo for it.
        if owns_dismissed(&state, id, sender) {
            if let Some(batch) = state.dismissed.as_mut() {
                batch.entries.retain(|entry| entry.id != id);
            }
            drop(state);
            notify_closed(id, reason);
            return true;
        }
        // The close hook runs without the state lock: it emits a D-Bus
        // signal and may read the history itself.
        drop(state);
        let removed = {
            let mut transients = transient_ids();
            let owned = transients
                .get(&id)
                .is_some_and(|owner| sender.is_none() || owner.as_deref() == sender);
            owned && transients.remove(&id).is_some()
        };
        if removed {
            notify_closed(id, reason);
        }
        return removed;
    }
    state.entries.retain(|entry| entry.id != id);
    drop(state);
    bump();
    delete_saved(id);
    notify_closed(id, reason);
    true
}

fn delete_saved(id: u32) {
    if let Some(dir) = persisted_dir()
        && let Err(error) = crate::services::storage::notification_delete_in_background(&dir, id)
    {
        log::warn!("could not delete the saved notification: {error}");
    }
}

/// What a dismissal that can be undone took out of the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dismissal {
    /// Names this batch to [`restore_dismissed`] and [`commit_dismissal`].
    pub token: u64,
    pub ids: Vec<u32>,
}

/// Take `id` out of the history (and off the disk) but keep it for an undo.
/// The caller ends the wait with [`commit_dismissal`].
pub fn dismiss_for_undo(id: u32) -> Option<Dismissal> {
    let entry = {
        let mut state = lock_state();
        let position = state.entries.iter().position(|entry| entry.id == id)?;
        state.entries.remove(position)
    };
    let dismissal = hold_for_undo(vec![entry]);
    delete_saved(id);
    bump();
    Some(dismissal)
}

/// [`dismiss_for_undo`] for the whole history; `None` when it is empty.
/// Notifications arriving afterwards are not part of the batch.
pub fn clear_for_undo() -> Option<Dismissal> {
    let entries = std::mem::take(&mut lock_state().entries);
    if entries.is_empty() {
        return None;
    }
    let dismissal = hold_for_undo(entries);
    clear_saved();
    bump();
    Some(dismissal)
}

/// Make `entries` the batch an undo brings back. There is one undo, so an
/// earlier batch is over now.
fn hold_for_undo(entries: Vec<StoredNotification>) -> Dismissal {
    commit_pending();
    let ids = entries.iter().map(|entry| entry.id).collect();
    let mut state = lock_state();
    state.last_token += 1;
    let token = state.last_token;
    state.dismissed = Some(DismissedBatch { token, entries });
    Dismissal { token, ids }
}

/// The undo of batch `token` ran out: tell the clients, once. Does nothing
/// for a batch that was restored or already ended.
pub fn commit_dismissal(token: u64) {
    let batch = lock_state().dismissed.take_if(|batch| batch.token == token);
    close_batch(batch);
}

fn commit_pending() {
    let batch = lock_state().dismissed.take();
    close_batch(batch);
}

fn close_batch(batch: Option<DismissedBatch>) {
    for entry in batch.into_iter().flat_map(|batch| batch.entries) {
        notify_closed(entry.id, CloseReason::Dismissed);
    }
}

/// Undo batch `token`: the same entries, ids and actions go back into the
/// history and onto the disk. Returns how many came back.
pub fn restore_dismissed(token: u64) -> usize {
    let mut state = lock_state();
    let Some(batch) = state.dismissed.take_if(|batch| batch.token == token) else {
        return 0;
    };
    let mut ids: Vec<u32> = batch.entries.iter().map(|entry| entry.id).collect();
    state.entries.extend(batch.entries);
    state
        .entries
        .sort_by_key(|entry| std::cmp::Reverse((entry.received_at, entry.id)));
    // What arrived in the meantime counts against the limit too.
    let evicted = evict_overflow(&mut state.entries);
    ids.retain(|id| !evicted.contains(id));
    let restored: Vec<StoredNotification> = state
        .entries
        .iter()
        .filter(|entry| ids.contains(&entry.id))
        .cloned()
        .collect();
    drop(state);
    bump();
    for entry in &restored {
        save(entry);
    }
    for id in evicted {
        delete_saved(id);
        notify_closed(id, CloseReason::Expired);
    }
    restored.len()
}

fn clear_saved() {
    if let Some(dir) = persisted_dir()
        && let Err(error) = crate::services::storage::notifications_clear_in_background(&dir)
    {
        log::warn!("could not clear the saved notifications: {error}");
    }
}

type UndoOffer = std::sync::Arc<dyn Fn(Dismissal) + Send + Sync>;

static UNDO_OFFER: Mutex<Option<UndoOffer>> = Mutex::new(None);

/// The palette registers how it offers to undo a clearing it did not start.
pub fn set_undo_offer(offer: impl Fn(Dismissal) + Send + Sync + 'static) {
    *UNDO_OFFER.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::sync::Arc::new(offer));
}

/// The "Clear all notifications" command: with an undo where there is a
/// palette to offer it, at once otherwise.
pub fn clear_by_command() {
    let offer = UNDO_OFFER.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let Some(offer) = offer else {
        clear_notifications();
        return;
    };
    if let Some(dismissal) = clear_for_undo() {
        offer(dismissal);
    }
}

/// Clear at once, with no undo.
pub fn clear_notifications() {
    commit_pending();
    let mut closed: Vec<u32> = {
        let mut state = lock_state();
        let ids = state.entries.iter().map(|entry| entry.id).collect();
        state.entries.clear();
        ids
    };
    closed.extend(transient_ids().drain().map(|(id, _)| id));
    bump();
    clear_saved();
    for id in closed {
        notify_closed(id, CloseReason::Dismissed);
    }
}

/// Flip Do-Not-Disturb; returns the new state.
pub fn toggle_dnd() -> bool {
    let dnd = {
        let mut state = lock_state();
        state.dnd = !state.dnd;
        state.dnd
    };
    persist_dnd(dnd);
    bump();
    dnd
}

/// Check whether Do-Not-Disturb is currently enabled.
pub fn is_dnd_enabled() -> bool {
    lock_state().dnd
}

/// Marks the D-Bus server as active so the UI reports a working backend.
pub fn mark_server_active() {
    lock_state().running = true;
}

/// Marks the D-Bus server as inactive (e.g. `org.freedesktop.Notifications`
/// was lost to another daemon) so the UI stops reporting a working backend.
pub fn mark_server_inactive() {
    lock_state().running = false;
}

/// Nix wraps programs as `.NAME-wrapped`, and `/proc/<pid>/comm` cuts that
/// to 15 bytes (`.zeshicast-gtk-`). Recover `NAME` for the message.
fn unwrap_nix_wrapper_name(comm: &str) -> String {
    let Some(rest) = comm.strip_prefix('.') else {
        return comm.to_string();
    };
    const SUFFIX: &str = "-wrapped";
    for cut in (1..=SUFFIX.len()).rev() {
        if let Some(name) = rest.strip_suffix(&SUFFIX[..cut]) {
            return name.to_string();
        }
    }
    rest.to_string()
}

/// What to tell the user when another process holds
/// `org.freedesktop.Notifications` (Q3.2): which one, and the two ways out.
/// `owner` is that process's `/proc/<pid>/comm`; anything but printable
/// characters is dropped so a hostile name cannot garble the message.
pub fn name_conflict_message(owner: Option<&str>) -> String {
    let owner: Option<String> = owner
        .map(|name| {
            name.chars()
                .filter(|c| !c.is_control())
                .take(32)
                .collect::<String>()
        })
        .map(|name| unwrap_nix_wrapper_name(name.trim()))
        .filter(|name| !name.is_empty());
    match owner {
        Some(owner) => format!(
            "{owner} already handles notifications, so zeshicast's history and \
             Do not disturb are off. Stop {owner}, or turn off Notification \
             features in Preferences → Extensions."
        ),
        None => "Another notification daemon is running, so zeshicast's history and \
                 Do not disturb are off. Stop it, or turn off Notification features \
                 in Preferences → Extensions."
            .to_string(),
    }
}

pub fn notification_snapshot() -> NotificationSnapshot {
    let state = lock_state();
    if !state.running {
        return NotificationSnapshot::default();
    }
    NotificationSnapshot {
        backend: Some("zeshicast".to_string()),
        count: Some(state.entries.len() as u32),
        dnd: Some(state.dnd),
        history: state
            .entries
            .iter()
            .map(|entry| NotificationEntrySnapshot {
                id: Some(entry.id),
                app_name: non_empty_string(&entry.app_name),
                summary: entry.summary.clone(),
                body: non_empty_string(&entry.body),
                timestamp: Some(format_notif_time(entry.received_at)),
                received_at: Some(entry.received_at),
                critical: entry.critical,
            })
            .collect(),
    }
}

fn format_notif_time(unix_secs: u64) -> String {
    let diff = now_secs().saturating_sub(unix_secs);
    notif_age_text(diff)
}

/// "now", "5 min ago", "1 h ago", "2 d ago".
fn notif_age_text(age_secs: u64) -> String {
    if age_secs < 60 {
        "now".to_string()
    } else if age_secs < 3600 {
        format!("{} min ago", age_secs / 60)
    } else if age_secs < 86400 {
        format!("{} h ago", age_secs / 3600)
    } else {
        format!("{} d ago", age_secs / 86400)
    }
}

fn non_empty_string(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_age_reads_as_words() {
        assert_eq!(notif_age_text(5), "now");
        assert_eq!(notif_age_text(5 * 60 + 3), "5 min ago");
        assert_eq!(notif_age_text(3600), "1 h ago");
        assert_eq!(notif_age_text(2 * 86400), "2 d ago");
    }

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn history_survives_a_restart_without_private_bodies() {
        let _guard = isolated();
        let dir = tempfile::tempdir().unwrap();
        enable_persistence(dir.path(), true);
        push_notification("Telegram", "Alex", "see you at 6", 0);
        set_keep_bodies(false);
        let private = push_notification("Bank", "Code", "482913", 0);
        set_keep_bodies(true);
        let closed = push_notification("Noise", "gone", "", 0);
        close_notification(closed);

        // A restart: the in-memory store is empty, the database is not.
        {
            let mut state = lock_state();
            state.entries.clear();
            state.next_id = 1;
            state.running = true;
        }
        *persistence() = None;
        enable_persistence(dir.path(), true);
        let history = notification_snapshot().history;
        let summaries: Vec<_> = history.iter().map(|entry| entry.summary.as_str()).collect();
        assert_eq!(summaries, vec!["Code", "Alex"]);
        assert_eq!(history[0].body, None, "private mode did not save the body");
        assert_eq!(history[1].body.as_deref(), Some("see you at 6"));
        assert!(
            push_notification("New", "x", "", 0) > private,
            "ids continue after the restored ones"
        );

        clear_notifications();
        assert!(
            crate::services::storage::notifications_load(dir.path(), 10)
                .unwrap()
                .is_empty()
        );
        *persistence() = None;
    }

    /// Notification state is process-global, so tests that observe counts or
    /// history must serialize and start from a clean store.
    fn isolated() -> std::sync::MutexGuard<'static, ()> {
        let guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut state = lock_state();
        state.entries.clear();
        state.dismissed = None;
        state.next_id = 1;
        state.running = false;
        drop(state);
        transient_ids().clear();
        guard
    }

    #[test]
    fn notify_with_huge_body_is_capped() {
        let _guard = isolated();
        mark_server_active();
        let app_name = "n".repeat(MAX_APP_NAME_BYTES + 10);
        let summary = "s".repeat(MAX_SUMMARY_BYTES + 10);
        let body = "b".repeat(MAX_BODY_BYTES + 10);

        push_notification(&app_name, &summary, &body, 0);
        let snapshot = notification_snapshot();
        let entry = &snapshot.history[0];

        assert_eq!(
            entry.app_name.as_deref().map(str::len),
            Some(MAX_APP_NAME_BYTES)
        );
        assert_eq!(entry.summary.len(), MAX_SUMMARY_BYTES);
        assert_eq!(
            entry.body.as_deref().map(str::len),
            Some(MAX_BODY_BYTES),
            "an untrusted client must not store unbounded text (M-14)"
        );
    }

    #[test]
    fn truncation_never_splits_a_utf8_character() {
        let _guard = isolated();
        mark_server_active();
        // Every 'ё' is two bytes, so the byte cap lands inside a character.
        let summary = "ё".repeat(MAX_SUMMARY_BYTES);
        let body = "🙂".repeat(MAX_BODY_BYTES);

        push_notification("app", &summary, &body, 0);
        let snapshot = notification_snapshot();
        let entry = &snapshot.history[0];

        assert!(entry.summary.len() <= MAX_SUMMARY_BYTES);
        assert!(entry.summary.chars().all(|c| c == 'ё'), "split character");
        let body = entry.body.as_deref().unwrap_or_default();
        assert!(body.len() <= MAX_BODY_BYTES);
        assert!(body.chars().all(|c| c == '🙂'), "split character");
    }

    #[test]
    fn store_records_newest_first_and_closes() {
        let _guard = isolated();
        mark_server_active();
        let _first = push_notification("Mail", "New message", "Project update", 0);
        let second = push_notification("Chat", "Hi there", "", 0);

        let snapshot = notification_snapshot();
        assert_eq!(snapshot.backend.as_deref(), Some("zeshicast"));
        assert_eq!(snapshot.count, Some(2));
        assert_eq!(snapshot.history[0].summary, "Hi there");
        assert_eq!(snapshot.history[0].body, None);
        assert_eq!(snapshot.history[1].app_name.as_deref(), Some("Mail"));

        close_notification(second);
        let snapshot = notification_snapshot();
        assert_eq!(snapshot.count, Some(1));
        assert_eq!(snapshot.history[0].summary, "New message");
    }

    #[test]
    fn replaces_id_updates_in_place() {
        let _guard = isolated();
        let id = push_notification("App", "First", "", 0);
        let same = push_notification("App", "Second", "", id);
        assert_eq!(id, same);
        mark_server_active();
        assert_eq!(notification_snapshot().count, Some(1));
        assert_eq!(notification_snapshot().history[0].summary, "Second");
    }

    #[test]
    fn name_conflict_message_names_the_owner_and_both_ways_out() {
        let message = name_conflict_message(Some("mako\n"));
        assert!(
            message.starts_with("mako already handles notifications"),
            "{message}"
        );
        assert!(message.contains("Stop mako"));
        assert!(message.contains("Preferences"));

        let unknown = name_conflict_message(None);
        assert!(unknown.starts_with("Another notification daemon"));
        assert_eq!(name_conflict_message(Some("  ")), unknown);

        // NixOS wrappers, whole and cut to the 15-byte comm limit.
        assert!(name_conflict_message(Some(".mako-wrapped")).starts_with("mako already"));
        assert!(
            name_conflict_message(Some(".zeshicast-gtk-")).starts_with("zeshicast-gtk already")
        );
        assert!(name_conflict_message(Some(".swaync-wrappe")).starts_with("swaync already"));

        let hostile = name_conflict_message(Some("evil\u{1b}[2J\u{7}"));
        assert!(!hostile.chars().any(char::is_control), "{hostile:?}");
    }

    #[test]
    fn mark_server_inactive_clears_backend_indicator() {
        let _guard = isolated();
        mark_server_active();
        push_notification("Mail", "New message", "Project update", 0);
        assert_eq!(
            notification_snapshot().backend.as_deref(),
            Some("zeshicast")
        );

        mark_server_inactive();

        let snapshot = notification_snapshot();
        assert_eq!(snapshot, NotificationSnapshot::default());
        assert!(!snapshot.is_available());
    }

    #[test]
    fn dnd_toggles() {
        let _guard = isolated();
        let initial = is_dnd_enabled();
        let toggled = toggle_dnd();
        assert_eq!(toggled, !initial);
        assert_eq!(is_dnd_enabled(), toggled);
        let restored = toggle_dnd();
        assert_eq!(restored, initial);
        assert_eq!(is_dnd_enabled(), initial);
    }

    /// N-6: extension failures and HTTP errors are reported from worker threads.
    /// With a thread-local store the push landed on the worker's own state and
    /// the main thread never saw it.
    #[test]
    fn a_worker_thread_push_is_visible_from_another_thread() {
        let _guard = isolated();
        mark_server_active();

        std::thread::spawn(|| push_notification("Worker", "from a thread", "body", 0))
            .join()
            .expect("worker thread");

        let snapshot = notification_snapshot();
        assert_eq!(snapshot.count, Some(1));
        assert_eq!(snapshot.history[0].summary, "from a thread");
    }

    #[test]
    fn an_unknown_replaces_id_gets_a_fresh_id() {
        let _guard = isolated();
        mark_server_active();

        let id = push_notification_internal("App", "first", "", 9999);

        assert_ne!(id, 9999, "a dead id must not be resurrected");
        assert_eq!(notification_snapshot().history[0].id, Some(id));
    }

    fn push_notification_internal(
        app_name: &str,
        summary: &str,
        body: &str,
        replaces_id: u32,
    ) -> u32 {
        push_notification(app_name, summary, body, replaces_id)
    }

    #[test]
    fn a_transient_notification_is_shown_but_not_remembered() {
        let _guard = isolated();
        mark_server_active();
        let request = NotificationRequest {
            app_name: "Ping".to_string(),
            summary: "transient".to_string(),
            body: String::new(),
            replaces_id: 0,
            critical: false,
            transient: true,
            resident: false,
            expire_timeout: 0,
            actions: Vec::new(),
        };

        let id = push_request_from(request, Some(":1.7"));

        assert!(is_transient(id));
        assert_eq!(notification_snapshot().history.len(), 0);
        // The D-Bus CloseNotification handler asks this first: the sender
        // owns its transient one, another client does not.
        assert!(notification_owned_by(id, Some(":1.7")));
        assert!(!notification_owned_by(id, Some(":1.8")));
        // It still owns its id: only its sender may close it.
        assert!(!close_notification_reason(
            id,
            Some(":1.8"),
            CloseReason::ClosedByCall
        ));
        assert!(close_notification_reason(
            id,
            Some(":1.7"),
            CloseReason::ClosedByCall
        ));
        assert!(!is_transient(id));
        assert!(!notification_owned_by(id, Some(":1.7")));
    }

    #[test]
    fn a_critical_notification_keeps_its_marker_in_history() {
        let _guard = isolated();
        mark_server_active();
        let request = NotificationRequest {
            app_name: "Alert".to_string(),
            summary: "Now".to_string(),
            body: "body".to_string(),
            replaces_id: 0,
            critical: true,
            transient: false,
            resident: false,
            expire_timeout: 0,
            actions: Vec::new(),
        };

        push_request_from(request, Some(":1.9"));

        let history = notification_snapshot().history;
        assert_eq!(history.len(), 1);
        assert!(history[0].critical);
    }

    #[test]
    fn closing_an_unknown_id_reports_no_close() {
        let _guard = isolated();
        mark_server_active();
        let closed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&closed);
        set_close_hook(move |id, reason| {
            log.lock().unwrap().push((id, reason));
        });

        let id = push_notification_from("App", "kept", "", 0, Some(":1.1"));
        assert!(!close_notification_reason(
            9999,
            None,
            CloseReason::ClosedByCall
        ));
        assert!(!close_notification_reason(
            9999,
            Some(":1.1"),
            CloseReason::ClosedByCall
        ));
        assert!(closed.lock().unwrap().is_empty());

        assert!(close_notification_reason(
            id,
            Some(":1.1"),
            CloseReason::ClosedByCall
        ));
        assert_eq!(
            *closed.lock().unwrap(),
            vec![(id, CloseReason::ClosedByCall)]
        );
        assert_eq!(CloseReason::Expired.wire(), 1);
        assert_eq!(CloseReason::Dismissed.wire(), 2);
        assert_eq!(CloseReason::ClosedByCall.wire(), 3);
    }

    #[test]
    fn another_sender_cannot_replace_or_close_a_notification() {
        let _guard = isolated();
        mark_server_active();

        let first = push_notification_from("A", "one", "", 0, Some(":1.1"));
        // A different client asking to replace that id gets a new notification
        // instead of overwriting someone else's (ownership check).
        let second = push_notification_from("B", "two", "", first, Some(":1.2"));
        assert_ne!(first, second);
        assert_eq!(notification_snapshot().count, Some(2));

        // And it cannot close the other client's notification either.
        close_notification_from(first, Some(":1.2"));
        assert_eq!(notification_snapshot().count, Some(2));
        // The owner still can.
        close_notification_from(second, Some(":1.2"));
        assert_eq!(notification_snapshot().count, Some(1));
    }

    #[test]
    fn actions_are_paired_and_a_dangling_key_is_dropped() {
        let wire: Vec<String> = ["default", "Open", "reply", "Reply", "orphan"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            parse_actions(&wire),
            vec![
                ("default".to_string(), "Open".to_string()),
                ("reply".to_string(), "Reply".to_string())
            ]
        );
        assert!(parse_actions(&[]).is_empty());
    }

    fn request_with_actions(actions: &[&str]) -> NotificationRequest {
        NotificationRequest {
            app_name: "Mail".to_string(),
            summary: "new".to_string(),
            actions: actions.iter().map(|a| a.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn the_default_action_is_detected_and_invoked() {
        let _guard = isolated();
        mark_server_active();
        let with = push_request_from(
            request_with_actions(&["default", "Open", "x", "Other"]),
            Some(":1.5"),
        );
        let without = push_request_from(request_with_actions(&["x", "Other"]), Some(":1.5"));
        assert!(notification_has_default_action(with));
        assert!(!notification_has_default_action(without));

        type Call = (u32, String, Option<String>);
        let calls: std::sync::Arc<Mutex<Vec<Call>>> = Default::default();
        let sink = calls.clone();
        set_action_hook(move |id, key, sender| {
            sink.lock()
                .unwrap()
                .push((id, key.to_string(), sender.map(str::to_string)));
        });
        assert!(invoke_default_action(with));
        assert!(!invoke_default_action(without));
        assert!(!invoke_default_action(9999));
        assert_eq!(
            *calls.lock().unwrap(),
            vec![(with, "default".to_string(), Some(":1.5".to_string()))]
        );
        // The invoked one is over, the other one stays.
        let history = notification_snapshot().history;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, Some(without));
    }

    /// Records what `NotificationClosed` would have said. The hook is global,
    /// so only the ids the test asks about are read back.
    fn record_closes() -> std::sync::Arc<Mutex<Vec<(u32, CloseReason)>>> {
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&seen);
        set_close_hook(move |id, reason| sink.lock().unwrap().push((id, reason)));
        seen
    }

    fn transient_request(summary: &str, replaces_id: u32) -> NotificationRequest {
        NotificationRequest {
            summary: summary.to_string(),
            replaces_id,
            transient: true,
            ..Default::default()
        }
    }

    #[test]
    fn actions_are_capped_in_count_and_length() {
        let long_key = "k".repeat(MAX_ACTION_KEY_BYTES + 1);
        let mut wire = vec![
            long_key.clone(),
            "dropped".to_string(),
            "open".to_string(),
            "l".repeat(MAX_ACTION_LABEL_BYTES + 10),
        ];
        for n in 0..MAX_ACTIONS * 2 {
            wire.extend([format!("a{n}"), "label".to_string()]);
        }
        wire.extend([DEFAULT_ACTION_KEY.to_string(), "Open".to_string()]);
        let mut request = NotificationRequest {
            body: "b".repeat(MAX_BODY_BYTES + 1),
            actions: wire,
            ..Default::default()
        };
        request.cap();

        assert_eq!(request.body.len(), MAX_BODY_BYTES);
        let pairs = parse_actions(&request.actions);
        assert_eq!(request.actions.len(), pairs.len() * 2, "pairs stay pairs");
        assert_eq!(pairs.len(), MAX_ACTIONS);
        assert_eq!(pairs[0].0, "open", "an oversized key is dropped, not cut");
        assert_eq!(pairs[0].1.len(), MAX_ACTION_LABEL_BYTES);
        assert!(pairs.iter().all(|(key, _)| key != &long_key));
        assert!(has_default_action(&pairs), "the default action survives");
    }

    #[test]
    fn a_transient_that_is_never_shown_is_closed_once() {
        let _guard = isolated();
        let seen = record_closes();
        let id = push_request_from(transient_request("hidden", 0), None);
        expire_transient(id);
        expire_transient(id);
        toast_closed(id, CloseReason::Dismissed);
        assert!(!is_transient(id));
        assert_eq!(*seen.lock().unwrap(), [(id, CloseReason::Expired)]);
    }

    #[test]
    fn replacing_across_transient_and_persistent_leaves_nothing_behind() {
        let _guard = isolated();
        mark_server_active();
        let dir = tempfile::tempdir().unwrap();
        enable_persistence(dir.path(), true);

        let id = push_notification("App", "kept", "", 0);
        assert_eq!(push_request_from(transient_request("gone", id), None), id);
        assert!(is_transient(id));
        assert!(notification_snapshot().history.is_empty());
        assert!(
            crate::services::storage::notifications_load(dir.path(), 10)
                .unwrap()
                .is_empty(),
            "the replaced row would come back after a restart"
        );

        assert_eq!(push_notification("App", "kept again", "", id), id);
        assert!(!is_transient(id), "no longer transient");
        *persistence() = None;
    }

    #[test]
    fn clearing_reports_the_transient_ones_too() {
        let _guard = isolated();
        let seen = record_closes();
        let stored = push_notification("App", "kept", "", 0);
        let passing = push_request_from(transient_request("passing", 0), None);
        clear_notifications();
        // The toasts closing afterwards say nothing more.
        toast_closed(stored, CloseReason::Expired);
        toast_closed(passing, CloseReason::Expired);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(seen.contains(&(stored, CloseReason::Dismissed)));
        assert!(seen.contains(&(passing, CloseReason::Dismissed)));
    }

    #[test]
    fn a_toast_closing_does_not_close_what_stays_in_the_history() {
        let _guard = isolated();
        mark_server_active();
        let seen = record_closes();
        let id = push_request_from(request_with_actions(&["default", "Open"]), Some(":1.5"));
        toast_closed(id, CloseReason::Expired);
        toast_closed(id, CloseReason::Dismissed);
        assert!(seen.lock().unwrap().is_empty());

        // The action still reaches its client from the history.
        let calls: std::sync::Arc<Mutex<Vec<u32>>> = Default::default();
        let sink = calls.clone();
        set_action_hook(move |id, _, _| sink.lock().unwrap().push(id));
        assert!(invoke_default_action(id));
        assert_eq!(*calls.lock().unwrap(), [id]);
        assert!(!invoke_default_action(id), "it ended the notification");
        close_notification(id);
        assert_eq!(*seen.lock().unwrap(), [(id, CloseReason::Dismissed)]);
    }

    #[test]
    fn a_resident_notification_outlives_its_action() {
        let _guard = isolated();
        mark_server_active();
        let seen = record_closes();
        set_action_hook(|_, _, _| {});
        let mut request = request_with_actions(&["default", "Next track"]);
        request.resident = true;
        let id = push_request_from(request, Some(":1.5"));
        assert!(invoke_default_action(id));
        assert!(invoke_default_action(id));
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_dismissal_is_reported_only_when_the_undo_runs_out() {
        let _guard = isolated();
        mark_server_active();
        let seen = record_closes();
        let id = push_request_from(request_with_actions(&["default", "Open"]), Some(":1.5"));

        let dismissal = dismiss_for_undo(id).unwrap();
        assert!(notification_snapshot().history.is_empty());
        assert!(seen.lock().unwrap().is_empty());
        assert_eq!(restore_dismissed(dismissal.token), 1);
        assert_eq!(notification_snapshot().history[0].id, Some(id));
        assert!(notification_has_default_action(id), "the same entry");
        commit_dismissal(dismissal.token);
        assert!(seen.lock().unwrap().is_empty(), "restored: nothing closed");

        let dismissal = dismiss_for_undo(id).unwrap();
        commit_dismissal(dismissal.token);
        commit_dismissal(dismissal.token);
        assert_eq!(restore_dismissed(dismissal.token), 0);
        assert_eq!(*seen.lock().unwrap(), [(id, CloseReason::Dismissed)]);
    }

    #[test]
    fn a_later_dismissal_ends_the_earlier_one() {
        let _guard = isolated();
        let seen = record_closes();
        let first = push_notification("App", "one", "", 0);
        let second = push_notification("App", "two", "", 0);
        let earlier = dismiss_for_undo(first).unwrap();
        let later = dismiss_for_undo(second).unwrap();
        assert_eq!(*seen.lock().unwrap(), [(first, CloseReason::Dismissed)]);
        assert_eq!(restore_dismissed(earlier.token), 0);
        assert_eq!(restore_dismissed(later.token), 1);
    }

    #[test]
    fn an_undone_clear_keeps_what_arrived_in_the_meantime() {
        let _guard = isolated();
        mark_server_active();
        let dir = tempfile::tempdir().unwrap();
        enable_persistence(dir.path(), false);
        let private = push_notification("Bank", "Code", "482913", 0);
        set_keep_bodies(true);
        let kept = push_notification("Chat", "Alex", "hi", 0);
        let on_disk = || crate::services::storage::notifications_load(dir.path(), 10).unwrap();

        let dismissal = clear_for_undo().unwrap();
        assert_eq!(dismissal.ids, [kept, private]);
        assert!(on_disk().is_empty(), "a restart must not bring them back");
        let newer = push_notification("Mail", "new", "", 0);

        assert_eq!(restore_dismissed(dismissal.token), 2);
        let ids: Vec<_> = notification_snapshot()
            .history
            .iter()
            .map(|entry| entry.id.unwrap())
            .collect();
        assert_eq!(ids, [newer, kept, private]);
        let rows = on_disk();
        assert_eq!(rows.len(), 3);
        assert!(
            rows.iter()
                .any(|row| row.id == private && row.body.is_none()),
            "a private body stays off the disk"
        );

        let dismissal = clear_for_undo().unwrap();
        commit_dismissal(dismissal.token);
        assert!(on_disk().is_empty());
        assert!(clear_for_undo().is_none(), "nothing to clear");
        *persistence() = None;
    }

    #[test]
    fn the_client_can_replace_or_close_a_dismissed_one() {
        let _guard = isolated();
        mark_server_active();
        let seen = record_closes();
        let replaced = push_notification_from("A", "one", "", 0, Some(":1.1"));
        let closed = push_notification_from("A", "two", "", 0, Some(":1.1"));
        let dismissal = clear_for_undo().unwrap();

        assert_eq!(
            push_notification_from("A", "one, again", "", replaced, Some(":1.1")),
            replaced
        );
        assert!(!notification_owned_by(closed, Some(":1.2")));
        assert!(notification_owned_by(closed, Some(":1.1")));
        close_notification_from(closed, Some(":1.1"));

        assert_eq!(restore_dismissed(dismissal.token), 0);
        assert_eq!(notification_snapshot().history.len(), 1);
        assert_eq!(*seen.lock().unwrap(), [(closed, CloseReason::ClosedByCall)]);
    }

    #[test]
    fn what_falls_off_the_history_is_reported() {
        let _guard = isolated();
        let seen = record_closes();
        let oldest = push_notification("App", "oldest", "", 0);
        for n in 0..MAX_HISTORY {
            push_notification("App", &n.to_string(), "", 0);
        }
        assert_eq!(*seen.lock().unwrap(), [(oldest, CloseReason::Expired)]);

        // A full history again while the undo waits: the overflow goes.
        seen.lock().unwrap().clear();
        let dismissal = clear_for_undo().unwrap();
        push_notification("App", "new", "", 0);
        assert_eq!(restore_dismissed(dismissal.token), MAX_HISTORY - 1);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_command_offers_an_undo_when_there_is_a_palette() {
        let _guard = isolated();
        let seen = record_closes();
        push_notification("App", "one", "", 0);
        let offered: std::sync::Arc<Mutex<Vec<u64>>> = Default::default();
        let sink = offered.clone();
        set_undo_offer(move |dismissal| sink.lock().unwrap().push(dismissal.token));
        clear_by_command();
        clear_by_command();
        *UNDO_OFFER.lock().unwrap() = None;
        let tokens = offered.lock().unwrap().clone();
        assert_eq!(tokens.len(), 1, "an empty history has nothing to undo");
        assert!(seen.lock().unwrap().is_empty());
        assert_eq!(restore_dismissed(tokens[0]), 1);

        clear_by_command();
        assert_eq!(seen.lock().unwrap().len(), 1, "no palette: closed at once");
    }

    #[test]
    fn clearing_at_once_ends_a_waiting_dismissal() {
        let _guard = isolated();
        let seen = record_closes();
        let first = push_notification("App", "one", "", 0);
        let dismissal = dismiss_for_undo(first).unwrap();
        clear_notifications();
        assert_eq!(restore_dismissed(dismissal.token), 0);
        assert_eq!(*seen.lock().unwrap(), [(first, CloseReason::Dismissed)]);
    }
}
