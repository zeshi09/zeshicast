use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkSnapshot {
    pub interfaces: Vec<NetworkInterfaceSnapshot>,
    pub wifi_networks: Vec<WifiNetworkSnapshot>,
    pub vpn_connections: Vec<VpnConnectionSnapshot>,
    pub dns_servers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInterfaceSnapshot {
    pub name: String,
    pub state: String,
    pub is_wireless: bool,
    pub mac_address: Option<String>,
    pub ipv4_addresses: Vec<String>,
    pub ipv6_addresses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetworkSnapshot {
    pub ssid: String,
    pub signal_percent: Option<u8>,
    pub security: Option<String>,
    pub active: bool,
    /// A saved NetworkManager profile exists for this SSID (R3.4).
    pub saved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpnConnectionSnapshot {
    pub name: String,
    pub kind: String,
}

pub fn network_snapshot() -> NetworkSnapshot {
    let saved = read_saved_wifi_ssids();
    NetworkSnapshot {
        interfaces: read_interfaces().unwrap_or_default(),
        wifi_networks: read_wifi_networks(&saved).unwrap_or_default(),
        vpn_connections: read_vpn_connections().unwrap_or_default(),
        dns_servers: read_dns_servers().unwrap_or_default(),
    }
}

/// The interface whose counters the UI should show: the first one that is up,
/// falling back to the first non-loopback interface (M-8).
///
/// The system-monitor NET row used to pass a hardcoded `eth0` to
/// [`net_speed_mbps`], so on a Wi-Fi-only machine the counters were read from a
/// path that does not exist and the row reported 0 B/s forever.
pub fn primary_interface_name(snapshot: &NetworkSnapshot) -> Option<String> {
    snapshot
        .interfaces
        .iter()
        .find(|iface| iface.name != "lo" && iface.state == "up")
        .or_else(|| snapshot.interfaces.iter().find(|iface| iface.name != "lo"))
        .map(|iface| iface.name.clone())
}

/// Per interface: the counters (rx, tx) of the last sample, when it was
/// taken, and the speeds it gave.
type NetSpeedState = HashMap<String, NetSample>;

#[derive(Debug, Clone, Copy)]
struct NetSample {
    rx: u64,
    tx: u64,
    /// When it was taken, as time since [`net_clock_start`] (a plain
    /// duration, so tests can name instants without the real clock).
    at: Duration,
    speeds: (f64, f64),
}

/// The fixed instant the samples' times are measured from.
fn net_clock_start() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}

static NET_SPEED_STATE: Mutex<Option<NetSpeedState>> = Mutex::new(None);

/// Returns (rx_mbps, tx_mbps) for the given interface, using a static to track deltas.
pub fn net_speed_mbps(iface: &str) -> (f64, f64) {
    let rx = fs::read_to_string(format!("/sys/class/net/{iface}/statistics/rx_bytes"))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let tx = fs::read_to_string(format!("/sys/class/net/{iface}/statistics/tx_bytes"))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);

    // Poisoning only means a panic while holding the lock; the state is
    // self-healing speed counters, so recover it instead of panicking here.
    let mut state = NET_SPEED_STATE.lock().unwrap_or_else(|p| p.into_inner());
    next_net_sample(
        state.get_or_insert_with(HashMap::new),
        iface,
        rx,
        tx,
        net_clock_start().elapsed(),
    )
}

/// Record a sample of `iface` and return its speeds. Each interface keeps its
/// own baseline, and a sample too soon after the last one (≤ 0.2 s) repeats
/// the last speeds without moving the baseline: one shared clock, reset on
/// every call, read 0 for every interface but the first and for every call
/// closer than 0.2 s to the previous one.
fn next_net_sample(
    state: &mut NetSpeedState,
    iface: &str,
    rx: u64,
    tx: u64,
    now: Duration,
) -> (f64, f64) {
    let speeds = match state.get(iface) {
        Some(prev) => {
            let dt = now.saturating_sub(prev.at).as_secs_f64();
            if dt <= 0.2 {
                return prev.speeds;
            }
            (
                rx.saturating_sub(prev.rx) as f64 / dt / 1_000_000.0,
                tx.saturating_sub(prev.tx) as f64 / dt / 1_000_000.0,
            )
        }
        None => (0.0, 0.0),
    };
    state.insert(
        iface.to_string(),
        NetSample {
            rx,
            tx,
            at: now,
            speeds,
        },
    );
    speeds
}

fn read_interfaces() -> io::Result<Vec<NetworkInterfaceSnapshot>> {
    let addresses = read_interface_addresses().unwrap_or_default();
    let mut interfaces = fs::read_dir("/sys/class/net")?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            interface_snapshot(&path, name, &addresses).ok()
        })
        .collect::<Vec<_>>();
    interfaces.retain(|iface| {
        let n = iface.name.as_str();
        (n.starts_with("en") || n.starts_with("eth") || n.starts_with("wl")) && !n.starts_with("wg") // WireGuard is VPN, handled separately
    });
    interfaces.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.state.cmp(&right.state))
    });
    Ok(interfaces)
}

fn interface_snapshot(
    path: &Path,
    name: String,
    addresses: &HashMap<String, InterfaceAddresses>,
) -> io::Result<NetworkInterfaceSnapshot> {
    let state = fs::read_to_string(path.join("operstate"))?
        .trim()
        .to_string();
    let interface_addresses = addresses.get(&name).cloned().unwrap_or_default();
    let mac_address = fs::read_to_string(path.join("address"))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && value != "00:00:00:00:00:00");
    Ok(NetworkInterfaceSnapshot {
        name,
        state,
        is_wireless: path.join("wireless").exists(),
        mac_address,
        ipv4_addresses: interface_addresses.ipv4,
        ipv6_addresses: interface_addresses.ipv6,
    })
}

#[derive(Debug, Clone, Default)]
struct InterfaceAddresses {
    ipv4: Vec<String>,
    ipv6: Vec<String>,
}

fn read_interface_addresses() -> io::Result<HashMap<String, InterfaceAddresses>> {
    let mut addresses = HashMap::new();
    merge_ip_addr_output(
        &mut addresses,
        &command_stdout("ip", &["-o", "-4", "addr", "show"])?,
        AddressFamily::Ipv4,
    );
    if let Ok(output) = command_stdout("ip", &["-o", "-6", "addr", "show"]) {
        merge_ip_addr_output(&mut addresses, &output, AddressFamily::Ipv6);
    }
    Ok(addresses)
}

fn command_stdout(program: &str, args: &[&str]) -> io::Result<String> {
    let output = crate::process::run_tool(
        Command::new(program).args(args),
        crate::process::TOOL_TIMEOUT,
    )?;
    if !output.status.success() {
        return Err(io::Error::other("command failed"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[derive(Debug, Clone, Copy)]
enum AddressFamily {
    Ipv4,
    Ipv6,
}

fn merge_ip_addr_output(
    addresses: &mut HashMap<String, InterfaceAddresses>,
    output: &str,
    family: AddressFamily,
) {
    for line in output.lines() {
        let Some((name, address)) = parse_ip_addr_line(line) else {
            continue;
        };
        let entry = addresses.entry(name).or_default();
        match family {
            AddressFamily::Ipv4 => entry.ipv4.push(address),
            AddressFamily::Ipv6 => entry.ipv6.push(address),
        }
    }
}

fn parse_ip_addr_line(line: &str) -> Option<(String, String)> {
    let mut parts = line.split_whitespace();
    parts.next()?;
    let name = parts.next()?.trim_end_matches(':').to_string();
    let address = parts.find(|part| part.contains('/'))?.to_string();
    Some((name, address))
}

fn read_wifi_networks(saved: &HashSet<String>) -> io::Result<Vec<WifiNetworkSnapshot>> {
    #[cfg(feature = "desktop")]
    {
        if let Some(networks) = nm_dbus::read_wifi_networks(saved) {
            return Ok(networks);
        }
    }
    let output = command_stdout(
        "nmcli",
        &[
            "-t",
            "-f",
            "IN-USE,SSID,SIGNAL,SECURITY",
            "dev",
            "wifi",
            "list",
        ],
    )?;
    Ok(parse_nmcli_wifi_list(&output, saved))
}

/// R3.4: the SSIDs that already have a NetworkManager Wi-Fi profile, so the UI
/// can ask for a password only when there is none to reuse. Matched by the
/// profile's own SSID, never by its name. Empty without D-Bus.
fn read_saved_wifi_ssids() -> HashSet<String> {
    #[cfg(feature = "desktop")]
    {
        if let Some(profiles) = nm_dbus::read_wifi_profiles() {
            return profiles.into_iter().map(|profile| profile.ssid).collect();
        }
    }
    HashSet::new()
}

/// The fields of one `nmcli -t` line. nmcli escapes a literal ':' (and '\\')
/// inside a field with a backslash, so split only on unescaped ':'.
fn nmcli_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                if let Some(&next) = chars.peek() {
                    current.push(next);
                    chars.next();
                }
            }
            ':' => fields.push(std::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    fields.push(current);
    fields
}

fn parse_nmcli_wifi_list(output: &str, saved: &HashSet<String>) -> Vec<WifiNetworkSnapshot> {
    let mut networks: Vec<WifiNetworkSnapshot> = Vec::new();
    for line in output.lines() {
        let fields = nmcli_fields(line);
        if fields.len() < 4 {
            continue;
        }
        let active = fields[0].trim() == "*";
        let ssid = fields[1].trim();
        if ssid.is_empty() {
            continue;
        }
        let signal_percent = fields[2].trim().parse::<u8>().ok().filter(|v| *v <= 100);
        let security = Some(fields[3].trim())
            .filter(|v| !v.is_empty())
            .map(str::to_string);

        // Deduplicate by SSID, keeping the strongest / active entry.
        if let Some(existing) = networks.iter_mut().find(|n| n.ssid == ssid) {
            existing.active |= active;
            if signal_percent.unwrap_or(0) > existing.signal_percent.unwrap_or(0) {
                existing.signal_percent = signal_percent;
            }
            if existing.security.is_none() {
                existing.security = security;
            }
            continue;
        }

        networks.push(WifiNetworkSnapshot {
            ssid: ssid.to_string(),
            signal_percent,
            security,
            active,
            saved: saved.contains(ssid),
        });
    }

    // Active first, then by descending signal strength.
    networks.sort_by(|a, b| {
        b.active.cmp(&a.active).then(
            b.signal_percent
                .unwrap_or(0)
                .cmp(&a.signal_percent.unwrap_or(0)),
        )
    });
    networks
}

fn read_vpn_connections() -> io::Result<Vec<VpnConnectionSnapshot>> {
    #[cfg(feature = "desktop")]
    {
        if let Some(connections) = nm_dbus::read_vpn_connections() {
            return Ok(connections);
        }
    }
    let output = command_stdout(
        "nmcli",
        &["-t", "-f", "NAME,TYPE", "connection", "show", "--active"],
    )?;
    Ok(parse_nmcli_active_vpn_connections(&output))
}

/// R3.4: runs nmcli and turns a failure into its last error line without the
/// "Error: " prefix. Secrets never travel through argv (see `connect_wifi`).
fn run_nmcli(args: &[&str]) -> Result<String, String> {
    let output = crate::process::run_tool(
        Command::new("nmcli").args(args),
        crate::process::TOOL_TIMEOUT,
    )
    .map_err(|error| format!("Could not run nmcli: {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).to_string());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(nmcli_failure_message(&stderr, output.status.code()))
}

fn nmcli_failure_message(stderr: &str, code: Option<i32>) -> String {
    let reason = stderr
        .lines()
        .rev()
        .map(|line| line.trim().trim_start_matches("Error:").trim())
        .find(|line| !line.is_empty())
        .map(str::to_string);
    match reason {
        Some(reason) => reason,
        None => match code {
            Some(code) => format!("nmcli exited with code {code}"),
            None => "nmcli was stopped".to_string(),
        },
    }
}

/// Why a connection attempt did not end in a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiConnectError {
    /// NetworkManager did not get a password it could use: ask for it again.
    Password,
    Failed(String),
}

impl std::fmt::Display for WifiConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Password => f.write_str("the password was not accepted"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

/// A saved NetworkManager Wi-Fi profile.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WifiProfile {
    /// The profile's D-Bus object: what activates exactly this one.
    path: String,
    ssid: String,
    /// Last successful activation, seconds since the epoch.
    timestamp: u64,
    /// Its secret is a passphrase that NetworkManager keeps itself, so the
    /// password panel can replace it. False for one a secret agent holds.
    takes_password: bool,
}

/// The profile to activate for `ssid`: the one that last worked.
fn preferred_profile(profiles: Vec<WifiProfile>, ssid: &str) -> Option<WifiProfile> {
    profiles
        .into_iter()
        .filter(|profile| profile.ssid == ssid)
        .max_by_key(|profile| profile.timestamp)
}

// NMActiveConnectionState, NMDeviceStateReason and
// NMActiveConnectionStateReason, from the NetworkManager D-Bus API reference.
const STATE_ACTIVATED: u32 = 2;
const DEVICE_STATE_NEED_AUTH: u32 = 60;
const STATE_DEACTIVATED: u32 = 4;
const DEVICE_REASON_NO_SECRETS: u32 = 7;
const ACTIVE_REASON_NO_SECRETS: u32 = 9;
const ACTIVE_REASON_LOGIN_FAILED: u32 = 10;

const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(30);

/// One look at the active connection object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveState {
    State(u32),
    /// NetworkManager removed the object: the attempt is over.
    Gone,
    /// The read failed for another reason; says nothing either way.
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Activation {
    Waiting,
    Connected,
    Failed,
    TimedOut,
}

/// Only ACTIVATED is success: the activation call returns as soon as the
/// attempt has started.
fn activation(seen: ActiveState, elapsed: Duration) -> Activation {
    match seen {
        ActiveState::State(STATE_ACTIVATED) => Activation::Connected,
        ActiveState::State(STATE_DEACTIVATED) | ActiveState::Gone => Activation::Failed,
        _ if elapsed >= ACTIVATION_TIMEOUT => Activation::TimedOut,
        _ => Activation::Waiting,
    }
}

/// Whether the reasons seen during a failed attempt blame the password.
fn password_rejected(device_reasons: &[u32], active_reasons: &[u32]) -> bool {
    device_reasons.contains(&DEVICE_REASON_NO_SECRETS)
        || active_reasons
            .iter()
            .any(|r| matches!(*r, ACTIVE_REASON_NO_SECRETS | ACTIVE_REASON_LOGIN_FAILED))
}

/// What a failed attempt is reported as. Still waiting for a secret when the
/// time ran out counts as a rejected password: with a secret agent running,
/// NetworkManager asks it instead of failing with a reason.
fn attempt_error(
    outcome: Activation,
    takes_password: bool,
    rejected: bool,
    awaiting_secrets: bool,
) -> WifiConnectError {
    let timed_out = outcome == Activation::TimedOut;
    if takes_password && (rejected || (timed_out && awaiting_secrets)) {
        WifiConnectError::Password
    } else if timed_out {
        WifiConnectError::Failed("timed out waiting for the connection".to_string())
    } else {
        WifiConnectError::Failed("NetworkManager could not activate the connection".to_string())
    }
}

/// R3.4: connects to `ssid` and returns once NetworkManager says whether it
/// worked, so call it off the main thread. With a password it replaces the one
/// in the saved profile, or creates a profile if there is none; without one it
/// activates the saved profile or joins an open network. The password goes over D-Bus only, never argv, a file or the log.
pub fn connect_wifi(ssid: &str, password: Option<&str>) -> Result<(), WifiConnectError> {
    // Tests must not touch the machine's network.
    if cfg!(test) {
        return Err(WifiConnectError::Failed("disabled in tests".to_string()));
    }
    #[cfg(feature = "desktop")]
    {
        nm_dbus::connect_wifi(ssid, password)
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = (ssid, password);
        Err(WifiConnectError::Failed(
            "Wi-Fi control needs the desktop feature".to_string(),
        ))
    }
}

/// Deactivates the connection of the Wi-Fi device that is on `ssid`, whatever
/// its profile is called.
pub fn disconnect_wifi(ssid: &str) -> Result<(), String> {
    if cfg!(test) {
        return Err("disabled in tests".to_string());
    }
    #[cfg(feature = "desktop")]
    {
        nm_dbus::disconnect_wifi(ssid)
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = ssid;
        Err("Wi-Fi control needs the desktop feature".to_string())
    }
}

pub fn disconnect_interface(name: &str) -> Result<(), String> {
    run_nmcli(&["device", "disconnect", name]).map(|_| ())
}

fn parse_nmcli_active_vpn_connections(output: &str) -> Vec<VpnConnectionSnapshot> {
    output
        .lines()
        .filter_map(|line| {
            let fields = nmcli_fields(line);
            let name = fields.first()?;
            let kind = fields.get(1)?.trim();
            if !matches!(kind, "vpn" | "wireguard") {
                return None;
            }
            Some(VpnConnectionSnapshot {
                name: name.trim().to_string(),
                kind: kind.to_string(),
            })
        })
        .collect()
}

fn read_dns_servers() -> io::Result<Vec<String>> {
    let contents = fs::read_to_string("/etc/resolv.conf")?;
    Ok(parse_resolv_conf_nameservers(&contents))
}

fn parse_resolv_conf_nameservers(contents: &str) -> Vec<String> {
    contents
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            if parts.next()? != "nameserver" {
                return None;
            }
            parts.next().map(str::to_string)
        })
        .collect()
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn parse_security_flags(flags: u32, wpa_flags: u32, rsn_flags: u32) -> Option<String> {
    if (rsn_flags & 0x400) != 0 {
        Some("WPA3".to_string())
    } else if rsn_flags != 0 {
        Some("WPA2".to_string())
    } else if wpa_flags != 0 {
        Some("WPA1".to_string())
    } else if (flags & 1) != 0 {
        Some("WEP".to_string())
    } else {
        None
    }
}

#[cfg(feature = "desktop")]
mod nm_dbus {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use glib::variant::{ObjectPath, ToVariant};

    use super::{
        Activation, ActiveState, DEVICE_STATE_NEED_AUTH, VpnConnectionSnapshot, WifiConnectError,
        WifiNetworkSnapshot, WifiProfile, activation, attempt_error, parse_security_flags,
        password_rejected, preferred_profile,
    };
    use crate::services::variant::{children, property_from_reply, unboxed};

    const NM_DEST: &str = "org.freedesktop.NetworkManager";
    const NM_PATH: &str = "/org/freedesktop/NetworkManager";
    const NM_IFACE: &str = "org.freedesktop.NetworkManager";
    const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
    const DEVICE_IFACE: &str = "org.freedesktop.NetworkManager.Device";
    const WIRELESS_IFACE: &str = "org.freedesktop.NetworkManager.Device.Wireless";
    const AP_IFACE: &str = "org.freedesktop.NetworkManager.AccessPoint";
    const ACTIVE_CONN_IFACE: &str = "org.freedesktop.NetworkManager.Connection.Active";
    const SETTINGS_CONN_IFACE: &str = "org.freedesktop.NetworkManager.Settings.Connection";

    fn system_bus() -> Option<gio::DBusConnection> {
        gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok()
    }

    /// Reads one entry out of an a{sv} dictionary variant.
    fn dict_get(dict: &glib::Variant, key: &str) -> Option<glib::Variant> {
        children(dict)
            .find(|entry| {
                entry
                    .try_child_value(0)
                    .is_some_and(|name| name.str() == Some(key))
            })
            .and_then(|entry| unboxed(&entry.try_child_value(1)?))
    }

    fn get_prop(
        conn: &gio::DBusConnection,
        dest: &str,
        path: &str,
        iface: &str,
        prop: &str,
    ) -> Option<glib::Variant> {
        let params = (iface, prop).to_variant();
        let reply = conn
            .call_sync(
                Some(dest),
                path,
                PROPS_IFACE,
                "Get",
                Some(&params),
                None,
                gio::DBusCallFlags::NONE,
                1000,
                gio::Cancellable::NONE,
            )
            .ok()?;
        property_from_reply(&reply)
    }

    fn get_all_props(
        conn: &gio::DBusConnection,
        dest: &str,
        path: &str,
        iface: &str,
    ) -> Option<HashMap<String, glib::Variant>> {
        let params = (iface,).to_variant();
        let reply = conn
            .call_sync(
                Some(dest),
                path,
                PROPS_IFACE,
                "GetAll",
                Some(&params),
                None,
                gio::DBusCallFlags::NONE,
                1000,
                gio::Cancellable::NONE,
            )
            .ok()?;
        let dict = reply.try_child_value(0)?;
        let mut map = HashMap::new();
        for entry in children(&dict) {
            if let Some(name) = entry.try_child_value(0)
                && let Some(key) = name.str()
                && let Some(val) = entry.try_child_value(1).as_ref().and_then(unboxed)
            {
                map.insert(key.to_string(), val);
            }
        }
        Some(map)
    }

    pub fn read_vpn_connections() -> Option<Vec<VpnConnectionSnapshot>> {
        let conn = system_bus()?;
        let active_conns_variant =
            get_prop(&conn, NM_DEST, NM_PATH, NM_IFACE, "ActiveConnections")?;
        let mut vpns = Vec::new();

        for path_var in children(&active_conns_variant) {
            let Some(path) = path_var.str() else {
                continue;
            };
            let props = match get_all_props(&conn, NM_DEST, path, ACTIVE_CONN_IFACE) {
                Some(p) => p,
                None => continue,
            };
            let name = props
                .get("Id")
                .and_then(|v| v.str())
                .unwrap_or_default()
                .to_string();
            let mut kind = props
                .get("Type")
                .and_then(|v| v.str())
                .unwrap_or_default()
                .to_string();
            let is_vpn = props
                .get("Vpn")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false);

            if is_vpn || kind == "vpn" || kind == "wireguard" {
                if is_vpn && kind != "wireguard" && kind != "vpn" {
                    kind = "vpn".to_string();
                }
                vpns.push(VpnConnectionSnapshot { name, kind });
            }
        }

        Some(vpns)
    }

    fn wifi_device_path(conn: &gio::DBusConnection) -> Option<String> {
        let devices = get_prop(conn, NM_DEST, NM_PATH, NM_IFACE, "Devices")?;
        for device in children(&devices) {
            let Some(path) = device.str() else {
                continue;
            };
            let dev_type = get_prop(conn, NM_DEST, path, DEVICE_IFACE, "DeviceType")
                .and_then(|v| v.get::<u32>());
            if dev_type == Some(2) {
                return Some(path.to_string());
            }
        }
        None
    }

    fn call(
        conn: &gio::DBusConnection,
        path: &str,
        iface: &str,
        method: &str,
        params: Option<&glib::Variant>,
        timeout_ms: i32,
    ) -> Result<glib::Variant, glib::Error> {
        conn.call_sync(
            Some(NM_DEST),
            path,
            iface,
            method,
            params,
            None,
            gio::DBusCallFlags::NONE,
            timeout_ms,
            gio::Cancellable::NONE,
        )
    }

    fn object_path(path: &str) -> Result<ObjectPath, String> {
        ObjectPath::try_from(path)
            .map_err(|_| "NetworkManager returned an invalid object path".to_string())
    }

    /// The object path at `index` of a method reply.
    fn reply_path(reply: &glib::Variant, index: usize) -> Option<String> {
        reply.try_child_value(index)?.str().map(str::to_string)
    }

    /// The settings of a new profile. Without a password there is no security
    /// section: an open network.
    fn new_profile(
        ssid: &str,
        uuid: &str,
        password: Option<&str>,
    ) -> HashMap<String, HashMap<String, glib::Variant>> {
        let mut connection = HashMap::new();
        connection.insert("id".to_string(), ssid.to_variant());
        connection.insert("type".to_string(), "802-11-wireless".to_variant());
        connection.insert("uuid".to_string(), uuid.to_variant());
        let mut wireless = HashMap::new();
        wireless.insert("ssid".to_string(), ssid.as_bytes().to_vec().to_variant());
        wireless.insert("mode".to_string(), "infrastructure".to_variant());
        let mut settings = HashMap::new();
        if let Some(password) = password {
            wireless.insert(
                "security".to_string(),
                "802-11-wireless-security".to_variant(),
            );
            let mut security = HashMap::new();
            security.insert("key-mgmt".to_string(), "wpa-psk".to_variant());
            security.insert("psk".to_string(), password.to_variant());
            settings.insert("802-11-wireless-security".to_string(), security);
        }
        settings.insert("connection".to_string(), connection);
        settings.insert("802-11-wireless".to_string(), wireless);
        settings
    }

    /// Removes the profile this attempt created. Looked up by the uuid made
    /// for it, so no other profile can be hit.
    fn delete_own_profile(conn: &gio::DBusConnection, uuid: &str) {
        let deleted = call(
            conn,
            SETTINGS_PATH,
            SETTINGS_IFACE,
            "GetConnectionByUuid",
            Some(&(uuid,).to_variant()),
            2000,
        )
        .ok()
        .and_then(|reply| reply_path(&reply, 0))
        .map(|path| call(conn, &path, SETTINGS_CONN_IFACE, "Delete", None, 5000));
        if let Some(Err(error)) = deleted {
            log::warn!("could not remove the failed Wi-Fi profile {uuid}: {error}");
        }
    }

    /// The `a{sa{sv}}` of a profile's settings or secrets.
    pub(super) type Settings = HashMap<String, HashMap<String, glib::Variant>>;

    const SECURITY_SETTING: &str = "802-11-wireless-security";

    /// The profile as it is (with the secrets `GetSettings` leaves out, so
    /// writing it back loses none) and the same with the new passphrase.
    pub(super) fn with_password(
        mut settings: Settings,
        secrets: Settings,
        password: &str,
    ) -> (Settings, Settings) {
        for (name, values) in secrets {
            settings.entry(name).or_default().extend(values);
        }
        let mut changed = settings.clone();
        changed
            .entry(SECURITY_SETTING.to_string())
            .or_default()
            .insert("psk".to_string(), password.to_variant());
        (settings, changed)
    }

    /// Puts `password` into the saved profile, in memory only until
    /// NetworkManager has connected with it. Returns what to restore.
    fn replace_password(
        conn: &gio::DBusConnection,
        path: &str,
        password: &str,
    ) -> Result<Settings, String> {
        let read = |method: &str, params: Option<&glib::Variant>| {
            call(conn, path, SETTINGS_CONN_IFACE, method, params, 5000)
                .map_err(|error| format!("could not read the saved network: {}", error.message()))?
                .try_child_value(0)
                .and_then(|value| value.get::<Settings>())
                .ok_or_else(|| "could not read the saved network".to_string())
        };
        let settings = read("GetSettings", None)?;
        // Also the proof that the old passphrase can be put back.
        let secrets = read("GetSecrets", Some(&(SECURITY_SETTING,).to_variant()))?;
        let (original, changed) = with_password(settings, secrets, password);
        write_unsaved(conn, path, &changed)
            .map_err(|error| format!("could not change the saved password: {error}"))?;
        Ok(original)
    }

    fn write_unsaved(
        conn: &gio::DBusConnection,
        path: &str,
        settings: &Settings,
    ) -> Result<(), String> {
        let params = (settings,).to_variant();
        call(
            conn,
            path,
            SETTINGS_CONN_IFACE,
            "UpdateUnsaved",
            Some(&params),
            5000,
        )
        .map(|_| ())
        .map_err(|error| error.message().to_string())
    }

    fn active_state(conn: &gio::DBusConnection, path: &str) -> ActiveState {
        let params = (ACTIVE_CONN_IFACE, "State").to_variant();
        match call(conn, path, PROPS_IFACE, "Get", Some(&params), 1000) {
            Ok(reply) => property_from_reply(&reply)
                .and_then(|state| state.get::<u32>())
                .map_or(ActiveState::Unreadable, ActiveState::State),
            Err(error)
                if error.matches(gio::DBusError::UnknownObject)
                    || error.matches(gio::DBusError::UnknownMethod)
                    || error.matches(gio::DBusError::UnknownInterface) =>
            {
                ActiveState::Gone
            }
            Err(_) => ActiveState::Unreadable,
        }
    }

    pub fn connect_wifi(ssid: &str, password: Option<&str>) -> Result<(), WifiConnectError> {
        // A context of this thread's own, so the state signals arrive here
        // and not on the UI's loop.
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| activate_and_wait(&context, ssid, password))
            .map_err(|error| WifiConnectError::Failed(error.to_string()))?
    }

    fn activate_and_wait(
        context: &glib::MainContext,
        ssid: &str,
        password: Option<&str>,
    ) -> Result<(), WifiConnectError> {
        let failed = |reason: &str| WifiConnectError::Failed(reason.to_string());
        let conn = system_bus().ok_or_else(|| failed("NetworkManager is not reachable"))?;
        let device_path = wifi_device_path(&conn).ok_or_else(|| failed("No Wi-Fi device found"))?;
        let mut profiles =
            read_wifi_profiles().ok_or_else(|| failed("Could not read saved networks"))?;
        // A typed password only belongs in a profile that keeps one.
        if password.is_some() {
            profiles.retain(|profile| profile.takes_password);
        }
        let saved = preferred_profile(profiles, ssid);

        // Subscribed before the call, so no reason is missed. The reasons are
        // only carried by the signals.
        let device_reasons = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&device_reasons);
        let _device_signal = conn.subscribe_to_signal(
            Some(NM_DEST),
            Some(DEVICE_IFACE),
            Some("StateChanged"),
            Some(&device_path),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let reason = signal.parameters.try_child_value(2);
                seen.borrow_mut()
                    .extend(reason.and_then(|r| r.get::<u32>()));
            },
        );
        let active_reasons = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&active_reasons);
        let _active_signal = conn.subscribe_to_signal(
            Some(NM_DEST),
            Some(ACTIVE_CONN_IFACE),
            Some("StateChanged"),
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let reason = signal.parameters.try_child_value(1);
                if let Some(reason) = reason.and_then(|r| r.get::<u32>()) {
                    seen.borrow_mut()
                        .push((signal.object_path.to_string(), reason));
                }
            },
        );

        let device = object_path(&device_path).map_err(|e| failed(&e))?;
        let specific = object_path("/").map_err(|e| failed(&e))?;
        // Set when this attempt adds a profile, which it then owns.
        let created = saved
            .is_none()
            .then(|| glib::uuid_string_random().to_string());
        // Set when it changes a saved one, with what was there before.
        let replaced = match (&saved, password) {
            (Some(profile), Some(password)) => {
                let original = replace_password(&conn, &profile.path, password)
                    .map_err(WifiConnectError::Failed)?;
                Some((profile.path.clone(), original))
            }
            _ => None,
        };
        let reply = match (&saved, &created) {
            (Some(profile), _) => {
                let profile = object_path(&profile.path).map_err(|e| failed(&e))?;
                let params = (profile, device, specific).to_variant();
                call(
                    &conn,
                    NM_PATH,
                    NM_IFACE,
                    "ActivateConnection",
                    Some(&params),
                    30_000,
                )
                .map(|reply| reply_path(&reply, 0))
            }
            (None, uuid) => {
                let settings = new_profile(ssid, uuid.as_deref().unwrap_or_default(), password);
                let params = (settings, device, specific).to_variant();
                call(
                    &conn,
                    NM_PATH,
                    NM_IFACE,
                    "AddAndActivateConnection",
                    Some(&params),
                    30_000,
                )
                .map(|reply| reply_path(&reply, 1))
            }
        };
        let cleanup = || {
            if let Some(uuid) = &created {
                delete_own_profile(&conn, uuid);
            }
            if let Some((path, original)) = &replaced
                && let Err(error) = write_unsaved(&conn, path, original)
            {
                log::warn!("could not restore the saved Wi-Fi profile: {error}");
            }
        };
        let active = match reply {
            Ok(Some(active)) => active,
            Ok(None) => {
                cleanup();
                return Err(failed("NetworkManager returned no connection"));
            }
            Err(error) => {
                cleanup();
                return Err(failed(error.message()));
            }
        };

        let started = Instant::now();
        let outcome = loop {
            while context.iteration(false) {}
            match activation(active_state(&conn, &active), started.elapsed()) {
                Activation::Waiting => std::thread::sleep(Duration::from_millis(250)),
                outcome => break outcome,
            }
        };
        if outcome == Activation::Connected {
            if let Some((path, _)) = &replaced
                && let Err(error) = call(&conn, path, SETTINGS_CONN_IFACE, "Save", None, 5000)
            {
                log::warn!("connected, but the new Wi-Fi password was not saved: {error}");
            }
            return Ok(());
        }
        // Give up for real: the network must not connect after the failure
        // was reported.
        let mut awaiting_secrets = false;
        if outcome == Activation::TimedOut {
            let device_prop = |name| get_prop(&conn, NM_DEST, &device_path, DEVICE_IFACE, name);
            awaiting_secrets = device_prop("State").and_then(|v| v.get::<u32>())
                == Some(DEVICE_STATE_NEED_AUTH)
                && device_prop("ActiveConnection").is_some_and(|v| v.str() == Some(&active));
            deactivate(&conn, &active).unwrap_or_else(|error| {
                log::warn!("could not cancel the Wi-Fi connection attempt: {error}");
            });
        }
        // The reason may trail the state that ended the wait.
        std::thread::sleep(Duration::from_millis(250));
        while context.iteration(false) {}
        cleanup();

        let active_reasons: Vec<u32> = active_reasons
            .borrow()
            .iter()
            .filter(|(path, _)| *path == active)
            .map(|(_, reason)| *reason)
            .collect();
        Err(attempt_error(
            outcome,
            password.is_some() || saved.is_some_and(|p| p.takes_password),
            password_rejected(&device_reasons.borrow(), &active_reasons),
            awaiting_secrets,
        ))
    }

    fn deactivate(conn: &gio::DBusConnection, active: &str) -> Result<(), String> {
        let params = (object_path(active)?,).to_variant();
        call(
            conn,
            NM_PATH,
            NM_IFACE,
            "DeactivateConnection",
            Some(&params),
            10_000,
        )
        .map(|_| ())
        .map_err(|error| error.message().to_string())
    }

    pub fn disconnect_wifi(ssid: &str) -> Result<(), String> {
        let conn = system_bus().ok_or_else(|| "NetworkManager is not reachable".to_string())?;
        let devices = get_prop(&conn, NM_DEST, NM_PATH, NM_IFACE, "Devices")
            .ok_or_else(|| "NetworkManager is not reachable".to_string())?;
        for device in children(&devices) {
            let Some(device) = device.str() else {
                continue;
            };
            let on_ssid = get_prop(&conn, NM_DEST, device, WIRELESS_IFACE, "ActiveAccessPoint")
                .and_then(|ap| get_prop(&conn, NM_DEST, ap.str()?, AP_IFACE, "Ssid"))
                .is_some_and(|bytes| ssid_text(&bytes) == ssid);
            if !on_ssid {
                continue;
            }
            let active = get_prop(&conn, NM_DEST, device, DEVICE_IFACE, "ActiveConnection")
                .and_then(|v| v.str().map(str::to_string))
                .ok_or_else(|| "There is no active connection".to_string())?;
            return deactivate(&conn, &active);
        }
        Err("Not connected to this network".to_string())
    }

    /// An SSID as the list shows it, from its `ay`.
    fn ssid_text(value: &glib::Variant) -> String {
        let bytes: Vec<u8> = children(value)
            .filter_map(|byte| byte.get::<u8>())
            .collect();
        String::from_utf8_lossy(&bytes).trim().to_string()
    }

    const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
    const SETTINGS_IFACE: &str = "org.freedesktop.NetworkManager.Settings";

    /// R3.4: the Wi-Fi profiles, from `Settings.ListConnections` and each
    /// one's `GetSettings`, which never includes secrets.
    pub(super) fn read_wifi_profiles() -> Option<Vec<WifiProfile>> {
        let conn = system_bus()?;
        let reply = call(
            &conn,
            SETTINGS_PATH,
            SETTINGS_IFACE,
            "ListConnections",
            None,
            2000,
        )
        .ok()?;
        let paths = reply.try_child_value(0)?;
        let mut profiles = Vec::new();
        for path_variant in children(&paths) {
            let Some(path) = path_variant.str() else {
                continue;
            };
            let Ok(settings) = call(&conn, path, SETTINGS_CONN_IFACE, "GetSettings", None, 1000)
            else {
                continue;
            };
            profiles.extend(
                settings
                    .try_child_value(0)
                    .and_then(|settings| wifi_profile(path, &settings)),
            );
        }
        Some(profiles)
    }

    /// One section (`connection`, `802-11-wireless`, …) of the `a{sa{sv}}`
    /// a profile's `GetSettings` returns.
    fn settings_section(settings: &glib::Variant, name: &str) -> Option<glib::Variant> {
        children(settings)
            .find(|entry| {
                entry
                    .try_child_value(0)
                    .is_some_and(|section| section.str() == Some(name))
            })
            .and_then(|entry| entry.try_child_value(1))
    }

    /// The Wi-Fi client profile in `settings`; none for any other kind,
    /// including a hotspot's own.
    pub(super) fn wifi_profile(path: &str, settings: &glib::Variant) -> Option<WifiProfile> {
        let connection = settings_section(settings, "connection")?;
        if dict_get(&connection, "type")?.str() != Some("802-11-wireless") {
            return None;
        }
        let wireless = settings_section(settings, "802-11-wireless")?;
        if dict_get(&wireless, "mode").is_some_and(|mode| mode.str() == Some("ap")) {
            return None;
        }
        let ssid = dict_get(&wireless, "ssid")
            .map(|ssid| ssid_text(&ssid))
            .filter(|ssid| !ssid.is_empty())?;
        // NMSettingSecretFlags 0: NetworkManager stores it. 802.1x secrets
        // are not read back, so such a profile is never rewritten.
        let takes_password = settings_section(settings, "802-1x").is_none()
            && settings_section(settings, SECURITY_SETTING).is_some_and(|security| {
                dict_get(&security, "key-mgmt")
                    .is_some_and(|kind| matches!(kind.str(), Some("wpa-psk" | "sae")))
                    && dict_get(&security, "psk-flags")
                        .and_then(|flags| flags.get::<u32>())
                        .unwrap_or(0)
                        == 0
            });
        Some(WifiProfile {
            path: path.to_string(),
            ssid,
            timestamp: dict_get(&connection, "timestamp")
                .and_then(|t| t.get::<u64>())
                .unwrap_or(0),
            takes_password,
        })
    }

    pub fn read_wifi_networks(saved: &HashSet<String>) -> Option<Vec<WifiNetworkSnapshot>> {
        let conn = system_bus()?;
        let devices_variant = get_prop(&conn, NM_DEST, NM_PATH, NM_IFACE, "Devices")?;
        let mut networks = Vec::new();

        for dev_var in children(&devices_variant) {
            let Some(dev_path) = dev_var.str() else {
                continue;
            };
            let dev_type = get_prop(&conn, NM_DEST, dev_path, DEVICE_IFACE, "DeviceType")
                .and_then(|v| v.get::<u32>());
            if dev_type != Some(2) {
                continue;
            }

            let active_ap_path = get_prop(
                &conn,
                NM_DEST,
                dev_path,
                WIRELESS_IFACE,
                "ActiveAccessPoint",
            )
            .and_then(|v| v.str().map(str::to_string));

            let ap_list_var = conn
                .call_sync(
                    Some(NM_DEST),
                    dev_path,
                    WIRELESS_IFACE,
                    "GetAllAccessPoints",
                    None,
                    None,
                    gio::DBusCallFlags::NONE,
                    1000,
                    gio::Cancellable::NONE,
                )
                .ok()
                .and_then(|reply| reply.try_child_value(0))
                .or_else(|| get_prop(&conn, NM_DEST, dev_path, WIRELESS_IFACE, "AccessPoints"))?;

            for ap_var in children(&ap_list_var) {
                let Some(ap_path) = ap_var.str() else {
                    continue;
                };
                let props = match get_all_props(&conn, NM_DEST, ap_path, AP_IFACE) {
                    Some(p) => p,
                    None => continue,
                };

                let ssid = props.get("Ssid").map(ssid_text).unwrap_or_default();
                if ssid.is_empty() {
                    continue;
                }

                let signal_percent = props
                    .get("Strength")
                    .and_then(|v| v.get::<u8>())
                    .filter(|&v| v <= 100);
                let flags = props.get("Flags").and_then(|v| v.get::<u32>()).unwrap_or(0);
                let wpa_flags = props
                    .get("WpaFlags")
                    .and_then(|v| v.get::<u32>())
                    .unwrap_or(0);
                let rsn_flags = props
                    .get("RsnFlags")
                    .and_then(|v| v.get::<u32>())
                    .unwrap_or(0);
                let security = parse_security_flags(flags, wpa_flags, rsn_flags);
                let active = active_ap_path.as_deref() == Some(ap_path);

                if let Some(existing) = networks
                    .iter_mut()
                    .find(|n: &&mut WifiNetworkSnapshot| n.ssid == ssid)
                {
                    existing.active |= active;
                    if signal_percent.unwrap_or(0) > existing.signal_percent.unwrap_or(0) {
                        existing.signal_percent = signal_percent;
                    }
                    if existing.security.is_none() {
                        existing.security = security;
                    }
                    continue;
                }

                networks.push(WifiNetworkSnapshot {
                    ssid: ssid.clone(),
                    signal_percent,
                    security,
                    active,
                    saved: saved.contains(&ssid),
                });
            }
        }

        networks.sort_by(|a, b| {
            b.active.cmp(&a.active).then(
                b.signal_percent
                    .unwrap_or(0)
                    .cmp(&a.signal_percent.unwrap_or(0)),
            )
        });
        Some(networks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nmcli_names_keep_their_escaped_colons() {
        let vpns = parse_nmcli_active_vpn_connections("Work\\:Office:vpn\nHome:wireguard\n");
        assert_eq!(vpns.len(), 2);
        assert_eq!(vpns[0].name, "Work:Office");
        assert_eq!(vpns[0].kind, "vpn");
    }

    #[test]
    fn each_interface_keeps_its_own_speed_baseline() {
        let mut state = HashMap::new();
        let t0 = Duration::from_secs(10);
        assert_eq!(next_net_sample(&mut state, "eth0", 0, 0, t0), (0.0, 0.0));
        assert_eq!(next_net_sample(&mut state, "wlan0", 0, 0, t0), (0.0, 0.0));
        let t1 = t0 + Duration::from_secs(1);
        // 2 MB in a second on eth0; wlan0 read right after is not zeroed.
        assert_eq!(
            next_net_sample(&mut state, "eth0", 2_000_000, 0, t1),
            (2.0, 0.0)
        );
        assert_eq!(
            next_net_sample(&mut state, "wlan0", 1_000_000, 0, t1),
            (1.0, 0.0)
        );
        // Too soon: the last speed again, the baseline stays.
        let t2 = t1 + Duration::from_millis(100);
        assert_eq!(
            next_net_sample(&mut state, "eth0", 2_000_000, 0, t2),
            (2.0, 0.0)
        );
        let t3 = t1 + Duration::from_secs(2);
        assert_eq!(
            next_net_sample(&mut state, "eth0", 6_000_000, 0, t3),
            (2.0, 0.0)
        );
    }

    #[test]
    fn ip_addr_parser_extracts_interface_and_address() {
        let line = "2: wlan0    inet 192.168.1.10/24 brd 192.168.1.255 scope global wlan0";
        assert_eq!(
            parse_ip_addr_line(line),
            Some(("wlan0".to_string(), "192.168.1.10/24".to_string()))
        );
    }

    #[test]
    fn ip_addr_output_merges_by_family() {
        let mut addresses = HashMap::new();
        merge_ip_addr_output(
            &mut addresses,
            "2: wlan0    inet 192.168.1.10/24 scope global wlan0",
            AddressFamily::Ipv4,
        );
        merge_ip_addr_output(
            &mut addresses,
            "2: wlan0    inet6 fe80::1/64 scope link",
            AddressFamily::Ipv6,
        );

        let wlan0 = addresses.get("wlan0").unwrap();
        assert_eq!(wlan0.ipv4, vec!["192.168.1.10/24"]);
        assert_eq!(wlan0.ipv6, vec!["fe80::1/64"]);
    }

    #[test]
    fn nmcli_wifi_parser_extracts_networks() {
        let saved: HashSet<String> = ["Home".to_string()].into_iter().collect();
        let networks = parse_nmcli_wifi_list(
            "*:Home:87:WPA2\n :Cafe:42:\n :Home:55:WPA2\n ::10:WPA1\n",
            &saved,
        );

        assert_eq!(
            networks,
            vec![
                // Active first, deduped (Home kept strongest signal), then by signal.
                WifiNetworkSnapshot {
                    ssid: "Home".to_string(),
                    signal_percent: Some(87),
                    security: Some("WPA2".to_string()),
                    active: true,
                    saved: true,
                },
                WifiNetworkSnapshot {
                    ssid: "Cafe".to_string(),
                    signal_percent: Some(42),
                    security: None,
                    active: false,
                    saved: false,
                },
            ]
        );
    }

    #[test]
    fn nmcli_failure_message_keeps_the_last_error_line() {
        assert_eq!(
            nmcli_failure_message(
                "Error: Device '__nope__' not found.\nError: not all devices found.\n",
                Some(10)
            ),
            "not all devices found."
        );
        assert_eq!(
            nmcli_failure_message("Error: Secrets were required, but not provided.\n", Some(0)),
            "Secrets were required, but not provided."
        );
        assert_eq!(nmcli_failure_message("", None), "nmcli was stopped");
        assert_eq!(
            nmcli_failure_message("", Some(4)),
            "nmcli exited with code 4"
        );
    }

    #[test]
    fn only_an_activated_connection_is_success() {
        let soon = Duration::from_secs(1);
        let at = |state| activation(ActiveState::State(state), soon);
        assert_eq!(at(2), Activation::Connected);
        for state in [0, 1, 3] {
            assert_eq!(at(state), Activation::Waiting, "{state}");
        }
        assert_eq!(at(4), Activation::Failed);
        assert_eq!(activation(ActiveState::Gone, soon), Activation::Failed);
        assert_eq!(
            activation(ActiveState::Unreadable, soon),
            Activation::Waiting
        );
    }

    #[test]
    fn an_attempt_that_never_ends_times_out() {
        for seen in [ActiveState::State(1), ActiveState::Unreadable] {
            assert_eq!(activation(seen, ACTIVATION_TIMEOUT), Activation::TimedOut);
        }
        assert_eq!(
            activation(ActiveState::State(2), ACTIVATION_TIMEOUT),
            Activation::Connected
        );
    }

    #[test]
    fn only_a_secrets_reason_blames_the_password() {
        assert!(password_rejected(&[0, 7, 0], &[]));
        assert!(password_rejected(&[], &[9]));
        assert!(password_rejected(&[], &[10]));
        // 9 is SUPPLICANT_CONFIG_FAILED on a device, 7 a VPN timeout on a
        // connection.
        assert!(!password_rejected(&[0, 8, 9, 11], &[3, 7]));
    }

    #[test]
    fn still_waiting_for_a_secret_at_the_timeout_is_a_rejected_password() {
        use Activation::{Failed, TimedOut};
        let password = WifiConnectError::Password;
        assert_eq!(attempt_error(TimedOut, true, false, true), password);
        assert_eq!(attempt_error(Failed, true, true, false), password);
        for (outcome, takes, rejected, waiting) in [
            (TimedOut, true, false, false),
            (TimedOut, false, false, true),
            (Failed, true, false, true),
            (Failed, false, true, false),
        ] {
            assert_ne!(attempt_error(outcome, takes, rejected, waiting), password);
        }
    }

    #[test]
    #[cfg(feature = "desktop")]
    fn a_new_password_changes_only_the_password() {
        use glib::prelude::ToVariant;
        let section = |entries: &[(&str, &str)]| {
            entries
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_variant()))
                .collect::<HashMap<_, _>>()
        };
        let security = "802-11-wireless-security".to_string();
        let settings = nm_dbus::Settings::from([
            ("connection".to_string(), section(&[("id", "Home")])),
            (security.clone(), section(&[("key-mgmt", "wpa-psk")])),
        ]);
        let secrets = nm_dbus::Settings::from([(
            security.clone(),
            section(&[("psk", "old"), ("leap-password", "kept")]),
        )]);
        let (original, changed) = nm_dbus::with_password(settings, secrets, "new");
        assert_eq!(original[&security]["psk"], "old".to_variant());
        assert_eq!(changed[&security]["psk"], "new".to_variant());
        for profile in [&original, &changed] {
            assert_eq!(profile[&security]["key-mgmt"], "wpa-psk".to_variant());
            assert_eq!(profile[&security]["leap-password"], "kept".to_variant());
            assert_eq!(profile["connection"]["id"], "Home".to_variant());
        }
    }

    #[test]
    fn the_profile_that_last_worked_is_preferred() {
        let profile = |path: &str, ssid: &str, timestamp| WifiProfile {
            path: path.to_string(),
            ssid: ssid.to_string(),
            timestamp,
            takes_password: true,
        };
        let profiles = vec![
            profile("/1", "Office", 10),
            profile("/2", "Office", 20),
            profile("/3", "Home", 30),
        ];
        assert_eq!(
            preferred_profile(profiles.clone(), "Office").map(|p| p.path),
            Some("/2".to_string())
        );
        assert_eq!(preferred_profile(profiles, "Cafe"), None);
    }

    #[test]
    fn nmcli_active_connection_parser_filters_vpn() {
        let vpns = parse_nmcli_active_vpn_connections("Home:wifi\nWork VPN:vpn\nwg0:wireguard\n");

        assert_eq!(
            vpns,
            vec![
                VpnConnectionSnapshot {
                    name: "Work VPN".to_string(),
                    kind: "vpn".to_string(),
                },
                VpnConnectionSnapshot {
                    name: "wg0".to_string(),
                    kind: "wireguard".to_string(),
                },
            ]
        );
    }

    #[test]
    fn resolv_conf_parser_extracts_nameservers() {
        let servers = parse_resolv_conf_nameservers(
            "\
# Generated
nameserver 1.1.1.1
search lan
nameserver 2001:4860:4860::8888
",
        );

        assert_eq!(
            servers,
            vec!["1.1.1.1".to_string(), "2001:4860:4860::8888".to_string()]
        );
    }

    #[test]
    fn parse_security_flags_identifies_wpa_versions() {
        assert_eq!(parse_security_flags(0, 0, 0x400), Some("WPA3".to_string()));
        assert_eq!(parse_security_flags(3, 0, 392), Some("WPA2".to_string()));
        assert_eq!(parse_security_flags(0, 1, 0), Some("WPA1".to_string()));
        assert_eq!(parse_security_flags(1, 0, 0), Some("WEP".to_string()));
        assert_eq!(parse_security_flags(0, 0, 0), None);
    }

    #[test]
    fn network_snapshot_produces_consistent_results() {
        let snapshot = network_snapshot();
        for iface in &snapshot.interfaces {
            assert!(!iface.name.is_empty());
        }
    }

    #[test]
    #[cfg(feature = "desktop")]
    fn nm_dbus_queries_without_panic() {
        let _ = nm_dbus::read_vpn_connections();
        let _ = nm_dbus::read_wifi_profiles();
        let _ = nm_dbus::read_wifi_networks(&HashSet::new());
    }

    #[test]
    #[cfg(feature = "desktop")]
    fn a_wifi_profile_is_known_by_its_ssid_not_its_name() {
        use glib::Variant;
        use glib::prelude::ToVariant;
        let profile = |kind: &str, id: &str, ssid: &[u8], mode: &str| {
            let mut connection: HashMap<String, Variant> = HashMap::new();
            connection.insert("type".into(), kind.to_variant());
            connection.insert("id".into(), id.to_variant());
            connection.insert("timestamp".into(), 7u64.to_variant());
            let mut wireless: HashMap<String, Variant> = HashMap::new();
            wireless.insert("ssid".into(), ssid.to_vec().to_variant());
            wireless.insert("mode".into(), mode.to_variant());
            let mut security: HashMap<String, Variant> = HashMap::new();
            security.insert("key-mgmt".into(), "wpa-psk".to_variant());
            let mut settings: HashMap<String, HashMap<String, Variant>> = HashMap::new();
            settings.insert("connection".into(), connection);
            settings.insert("802-11-wireless".into(), wireless);
            settings.insert("802-11-wireless-security".into(), security);
            settings.to_variant()
        };
        let found = nm_dbus::wifi_profile(
            "/p",
            &profile("802-11-wireless", "Office 2", b"Office", "infrastructure"),
        )
        .expect("a client profile");
        assert_eq!(found.ssid, "Office");
        assert_eq!(found.timestamp, 7);
        assert!(found.takes_password);
        for other in [
            profile("802-3-ethernet", "eno1", b"", "infrastructure"),
            profile("802-11-wireless", "Hotspot", b"Office", "ap"),
        ] {
            assert_eq!(nm_dbus::wifi_profile("/p", &other), None);
        }
    }

    #[test]
    #[cfg(feature = "desktop")]
    fn a_malformed_wifi_profile_is_ignored() {
        for text in [
            "()",
            "uint32 5",
            "'connection'",
            "[1]",
            "[('connection',)]",
            "{'connection': 'text'}",
            "{'connection': {'type': 'unboxed'}}",
        ] {
            let settings = glib::Variant::parse(None, text).expect("valid GVariant text");
            assert_eq!(nm_dbus::wifi_profile("/p", &settings), None, "{text}");
        }
    }

    #[test]
    fn primary_interface_prefers_the_one_that_is_up() {
        let iface = |name: &str, state: &str| NetworkInterfaceSnapshot {
            name: name.to_string(),
            state: state.to_string(),
            is_wireless: false,
            mac_address: None,
            ipv4_addresses: Vec::new(),
            ipv6_addresses: Vec::new(),
        };
        let snapshot = |interfaces: Vec<NetworkInterfaceSnapshot>| NetworkSnapshot {
            interfaces,
            ..NetworkSnapshot::default()
        };

        assert_eq!(
            primary_interface_name(&snapshot(vec![
                iface("lo", "unknown"),
                iface("wlan0", "down"),
                iface("enp3s0", "up"),
            ]))
            .as_deref(),
            Some("enp3s0")
        );
        assert_eq!(
            primary_interface_name(&snapshot(vec![
                iface("lo", "unknown"),
                iface("wlan0", "down")
            ]))
            .as_deref(),
            Some("wlan0"),
            "a link that is down still beats no interface at all"
        );
        assert_eq!(
            primary_interface_name(&snapshot(vec![iface("lo", "unknown")])),
            None,
            "loopback alone is not an interface to report"
        );
    }
}
