//! Keep the process alive for a main-loop future (M2).
//!
//! Without a daemon the palette is the whole app: once its window closes,
//! GApplication's use count drops to zero and the main loop ends, taking any
//! future still waiting on D-Bus with it (a media key press would be lost
//! before the player got the call). Holding the application until the
//! future finishes keeps the loop running exactly that long.

use std::future::Future;

use gio::prelude::*;

/// Spawn `future` on the thread-default main context, holding `app` (when
/// there is one) until it completes. Must run on the thread that owns the
/// context, like [`glib::spawn_future_local`].
pub(crate) fn spawn_held(
    app: Option<gio::Application>,
    future: impl Future<Output = ()> + 'static,
) {
    let hold = app.map(|app| app.hold());
    glib::spawn_future_local(async move {
        future.await;
        drop(hold);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    /// Runs an application (no id, so no D-Bus) whose activation spawns a
    /// future that finishes only after the activation returned; with no
    /// window, the app quits as soon as nothing holds it.
    fn run_app_with(held: bool) -> bool {
        let app = gio::Application::new(None, gio::ApplicationFlags::NON_UNIQUE);
        let done = Rc::new(Cell::new(false));
        {
            let done = Rc::clone(&done);
            app.connect_activate(move |app| {
                let done = Rc::clone(&done);
                let task = async move {
                    glib::timeout_future(Duration::from_millis(30)).await;
                    done.set(true);
                };
                if held {
                    spawn_held(Some(app.clone()), task);
                } else {
                    glib::spawn_future_local(task);
                }
            });
        }
        app.run_with_args::<&str>(&[]);
        done.get()
    }

    /// One test, not two: `run` acquires the process-wide default main
    /// context, which two test threads cannot hold at once.
    #[test]
    fn a_held_future_outlives_the_last_window() {
        assert!(!run_app_with(false), "unheld, the loop ends first");
        assert!(run_app_with(true), "held, the future gets to finish");
    }
}
