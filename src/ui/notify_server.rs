//! D-Bus notification server: zeshicast owns `org.freedesktop.Notifications`
//! and records incoming notifications into the in-process store
//! (`services::notifications`). No external daemon (swaync/dunst) is involved.
//! Popups are rendered as an on-screen toast in the top-right corner.

use std::cell::RefCell;

use gtk::gio;
use gtk::glib::{self, variant::ToVariant};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";
/// `app_icon` is a theme name or a path; anything longer is neither.
const MAX_APP_ICON_BYTES: usize = 4096;

const INTROSPECTION: &str = r#"
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="Notify">
      <arg type="s" name="app_name" direction="in"/>
      <arg type="u" name="replaces_id" direction="in"/>
      <arg type="s" name="app_icon" direction="in"/>
      <arg type="s" name="summary" direction="in"/>
      <arg type="s" name="body" direction="in"/>
      <arg type="as" name="actions" direction="in"/>
      <arg type="a{sv}" name="hints" direction="in"/>
      <arg type="i" name="expire_timeout" direction="in"/>
      <arg type="u" name="id" direction="out"/>
    </method>
    <method name="CloseNotification">
      <arg type="u" name="id" direction="in"/>
    </method>
    <method name="GetCapabilities">
      <arg type="as" name="capabilities" direction="out"/>
    </method>
    <method name="GetServerInformation">
      <arg type="s" name="name" direction="out"/>
      <arg type="s" name="vendor" direction="out"/>
      <arg type="s" name="version" direction="out"/>
      <arg type="s" name="spec_version" direction="out"/>
    </method>
    <signal name="NotificationClosed">
      <arg type="u" name="id"/>
      <arg type="u" name="reason"/>
    </signal>
    <signal name="ActionInvoked">
      <arg type="u" name="id"/>
      <arg type="s" name="action_key"/>
    </signal>
  </interface>
</node>
"#;

thread_local! {
    // Keep the registration handles alive for the life of the process.
    static OWNER: RefCell<Option<gio::OwnerId>> = const { RefCell::new(None) };
    static REGISTRATION: RefCell<Option<gio::RegistrationId>> = const { RefCell::new(None) };
}

/// R3.7: the live bus connection, so any path that closes a notification
/// (Ctrl+Z, the history's ×, a Clear all) can emit `NotificationClosed`.
static CLOSE_CONNECTION: std::sync::Mutex<Option<gio::DBusConnection>> =
    std::sync::Mutex::new(None);

fn emit_closed(id: u32, reason: crate::services::notifications::CloseReason) {
    let connection = CLOSE_CONNECTION
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    if let Some(connection) = connection {
        let _ = connection.emit_signal(
            None,
            PATH,
            IFACE,
            "NotificationClosed",
            Some(&(id, reason.wire()).to_variant()),
        );
    }
}

/// Tell the notification's client that its action was invoked (unicast to
/// the sender that created it, like a real daemon would).
fn emit_action(id: u32, key: &str, sender: Option<&str>) {
    let connection = CLOSE_CONNECTION
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    if let Some(connection) = connection {
        let _ = connection.emit_signal(
            sender,
            PATH,
            IFACE,
            "ActionInvoked",
            Some(&(id, key).to_variant()),
        );
    }
}

/// The hints the server acts on.
#[derive(Default)]
struct Hints {
    critical: bool,
    transient: bool,
    resident: bool,
}

/// R3.7: read the known hints out of `a{sv}`.
fn hints_of(hints: Option<glib::Variant>) -> Hints {
    let mut known = Hints::default();
    let Some(hints) = hints else {
        return known;
    };
    for i in 0..hints.n_children() {
        let entry = hints.child_value(i);
        let key_variant = entry.child_value(0);
        let value = entry.child_value(1).as_variant();
        let flag = || {
            value
                .as_ref()
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false)
        };
        match key_variant.str().unwrap_or_default() {
            "urgency" => {
                // The spec says a byte; some clients send an int32.
                let level = value.as_ref().and_then(|v| {
                    v.get::<u8>()
                        .or_else(|| v.get::<i32>().map(|level| u8::try_from(level).unwrap_or(0)))
                });
                known.critical = level == Some(2);
            }
            "transient" => known.transient = flag(),
            "resident" => known.resident = flag(),
            _ => {}
        }
    }
    known
}

/// Acquire `org.freedesktop.Notifications` and start recording notifications.
pub fn install_notification_server() {
    let owner = gio::bus_own_name(
        gio::BusType::Session,
        NAME,
        gio::BusNameOwnerFlags::REPLACE,
        |connection, _name| register_object(&connection),
        |_connection, _name| crate::services::notifications::mark_server_active(),
        |connection, _name| {
            crate::services::notifications::mark_server_inactive();
            match connection {
                Some(connection) => report_name_owner(&connection),
                None => log::warn!("notifications: no session bus; the server is off"),
            }
        },
    );
    OWNER.with(|cell| *cell.borrow_mut() = Some(owner));
}

/// Another process holds the name (mako, swaync, dunst…), which silently
/// turned off history and DND before (Q3.2). Find out who, then say so in
/// the journal and once on screen, with the two ways out.
fn report_name_owner(connection: &gio::DBusConnection) {
    connection.call(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetConnectionUnixProcessID",
        Some(&(NAME,).to_variant()),
        glib::VariantTy::new("(u)").ok(),
        gio::DBusCallFlags::NONE,
        2_000,
        None::<&gio::Cancellable>,
        |result| {
            let owner = result
                .ok()
                .and_then(|reply| reply.get::<(u32,)>())
                .and_then(|(pid,)| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok());
            let message = crate::services::notifications::name_conflict_message(owner.as_deref());
            log::warn!("notifications: {message}");
            crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &message);
        },
    );
}

fn register_object(connection: &gio::DBusConnection) {
    let node = match gio::DBusNodeInfo::for_xml(INTROSPECTION) {
        Ok(node) => node,
        Err(error) => {
            eprintln!("notifications: introspection error: {error}");
            return;
        }
    };
    let Some(interface) = node.lookup_interface(IFACE) else {
        return;
    };

    *CLOSE_CONNECTION
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(connection.clone());
    crate::services::notifications::set_close_hook(emit_closed);
    crate::services::notifications::set_action_hook(emit_action);

    match connection
        .register_object(PATH, &interface)
        .method_call(handle_method_call)
        .build()
    {
        Ok(id) => REGISTRATION.with(|cell| *cell.borrow_mut() = Some(id)),
        Err(error) => eprintln!("notifications: register_object error: {error}"),
    }
}

fn handle_method_call(
    _connection: gio::DBusConnection,
    _sender: Option<&str>,
    _path: &str,
    _interface: Option<&str>,
    method: &str,
    params: glib::Variant,
    invocation: gio::DBusMethodInvocation,
) {
    match method {
        // Notify(app_name, replaces_id, app_icon, summary, body, actions, hints, expire) -> id
        "Notify" => {
            // GDBus normally validates the signature, but a short tuple must not
            // panic the daemon (n_children guard).
            let child_string = |index: usize| -> String {
                if params.n_children() > index {
                    params
                        .child_value(index)
                        .get::<String>()
                        .unwrap_or_default()
                } else {
                    String::new()
                }
            };
            let child_u32 = |index: usize| -> u32 {
                if params.n_children() > index {
                    params.child_value(index).get::<u32>().unwrap_or(0)
                } else {
                    0
                }
            };
            let child_i32 = |index: usize| -> i32 {
                if params.n_children() > index {
                    params.child_value(index).get::<i32>().unwrap_or(-1)
                } else {
                    -1
                }
            };
            let app_name = child_string(0);
            let replaces_id = child_u32(1);
            let mut app_icon = child_string(2);
            if app_icon.len() > MAX_APP_ICON_BYTES {
                app_icon = String::new();
            }
            let summary = child_string(3);
            let body = child_string(4);
            let hints = (params.n_children() > 6).then(|| params.child_value(6));
            let expire_timeout = child_i32(7);
            let actions = (params.n_children() > 5)
                .then(|| params.child_value(5).get::<Vec<String>>())
                .flatten()
                .unwrap_or_default();
            let Hints {
                critical,
                transient,
                resident,
            } = hints_of(hints);
            let mut request = crate::services::notifications::NotificationRequest {
                app_name,
                summary,
                body,
                replaces_id,
                critical,
                transient,
                resident,
                expire_timeout,
                actions,
            };
            // Capped before the copy for the toast: Pango lays it out on
            // this thread.
            request.cap();
            let shown = request.clone();
            let id = crate::services::notifications::push_request_from(request, _sender);
            // The id goes out first: a NotificationClosed for it must not
            // reach the client before the id does.
            invocation.return_value(Some(&(id,).to_variant()));

            // R3.7: a critical notification goes through Do Not Disturb.
            if critical || !crate::services::notifications::is_dnd_enabled() {
                super::osd::show_notification_toast(
                    None,
                    super::osd::NotificationToast {
                        id,
                        app_name: shown.app_name,
                        summary: shown.summary,
                        body: shown.body,
                        app_icon,
                        expire_timeout_ms: expire_timeout,
                        critical,
                    },
                );
            } else {
                // Do Not Disturb: a transient one is never shown, so it is
                // over now. An earlier card this one replaced is out of date.
                if transient {
                    crate::services::notifications::expire_transient(id);
                }
                super::osd::hide_notification_toast(id);
            }
        }
        "CloseNotification" => {
            let id = if params.n_children() > 0 {
                params.child_value(0).get::<u32>().unwrap_or(0)
            } else {
                0
            };
            // R3.7: an unknown id or another sender's notification is ignored
            // silently (no signal), and only the matching toast is hidden.
            if crate::services::notifications::notification_owned_by(id, _sender) {
                // close_notification_from emits NotificationClosed(id, 3)
                // through the close hook.
                crate::services::notifications::close_notification_from(id, _sender);
                super::osd::hide_notification_toast(id);
            }
            invocation.return_value(None);
        }
        "GetCapabilities" => {
            let caps = vec![
                "body".to_string(),
                "persistence".to_string(),
                "actions".to_string(),
                "icon-static".to_string(),
            ];
            invocation.return_value(Some(&(caps,).to_variant()));
        }
        "GetServerInformation" => {
            invocation.return_value(Some(
                &("zeshicast", "zeshi", env!("CARGO_PKG_VERSION"), "1.2").to_variant(),
            ));
        }
        other => invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.UnknownMethod",
            &format!("Unknown method {other}"),
        ),
    }
}
