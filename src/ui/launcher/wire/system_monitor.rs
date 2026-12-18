//! The process list: the Kill button and the per-row kill buttons.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let system_monitor_view = &ctx.views.system_monitor_view;
    {
        let window = ctx.window.clone();
        let system_monitor_view = system_monitor_view.clone();
        system_monitor_view.kill.clone().connect_clicked(move |_| {
            terminate_selected_system_process_or_confirm(&window, &system_monitor_view, || {});
        });
    }

    {
        // Per-row kill buttons need the same confirmation panel, given a PID.
        let window = ctx.window.clone();
        let displayed = Rc::clone(&system_monitor_view.displayed_processes);
        let on_kill_row: Rc<dyn Fn(u32)> = Rc::new(move |pid| {
            let process = displayed
                .borrow()
                .iter()
                .find(|process| process.pid == pid)
                .cloned();
            if let Some(process) = process {
                confirm_and_kill_process(&window, process, || {});
            }
        });
        *system_monitor_view.on_kill_row.borrow_mut() = Some(on_kill_row);
    }
}
