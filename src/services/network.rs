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
/// can ask for a password only when there is none to reuse. Never reads
/// secrets: the profile settings are only asked for their SSID.
fn read_saved_wifi_ssids() -> HashSet<String> {
    #[cfg(feature = "desktop")]
    {
        if let Some(ssids) = nm_dbus::read_saved_wifi_ssids() {
            return ssids;
        }
    }
    command_stdout("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show"])
        .map(|output| parse_nmcli_saved_wifi(&output))
        .unwrap_or_default()
}

/// The Wi-Fi profile names in `nmcli -t -f NAME,TYPE connection show`.
fn parse_nmcli_saved_wifi(output: &str) -> HashSet<String> {
    output
        .lines()
        .filter_map(|line| {
            let fields = nmcli_fields(line);
            let name = fields.first()?.trim();
            let kind = fields.get(1)?.trim();
            (kind == "802-11-wireless" && !name.is_empty()).then(|| name.to_string())
        })
        .collect()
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

/// R3.4: activates `ssid`. With a password it goes through NetworkManager's
/// D-Bus API so the secret never appears in argv, in a file or in the log;
/// without one it activates the saved profile, or connects to an open network.
pub fn connect_wifi(ssid: &str, password: Option<&str>) -> Result<(), String> {
    if let Some(password) = password {
        #[cfg(feature = "desktop")]
        {
            return nm_dbus::add_and_activate_wifi(ssid, password);
        }
        #[cfg(not(feature = "desktop"))]
        {
            let _ = password;
            return Err("Wi-Fi passwords need the desktop feature".to_string());
        }
    }
    let saved = read_saved_wifi_ssids().contains(ssid);
    run_nmcli(&wifi_connect_args(ssid, saved)).map(|_| ())
}

/// The nmcli arguments for a password-less activation: pass the saved profile,
/// or join an open network. A password never travels here — it goes over
/// NetworkManager's D-Bus API so it is not visible in /proc/*/cmdline.
fn wifi_connect_args(ssid: &str, saved: bool) -> Vec<&str> {
    if saved {
        vec!["connection", "up", "id", ssid]
    } else {
        vec!["dev", "wifi", "connect", "--", ssid]
    }
}

pub fn disconnect_wifi(ssid: &str) -> Result<(), String> {
    run_nmcli(&["connection", "down", "id", ssid]).map(|_| ())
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
    use std::collections::{HashMap, HashSet};

    use glib::variant::ToVariant;

    use super::{VpnConnectionSnapshot, WifiNetworkSnapshot, parse_security_flags};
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

    /// R3.4: creates and activates a Wi-Fi connection, passing the password in
    /// the D-Bus secrets argument (never argv, never a file, never logged).
    pub fn add_and_activate_wifi(ssid: &str, password: &str) -> Result<(), String> {
        let conn = system_bus().ok_or_else(|| "NetworkManager is not reachable".to_string())?;
        let device = wifi_device_path(&conn).ok_or_else(|| "No Wi-Fi device found".to_string())?;

        let mut connection = HashMap::new();
        connection.insert("id".to_string(), ssid.to_variant());
        connection.insert("type".to_string(), "802-11-wireless".to_variant());
        connection.insert(
            "uuid".to_string(),
            glib::uuid_string_random().to_string().to_variant(),
        );
        let mut wireless = HashMap::new();
        wireless.insert("ssid".to_string(), ssid.as_bytes().to_vec().to_variant());
        wireless.insert("mode".to_string(), "infrastructure".to_variant());
        wireless.insert(
            "security".to_string(),
            "802-11-wireless-security".to_variant(),
        );
        let mut security = HashMap::new();
        security.insert("key-mgmt".to_string(), "wpa-psk".to_variant());
        security.insert("psk".to_string(), password.to_variant());
        let mut settings: HashMap<String, HashMap<String, glib::Variant>> = HashMap::new();
        settings.insert("connection".to_string(), connection);
        settings.insert("802-11-wireless".to_string(), wireless);
        settings.insert("802-11-wireless-security".to_string(), security);

        let device_path = glib::variant::ObjectPath::try_from(device.as_str())
            .map_err(|_| "NetworkManager returned an invalid device path".to_string())?;
        let specific = glib::variant::ObjectPath::try_from("/")
            .map_err(|_| "NetworkManager returned an invalid object path".to_string())?;
        let params = (settings, device_path, specific).to_variant();
        conn.call_sync(
            Some(NM_DEST),
            NM_PATH,
            NM_IFACE,
            "AddAndActivateConnection",
            Some(&params),
            None,
            gio::DBusCallFlags::NONE,
            30_000,
            gio::Cancellable::NONE,
        )
        .map(|_| ())
        .map_err(|error| error.message().to_string())
    }

    const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
    const SETTINGS_IFACE: &str = "org.freedesktop.NetworkManager.Settings";

    /// R3.4: SSIDs that already have a Wi-Fi profile. The profiles come from
    /// `Settings.ListConnections` and each one's `GetSettings`, which never
    /// includes secrets (those need `GetSecrets`, which is not called). The
    /// old `GetConnections` call does not exist, so this always fell back to
    /// spawning nmcli.
    pub fn read_saved_wifi_ssids() -> Option<HashSet<String>> {
        let conn = system_bus()?;
        let reply = conn
            .call_sync(
                Some(NM_DEST),
                SETTINGS_PATH,
                SETTINGS_IFACE,
                "ListConnections",
                None,
                None,
                gio::DBusCallFlags::NONE,
                2000,
                gio::Cancellable::NONE,
            )
            .ok()?;
        let paths = reply.try_child_value(0)?;
        let mut ssids = HashSet::new();
        for path_variant in children(&paths) {
            let Some(path) = path_variant.str() else {
                continue;
            };
            let Ok(settings) = conn.call_sync(
                Some(NM_DEST),
                path,
                SETTINGS_CONN_IFACE,
                "GetSettings",
                None,
                None,
                gio::DBusCallFlags::NONE,
                1000,
                gio::Cancellable::NONE,
            ) else {
                continue;
            };
            if let Some(profile) = settings.try_child_value(0) {
                ssids.extend(wifi_profile_names(&profile));
            }
        }
        Some(ssids)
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

    /// The names a Wi-Fi profile is matched by: its id (nmcli names profiles
    /// after the SSID, and the nmcli fallback reads the same) and its SSID.
    /// Empty for any other kind of profile.
    pub(super) fn wifi_profile_names(settings: &glib::Variant) -> Vec<String> {
        let Some(connection) = settings_section(settings, "connection") else {
            return Vec::new();
        };
        let is_wifi =
            dict_get(&connection, "type").is_some_and(|kind| kind.str() == Some("802-11-wireless"));
        if !is_wifi {
            return Vec::new();
        }
        let mut names = Vec::new();
        if let Some(id) = dict_get(&connection, "id").and_then(|id| id.str().map(str::to_string))
            && !id.is_empty()
        {
            names.push(id);
        }
        if let Some(ssid) = settings_section(settings, "802-11-wireless")
            .and_then(|wireless| dict_get(&wireless, "ssid"))
            .and_then(|ssid| ssid.get::<Vec<u8>>())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            && !ssid.is_empty()
            && !names.contains(&ssid)
        {
            names.push(ssid);
        }
        names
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

                let ssid = props
                    .get("Ssid")
                    .map(|val| {
                        let bytes: Vec<u8> =
                            children(val).filter_map(|byte| byte.get::<u8>()).collect();
                        String::from_utf8_lossy(&bytes).trim().to_string()
                    })
                    .unwrap_or_default();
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
        let saved = parse_nmcli_saved_wifi("Cafe\\: Guest:802-11-wireless\neno1:802-3-ethernet\n");
        assert_eq!(saved, HashSet::from(["Cafe: Guest".to_string()]));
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
    fn wifi_connect_args_never_carry_a_password() {
        // R3.4: passwords go through NetworkManager D-Bus, so the nmcli path
        // must stay password-free for both branches.
        for saved in [true, false] {
            let args = wifi_connect_args("Home", saved);
            assert!(
                args.iter()
                    .all(|arg| *arg != "password" && *arg != "passwd-file")
            );
            assert!(args.contains(&"Home"));
        }
        assert_eq!(
            wifi_connect_args("Home", true),
            vec!["connection", "up", "id", "Home"]
        );
        assert_eq!(
            wifi_connect_args("Cafe", false),
            vec!["dev", "wifi", "connect", "--", "Cafe"]
        );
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
        let _ = nm_dbus::read_saved_wifi_ssids();
        let _ = nm_dbus::read_wifi_networks(&HashSet::new());
    }

    #[test]
    #[cfg(feature = "desktop")]
    fn a_wifi_profile_is_known_by_its_id_and_ssid() {
        use glib::Variant;
        use glib::prelude::ToVariant;
        let profile = |kind: &str, id: &str, ssid: &[u8]| {
            let mut connection: HashMap<String, Variant> = HashMap::new();
            connection.insert("type".into(), kind.to_variant());
            connection.insert("id".into(), id.to_variant());
            let mut wireless: HashMap<String, Variant> = HashMap::new();
            wireless.insert("ssid".into(), ssid.to_vec().to_variant());
            let mut settings: HashMap<String, HashMap<String, Variant>> = HashMap::new();
            settings.insert("connection".into(), connection);
            settings.insert("802-11-wireless".into(), wireless);
            settings.to_variant()
        };
        let mut names = nm_dbus::wifi_profile_names(&profile("802-11-wireless", "Home", b"Home"));
        names.sort();
        assert_eq!(names, ["Home"]);
        let mut names =
            nm_dbus::wifi_profile_names(&profile("802-11-wireless", "Office 2", b"Office"));
        names.sort();
        assert_eq!(names, ["Office", "Office 2"]);
        assert!(nm_dbus::wifi_profile_names(&profile("802-3-ethernet", "eno1", b"")).is_empty());
    }
    #[test]
    #[cfg(feature = "desktop")]
    fn a_malformed_wifi_profile_has_no_names() {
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
            assert!(nm_dbus::wifi_profile_names(&settings).is_empty(), "{text}");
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
