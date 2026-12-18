//! Signal wiring, one module per part of the palette (R8.6). Each module's
//! `wire` takes the shared [`LauncherContext`] and connects that part's
//! handlers; [`connect`] runs them in order once the widgets exist.

use super::*;

pub(super) mod action_bar;
mod action_panel;
mod ai_chat;
mod audio;
mod clipboard;
mod dashboard;
mod extensions;
mod live;
mod network;
mod notifications;
mod preferences;
mod search;
mod snippets;
mod system_monitor;

/// Connect every handler of the palette. The order matters where two
/// handlers share a signal: the chrome follows a view change before the live
/// data repaints it.
pub(super) fn connect(ctx: &LauncherContext, action_bar_buttons: &action_bar::ActionBarButtons) {
    action_bar::wire(ctx, action_bar_buttons);
    let enter_gate = search::enter_gate(ctx);
    search::wire_chrome(ctx);
    search::wire(ctx, &enter_gate);
    search::wire_keys(ctx, &enter_gate);
    ai_chat::wire(ctx);
    // Media buttons (previous / play-pause / next) are wired to MPRIS over
    // D-Bus inside `media_view`; no duplicate playerctl handlers here.
    live::wire(ctx);
    dashboard::wire(ctx);
    network::wire(ctx);
    system_monitor::wire(ctx);
    audio::wire(ctx);
    notifications::wire(ctx);
    action_panel::wire(ctx);
    clipboard::wire(ctx);
    snippets::wire(ctx);
    extensions::wire(ctx);
    preferences::wire(ctx);
}
