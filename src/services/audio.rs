use std::process::Command;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioSnapshot {
    pub output: Option<AudioDeviceSnapshot>,
    pub input: Option<AudioDeviceSnapshot>,
    pub streams: Vec<AudioStreamSnapshot>,
    /// All available output (sink) devices, default flagged.
    pub output_devices: Vec<AudioDeviceOption>,
    /// All available input (source) devices, default flagged.
    pub input_devices: Vec<AudioDeviceOption>,
}

/// A selectable audio device (sink or source) from `wpctl status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceOption {
    pub id: Option<u32>,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceSnapshot {
    pub name: Option<String>,
    pub volume_percent: u8,
    pub muted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioStreamSnapshot {
    pub id: Option<u32>,
    pub name: String,
    pub volume_percent: Option<u8>,
    pub muted: bool,
}

pub fn audio_snapshot() -> AudioSnapshot {
    let status = read_wpctl_status().unwrap_or_default();
    AudioSnapshot {
        output: read_wpctl_volume("@DEFAULT_AUDIO_SINK@").map(|mut device| {
            device.name = parse_wpctl_status_default_name(&status, "Sinks");
            device
        }),
        input: read_wpctl_volume("@DEFAULT_AUDIO_SOURCE@").map(|mut device| {
            device.name = parse_wpctl_status_default_name(&status, "Sources");
            device
        }),
        streams: parse_wpctl_streams(&status),
        output_devices: parse_wpctl_status_devices(&status, "Sinks"),
        input_devices: parse_wpctl_status_devices(&status, "Sources"),
    }
}

/// Parse all device rows under a `wpctl status` section (e.g. "Sinks" /
/// "Sources"), flagging the default one (marked with `*`).
fn parse_wpctl_status_devices(output: &str, section: &str) -> Vec<AudioDeviceOption> {
    let mut devices = Vec::new();
    let mut in_audio = false;
    let mut in_section = false;

    for line in output.lines() {
        // Top-level headers ("Audio", "Video", …) sit flush-left. `wpctl status`
        // repeats Sinks/Sources under Video, so scope strictly to the Audio tree.
        if !line.is_empty() && !line.starts_with(|c: char| c.is_whitespace()) {
            in_audio = line.trim() == "Audio";
            in_section = false;
            continue;
        }

        let trimmed = clean_wpctl_tree_prefix(line);
        if trimmed.ends_with(':') {
            in_section = in_audio && trimmed.trim_end_matches(':') == section;
            continue;
        }

        if !in_section || trimmed.is_empty() || !trimmed.contains('.') {
            continue;
        }

        let is_default = trimmed.starts_with('*');
        if let Some((id, name, _, _)) = parse_wpctl_node_line(trimmed) {
            devices.push(AudioDeviceOption {
                id,
                name,
                is_default,
            });
        }
    }

    devices
}

/// Run `wpctl` under the helper-tool deadline: a hung PipeWire session must not
/// stall the poller or the volume keys (C18).
fn wpctl_output(args: &[&str]) -> Option<crate::process::CappedRun> {
    crate::process::run_tool(
        Command::new("wpctl").args(args),
        crate::process::TOOL_TIMEOUT,
    )
    .ok()
}

fn read_wpctl_status() -> Option<String> {
    let output = wpctl_output(&["status"])?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A volume key or command (O2): `zeshicast-gtk --volume +5|-5|40|mute`,
/// `--mic-mute`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeRequest {
    Up(u8),
    Down(u8),
    Set(u8),
    ToggleMute,
    ToggleMicMute,
}

/// Highest volume a request can reach, in percent; `volume_max` may allow
/// PipeWire's boost up to 150.
pub const DEFAULT_VOLUME_MAX: u8 = 100;

impl VolumeRequest {
    /// `--volume <value>` / `--mic-mute` from a command line.
    pub fn from_args(args: &[String]) -> Option<Result<Self, String>> {
        if args.iter().any(|arg| arg == "--mic-mute") {
            return Some(Ok(Self::ToggleMicMute));
        }
        let position = args.iter().position(|arg| arg == "--volume")?;
        let usage = "usage: --volume +N | -N | N | mute (N in percent, 1-150)";
        let Some(value) = args.get(position + 1) else {
            return Some(Err(usage.to_string()));
        };
        if value == "mute" {
            return Some(Ok(Self::ToggleMute));
        }
        let (sign, digits) = match value.as_bytes().first() {
            Some(b'+') => (Some(true), &value[1..]),
            Some(b'-') => (Some(false), &value[1..]),
            _ => (None, value.as_str()),
        };
        let Ok(amount) = digits.trim_end_matches('%').parse::<u8>() else {
            return Some(Err(usage.to_string()));
        };
        if amount > 150 || (sign.is_some() && amount == 0) {
            return Some(Err(usage.to_string()));
        }
        Some(Ok(match sign {
            Some(true) => Self::Up(amount),
            Some(false) => Self::Down(amount),
            None => Self::Set(amount),
        }))
    }

    /// The `wpctl` calls that carry it out, in order. Raising the volume
    /// unmutes first, as GNOME does; `max` caps it (`wpctl -l`).
    pub fn wpctl_calls(&self, max: u8) -> Vec<Vec<String>> {
        let sink = "@DEFAULT_AUDIO_SINK@".to_string();
        let limit = format!("{:.2}", f64::from(max.clamp(1, 150)) / 100.0);
        let set = |value: String| {
            vec![
                "set-volume".to_string(),
                "-l".to_string(),
                limit.clone(),
                sink.clone(),
                value,
            ]
        };
        let unmute = vec!["set-mute".to_string(), sink.clone(), "0".to_string()];
        match *self {
            Self::Up(step) => vec![unmute, set(format!("{step}%+"))],
            Self::Down(step) => vec![set(format!("{step}%-"))],
            Self::Set(value) => vec![unmute, set(format!("{}%", value.min(max)))],
            Self::ToggleMute => vec![vec!["set-mute".to_string(), sink, "toggle".to_string()]],
            Self::ToggleMicMute => vec![vec![
                "set-mute".to_string(),
                "@DEFAULT_AUDIO_SOURCE@".to_string(),
                "toggle".to_string(),
            ]],
        }
    }

    /// Whose level to show afterwards.
    pub fn target(&self) -> &'static str {
        match self {
            Self::ToggleMicMute => "@DEFAULT_AUDIO_SOURCE@",
            _ => "@DEFAULT_AUDIO_SINK@",
        }
    }
}

/// The volume after moving `current` by `delta` percent, kept within
/// `0..=max` (`max` itself within PipeWire's 1..=150).
pub fn target_volume(current: u8, delta: i16, max: u8) -> u8 {
    let max = i16::from(max.clamp(1, 150));
    (i16::from(current) + delta).clamp(0, max) as u8
}

/// `volume_max` from the global preferences; the default when it is absent
/// or not a number.
pub fn volume_max_from_preferences(preferences: &std::collections::HashMap<String, String>) -> u8 {
    preferences
        .get("volume_max")
        .and_then(|value| value.trim().parse::<u8>().ok())
        .map_or(DEFAULT_VOLUME_MAX, |max| max.clamp(1, 150))
}

/// Last `volume_max` a worker read from disk (0 = not read yet). The main
/// thread predicts the OSD level from it instead of reading the preferences
/// file on a key press (R4.3).
static CACHED_VOLUME_MAX: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn cached_volume_max() -> Option<u8> {
    match CACHED_VOLUME_MAX.load(std::sync::atomic::Ordering::Relaxed) {
        0 => None,
        max => Some(max),
    }
}

pub fn remember_volume_max(max: u8) {
    CACHED_VOLUME_MAX.store(max.clamp(1, 150), std::sync::atomic::Ordering::Relaxed);
}

impl VolumeRequest {
    /// The level `self` should lead to, worked out from the last known
    /// `current` without touching `wpctl`: what the OSD shows at once, before
    /// the real answer arrives.
    pub fn predict(&self, current: &AudioDeviceSnapshot, max: u8) -> AudioDeviceSnapshot {
        let mut next = current.clone();
        match *self {
            Self::Up(step) => {
                next.volume_percent = target_volume(current.volume_percent, i16::from(step), max);
                next.muted = false;
            }
            Self::Down(step) => {
                next.volume_percent = target_volume(current.volume_percent, -i16::from(step), max);
            }
            Self::Set(value) => {
                next.volume_percent = target_volume(value, 0, max);
                next.muted = false;
            }
            Self::ToggleMute | Self::ToggleMicMute => next.muted = !current.muted,
        }
        next
    }

    /// The device of `snapshot` this request acts on.
    pub fn device_in<'a>(&self, snapshot: &'a AudioSnapshot) -> Option<&'a AudioDeviceSnapshot> {
        match self {
            Self::ToggleMicMute => snapshot.input.as_ref(),
            _ => snapshot.output.as_ref(),
        }
    }
}

/// Carry out `request` and read the resulting level back; `None` when
/// `wpctl` failed.
pub fn apply_volume_request(request: VolumeRequest, max: u8) -> Option<AudioDeviceSnapshot> {
    for call in request.wpctl_calls(max) {
        let call: Vec<&str> = call.iter().map(String::as_str).collect();
        let output = wpctl_output(&call)?;
        if !output.status.success() {
            return None;
        }
    }
    read_wpctl_volume(request.target())
}

/// Flip mute on `target` under the helper-tool deadline.
pub fn toggle_mute(target: &str) -> Result<(), String> {
    match wpctl_output(&["set-mute", target, "toggle"]) {
        Some(output) if output.status.success() => Ok(()),
        Some(output) => Err(format!("wpctl {}", output.status)),
        None => Err("wpctl did not answer".to_string()),
    }
}

/// The level of `@DEFAULT_AUDIO_SINK@` / `@DEFAULT_AUDIO_SOURCE@`.
pub(crate) fn read_default_volume(target: &str) -> Option<AudioDeviceSnapshot> {
    read_wpctl_volume(target)
}

fn read_wpctl_volume(target: &str) -> Option<AudioDeviceSnapshot> {
    let output = wpctl_output(&["get-volume", target])?;
    if !output.status.success() {
        return None;
    }
    parse_wpctl_volume(&String::from_utf8_lossy(&output.stdout))
}

fn parse_wpctl_volume(output: &str) -> Option<AudioDeviceSnapshot> {
    let mut volume = None;
    let mut muted = false;

    for part in output.split_whitespace() {
        if part.eq_ignore_ascii_case("[MUTED]") {
            muted = true;
        } else if volume.is_none() {
            volume = part.parse::<f32>().ok();
        }
    }

    let volume = volume?;
    let volume_percent = (volume * 100.0).round().clamp(0.0, 150.0) as u8;
    Some(AudioDeviceSnapshot {
        name: None,
        volume_percent,
        muted,
    })
}

/// The lines of `wpctl status` inside its top-level "Audio" tree. Headers
/// ("Audio", "Video", "Settings") sit flush-left, and Video repeats Sinks,
/// Sources and Streams (a webcam, a screen cast) that are not audio.
fn wpctl_audio_lines(output: &str) -> impl Iterator<Item = &str> {
    let mut in_audio = false;
    output.lines().filter(move |line| {
        if !line.is_empty() && !line.starts_with(|c: char| c.is_whitespace()) {
            in_audio = line.trim() == "Audio";
            return false;
        }
        in_audio
    })
}

fn parse_wpctl_status_default_name(output: &str, section: &str) -> Option<String> {
    let mut in_section = false;

    for line in wpctl_audio_lines(output) {
        let trimmed = clean_wpctl_tree_prefix(line);
        if trimmed.ends_with(':') {
            in_section = trimmed.trim_end_matches(':') == section;
            continue;
        }

        // The default's marker leads the row; a `*` in a device's name is not one.
        if in_section && trimmed.starts_with('*') {
            return parse_wpctl_node_line(trimmed).map(|(_, name, _, _)| name);
        }
    }

    None
}

fn parse_wpctl_streams(output: &str) -> Vec<AudioStreamSnapshot> {
    let mut streams: Vec<(usize, AudioStreamSnapshot)> = Vec::new();
    let mut in_streams = false;

    for line in wpctl_audio_lines(output) {
        let trimmed = clean_wpctl_tree_prefix(line);
        if trimmed.ends_with(':') {
            in_streams = trimmed.trim_end_matches(':') == "Streams";
            continue;
        }

        if !in_streams || trimmed.is_empty() || !trimmed.contains('.') {
            continue;
        }

        if let Some((id, name, volume_percent, muted)) = parse_wpctl_node_line(trimmed) {
            // The column of the dot after the id: ids are right-aligned, so
            // it gives the depth whatever their width.
            let depth = line.chars().take_while(|c| *c != '.').count();
            streams.push((
                depth,
                AudioStreamSnapshot {
                    id,
                    name,
                    volume_percent,
                    muted,
                },
            ));
        }
    }

    // Each stream is followed by its port links, one level deeper.
    let top = streams.iter().map(|(depth, _)| *depth).min();
    streams
        .into_iter()
        .filter(|(depth, _)| Some(*depth) == top)
        .map(|(_, stream)| stream)
        .collect()
}

fn parse_wpctl_node_line(line: &str) -> Option<(Option<u32>, String, Option<u8>, bool)> {
    let cleaned = clean_wpctl_tree_prefix(line).trim_start_matches('*').trim();
    let (id_part, rest) = cleaned.split_once('.')?;
    let id = id_part.trim().parse().ok();
    let muted = rest.contains("[MUTED]");
    let volume_percent = rest
        .split("[vol:")
        .nth(1)
        .and_then(|tail| tail.split(']').next())
        .and_then(|value| value.trim().parse::<f32>().ok())
        .map(|value| (value * 100.0).round().clamp(0.0, 150.0) as u8);
    let name = rest
        .split("[vol:")
        .next()
        .unwrap_or(rest)
        .trim()
        .trim_end_matches('*')
        .trim()
        .to_string();

    (!name.is_empty()).then_some((id, name, volume_percent, muted))
}

fn clean_wpctl_tree_prefix(line: &str) -> &str {
    line.trim()
        .trim_start_matches(['│', '├', '└', '─', ' '])
        .trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    fn device(volume_percent: u8, muted: bool) -> AudioDeviceSnapshot {
        AudioDeviceSnapshot {
            name: None,
            volume_percent,
            muted,
        }
    }

    #[test]
    fn target_volume_stays_within_zero_and_max() {
        assert_eq!(target_volume(50, 5, 100), 55);
        assert_eq!(target_volume(98, 5, 100), 100);
        assert_eq!(target_volume(3, -5, 100), 0);
        assert_eq!(target_volume(100, 10, 150), 110);
        assert_eq!(
            target_volume(0, 255, 255),
            150,
            "max itself is capped at 150"
        );
    }

    #[test]
    fn predicted_levels_match_what_wpctl_would_do() {
        let current = device(40, true);
        assert_eq!(
            VolumeRequest::Up(5).predict(&current, 100),
            device(45, false)
        );
        assert_eq!(
            VolumeRequest::Down(5).predict(&current, 100),
            device(35, true)
        );
        assert_eq!(
            VolumeRequest::Set(130).predict(&current, 100),
            device(100, false)
        );
        assert_eq!(
            VolumeRequest::ToggleMute.predict(&current, 100),
            device(40, false)
        );
        assert_eq!(
            VolumeRequest::ToggleMicMute.predict(&device(70, false), 100),
            device(70, true)
        );
    }

    #[test]
    fn requests_read_the_device_they_act_on() {
        let snapshot = AudioSnapshot {
            output: Some(device(10, false)),
            input: Some(device(20, false)),
            ..AudioSnapshot::default()
        };
        assert_eq!(
            VolumeRequest::Up(5)
                .device_in(&snapshot)
                .map(|d| d.volume_percent),
            Some(10)
        );
        assert_eq!(
            VolumeRequest::ToggleMicMute
                .device_in(&snapshot)
                .map(|d| d.volume_percent),
            Some(20)
        );
    }

    #[test]
    fn volume_max_comes_from_preferences_with_a_default() {
        let mut preferences = std::collections::HashMap::new();
        assert_eq!(volume_max_from_preferences(&preferences), 100);
        preferences.insert("volume_max".to_string(), " 130 ".to_string());
        assert_eq!(volume_max_from_preferences(&preferences), 130);
        preferences.insert("volume_max".to_string(), "loud".to_string());
        assert_eq!(volume_max_from_preferences(&preferences), 100);
        preferences.insert("volume_max".to_string(), "200".to_string());
        assert_eq!(volume_max_from_preferences(&preferences), 150);
    }

    #[test]
    fn volume_requests_parse_from_the_command_line() {
        let parse = |list: &[&str]| VolumeRequest::from_args(&args(list));
        assert_eq!(
            parse(&["z", "--volume", "+5"]),
            Some(Ok(VolumeRequest::Up(5)))
        );
        assert_eq!(
            parse(&["z", "--volume", "-10%"]),
            Some(Ok(VolumeRequest::Down(10)))
        );
        assert_eq!(
            parse(&["z", "--volume", "40"]),
            Some(Ok(VolumeRequest::Set(40)))
        );
        assert_eq!(
            parse(&["z", "--volume", "mute"]),
            Some(Ok(VolumeRequest::ToggleMute))
        );
        assert_eq!(
            parse(&["z", "--mic-mute"]),
            Some(Ok(VolumeRequest::ToggleMicMute))
        );
        for bad in [
            &["z", "--volume"][..],
            &["z", "--volume", "loud"],
            &["z", "--volume", "+0"],
            &["z", "--volume", "200"],
        ] {
            assert!(matches!(parse(bad), Some(Err(_))), "{bad:?}");
        }
        assert_eq!(parse(&["z", "--toggle"]), None);
    }

    #[test]
    fn volume_requests_become_capped_wpctl_calls() {
        let joined = |request: VolumeRequest, max: u8| {
            request
                .wpctl_calls(max)
                .into_iter()
                .map(|call| call.join(" "))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            joined(VolumeRequest::Up(5), 100),
            vec![
                "set-mute @DEFAULT_AUDIO_SINK@ 0",
                "set-volume -l 1.00 @DEFAULT_AUDIO_SINK@ 5%+"
            ]
        );
        assert_eq!(
            joined(VolumeRequest::Down(5), 150),
            vec!["set-volume -l 1.50 @DEFAULT_AUDIO_SINK@ 5%-"]
        );
        assert_eq!(
            joined(VolumeRequest::Set(120), 100)[1],
            "set-volume -l 1.00 @DEFAULT_AUDIO_SINK@ 100%",
            "a set above the cap is the cap"
        );
        assert_eq!(
            joined(VolumeRequest::ToggleMicMute, 100),
            vec!["set-mute @DEFAULT_AUDIO_SOURCE@ toggle"]
        );
        assert_eq!(
            VolumeRequest::ToggleMicMute.target(),
            "@DEFAULT_AUDIO_SOURCE@"
        );
    }

    #[test]
    fn wpctl_parser_extracts_volume() {
        assert_eq!(
            parse_wpctl_volume("Volume: 0.65\n"),
            Some(AudioDeviceSnapshot {
                name: None,
                volume_percent: 65,
                muted: false,
            })
        );
    }

    #[test]
    fn wpctl_parser_extracts_mute_state() {
        assert_eq!(
            parse_wpctl_volume("Volume: 0.42 [MUTED]\n"),
            Some(AudioDeviceSnapshot {
                name: None,
                volume_percent: 42,
                muted: true,
            })
        );
    }

    #[test]
    fn wpctl_status_parser_enumerates_all_devices() {
        let output = r#"
Audio
 ├─ Sinks:
 │  *   48. Creative Stage SE Pro [vol: 0.60]
 │      50. HDMI Output [vol: 0.40]
 ├─ Sources:
 │  *   49. fifine Microphone Pro [vol: 1.00]
 └─ Streams:
        73. Zed [vol: 0.42]
Video
 ├─ Sinks:
 ├─ Sources:
 │  *   87. Web-camera DQ5MF3F1 (V4L2)
"#;

        let sinks = parse_wpctl_status_devices(output, "Sinks");
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0].name, "Creative Stage SE Pro");
        assert!(sinks[0].is_default);
        assert_eq!(sinks[0].id, Some(48));
        assert_eq!(sinks[1].name, "HDMI Output");
        assert!(!sinks[1].is_default);

        // The Video tree's Sources (webcam) must NOT leak into audio inputs.
        let sources = parse_wpctl_status_devices(output, "Sources");
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].name, "fifine Microphone Pro");
        assert!(sources[0].is_default);
    }

    #[test]
    fn defaults_and_streams_come_from_the_audio_tree_only() {
        let output = r#"
Audio
 ├─ Sinks:
 │      48. Speakers *loud* [vol: 0.60]
 ├─ Sources:
 └─ Streams:
        73. Zed [vol: 0.42]
Video
 ├─ Sources:
 │  *   87. Web-camera (V4L2)
 └─ Streams:
        90. OBS camera
"#;
        // No default sink: a `*` inside a name is not the marker.
        assert_eq!(parse_wpctl_status_default_name(output, "Sinks"), None);
        // No default audio source: the webcam is not a microphone.
        assert_eq!(parse_wpctl_status_default_name(output, "Sources"), None);
        let streams = parse_wpctl_streams(output);
        assert_eq!(streams.len(), 1);
        assert_eq!(streams[0].name, "Zed");
    }

    #[test]
    fn wpctl_status_parser_extracts_default_names_and_streams() {
        let output = r#"
Audio
 ├─ Sinks:
 │  *   48. Creative Stage SE Pro [vol: 0.60]
 ├─ Sources:
 │  *   49. fifine Microphone Pro [vol: 1.00]
 └─ Streams:
        73. Zed [vol: 0.42]
        74. Browser [vol: 0.80] [MUTED]
"#;

        assert_eq!(
            parse_wpctl_status_default_name(output, "Sinks").as_deref(),
            Some("Creative Stage SE Pro")
        );
        assert_eq!(
            parse_wpctl_status_default_name(output, "Sources").as_deref(),
            Some("fifine Microphone Pro")
        );
        assert_eq!(
            parse_wpctl_streams(output),
            vec![
                AudioStreamSnapshot {
                    id: Some(73),
                    name: "Zed".to_string(),
                    volume_percent: Some(42),
                    muted: false,
                },
                AudioStreamSnapshot {
                    id: Some(74),
                    name: "Browser".to_string(),
                    volume_percent: Some(80),
                    muted: true,
                },
            ]
        );
    }

    /// Real `wpctl status` layout, with neutral names: every stream is
    /// followed by its port links, and ids of two and three digits align.
    #[test]
    fn port_links_are_not_streams() {
        let output = concat!(
            "Audio\n",
            " ├─ Sinks:\n",
            " │  *   60. Speakers                            [vol: 0.60]\n",
            " │  \n",
            " └─ Streams:\n",
            "        94. Player                                                      \n",
            "            111. output_FR       > Speakers:playback_AUX1\t[active]\n",
            "            115. output_FL       > Speakers:playback_AUX0\t[active]\n",
            "       102. ALSA plug-in [game]                                         \n",
            "             97. output_FL       > Speakers:playback_AUX0\t[active]\n",
            "            103. input_MONO      < Microphone:capture_AUX0\t[init]\n",
            "\n",
            "Video\n",
        );

        let streams: Vec<_> = parse_wpctl_streams(output)
            .into_iter()
            .map(|stream| (stream.id, stream.name))
            .collect();

        assert_eq!(
            streams,
            [
                (Some(94), "Player".to_string()),
                (Some(102), "ALSA plug-in [game]".to_string())
            ]
        );
    }
}
