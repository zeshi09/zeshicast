//! P3-2: keeps the application list in step with what is installed.

use std::path::PathBuf;
use std::sync::Arc;

use crate::search::apps::{AppEntry, AppsStamp, application_dirs, apps_stamp, load_apps};

use super::Zeshicast;

#[derive(Default)]
pub(crate) struct AppsWatch {
    /// The folders as they were at the last reload; `None` before the first
    /// check, which therefore reads them whatever changed since startup.
    stamp: Option<Arc<AppsStamp>>,
    /// Held by the check in flight, also dropped if it dies: one at a time.
    busy: Arc<()>,
}

/// A newer application list and the state of the folders it was read from.
pub(crate) struct FoundApps {
    stamp: AppsStamp,
    apps: Vec<AppEntry>,
}

/// `None` while the folders are as `previous` saw them.
fn reload_if_changed(previous: Option<&AppsStamp>, dirs: &[PathBuf]) -> Option<FoundApps> {
    // Stamped before the read: a change made meanwhile is seen next time.
    let stamp = apps_stamp(dirs);
    (Some(&stamp) != previous).then(|| FoundApps {
        apps: load_apps(dirs),
        stamp,
    })
}

impl AppsWatch {
    /// The check to run off the main thread, unless one is running already.
    pub(crate) fn begin(&self) -> Option<impl FnOnce() -> Option<FoundApps> + Send + use<>> {
        if Arc::strong_count(&self.busy) > 1 {
            return None;
        }
        let busy = Arc::clone(&self.busy);
        let previous = self.stamp.clone();
        Some(move || {
            let _busy = busy;
            reload_if_changed(previous.as_deref(), &application_dirs(&super::home_dir()))
        })
    }

    pub(crate) fn finish(&mut self, found: FoundApps, launcher: &mut Zeshicast) {
        self.stamp = Some(Arc::new(found.stamp));
        launcher.apps = Arc::new(found.apps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;

    #[test]
    fn an_installed_app_reaches_the_next_search_and_a_removed_one_leaves() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = [dir.path().join("applications")];
        fs::create_dir_all(&dirs[0]).unwrap();
        let mut app = crate::app::tests::test_app(dir.path().to_path_buf(), HashMap::new());
        let mut watch = AppsWatch::default();
        let check = |watch: &mut AppsWatch, app: &mut Zeshicast| {
            let found = reload_if_changed(watch.stamp.as_deref(), &dirs);
            let changed = found.is_some();
            if let Some(found) = found {
                watch.finish(found, app);
            }
            changed
        };
        assert!(check(&mut watch, &mut app), "the first check reads");
        assert!(!check(&mut watch, &mut app));

        let file = dirs[0].join("zed.desktop");
        fs::write(&file, "[Desktop Entry]\nName=Zed Editor\nExec=zed\n").unwrap();
        assert!(check(&mut watch, &mut app));
        assert!(app.search("zed").iter().any(|a| a.title == "Zed Editor"));
        assert!(!check(&mut watch, &mut app));

        fs::remove_file(&file).unwrap();
        assert!(check(&mut watch, &mut app));
        assert!(app.apps.is_empty());
    }

    #[test]
    fn only_one_check_runs_at_a_time() {
        let watch = AppsWatch::default();
        let first = watch.begin();
        assert!(first.is_some());
        assert!(watch.begin().is_none());
        drop(first);
        assert!(watch.begin().is_some());
    }
}
