use std::cell::{Cell, RefCell};

use gio::prelude::*;
use gtk::{CssProvider, STYLE_PROVIDER_PRIORITY_APPLICATION, gdk};

use crate::config::{home_dir, load_preferences_or_default};

thread_local! {
    /// The provider currently installed on the display, so a re-install
    /// replaces it instead of stacking a second stylesheet on top.
    static INSTALLED_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
    /// The last colour scheme the portal announced; wins over a fresh read.
    static PORTAL_SCHEME: Cell<Option<u32>> = const { Cell::new(None) };
    /// Keeps the portal subscription alive (and makes it a one-time setup).
    static PORTAL_WATCH: RefCell<Option<gio::SignalSubscription>> = const { RefCell::new(None) };
}

/// Put `new` in the slot and return what it held: the caller removes the old
/// value from the display before adding the new one.
fn replace_slot<T>(slot: &mut Option<T>, new: T) -> Option<T> {
    slot.replace(new)
}

pub fn install_css() {
    watch_portal_color_scheme();
    super::fonts::ensure_fonts();
    // Fonts are cosmetic: a corrupt preferences.toml must not stop the UI.
    let preferences =
        load_preferences_or_default(&home_dir().join(".config/zeshicast/preferences.toml"));
    let font_family = css_font_family(
        preferences
            .get("ui_font_family")
            .map(String::as_str)
            .unwrap_or("Outfit, Inter, Noto Sans, sans-serif"),
    );
    let font_size = preferences
        .get("ui_font_size")
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| (12..=22).contains(value))
        .unwrap_or(15);
    let density = preferences
        .get("ui_density")
        .map(String::as_str)
        .unwrap_or("compact");
    let metrics = Metrics::new(font_size, density);

    let theme = preferences
        .get("ui_theme")
        .map(String::as_str)
        .unwrap_or("system");
    apply_gtk_theme(theme);

    let is_dark = resolve_is_dark(theme);
    let palette = ThemePalette::for_theme(is_dark);
    let css = render_css(
        include_str!("../../resources/style.css"),
        &palette,
        &metrics,
        &font_family,
    );

    let provider = CssProvider::new();
    provider.load_from_data(&css);

    if let Some(display) = gdk::Display::default() {
        let old =
            INSTALLED_PROVIDER.with(|slot| replace_slot(&mut slot.borrow_mut(), provider.clone()));
        if let Some(old) = old {
            gtk::style_context_remove_provider_for_display(&display, &old);
        }
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Follow a day/night switch: the per-theme tokens are baked into the CSS, so
/// a `SettingChanged` for the colour scheme re-installs the stylesheet.
fn watch_portal_color_scheme() {
    if PORTAL_WATCH.with(|watch| watch.borrow().is_some()) {
        return;
    }
    gio::bus_get(
        gio::BusType::Session,
        gio::Cancellable::NONE,
        |connection| {
            let Ok(connection) = connection else { return };
            let subscription = connection.subscribe_to_signal(
                Some("org.freedesktop.portal.Desktop"),
                Some("org.freedesktop.portal.Settings"),
                Some("SettingChanged"),
                Some("/org/freedesktop/portal/desktop"),
                None,
                gio::DBusSignalFlags::NONE,
                |signal| {
                    if let Some(scheme) = color_scheme_from_signal(signal.parameters) {
                        PORTAL_SCHEME.with(|cell| cell.set(Some(scheme)));
                        install_css();
                    }
                },
            );
            PORTAL_WATCH.with(|watch| *watch.borrow_mut() = Some(subscription));
        },
    );
}

/// The colour scheme in a `SettingChanged (namespace, key, value)` payload,
/// `None` for any other setting.
fn color_scheme_from_signal(params: &glib::Variant) -> Option<u32> {
    let (namespace, key, value): (String, String, glib::Variant) = params.get()?;
    if namespace != "org.freedesktop.appearance" || key != "color-scheme" {
        return None;
    }
    value.as_variant().unwrap_or(value).get::<u32>()
}

// Per-theme tokens, [dark, light]. scripts/contrast-check.py parses these
// constants: every text token must stay >= 4.5:1 on the base, selected and
// card surfaces in both themes. Dark uses vibrant tones, light deep ones.
const SEMANTIC_COLORS: [(&str, &str, &str); 2] = [
    ("#F5A623", "#4BD98A", "#FF867B"),
    ("#A14A08", "#137537", "#C81E1E"),
];
/// Direction C (2026-12-20): the launcher has its own surface and foreground
/// instead of the GTK theme's, so both themes look the same on any desktop.
const WINDOW_BG: [&str; 2] = ["#1B1B1E", "#F7F7F8"];
const WINDOW_FG: [&str; 2] = ["#ECECEE", "#1C1C1F"];
/// The one warm accent: the primary-action keycap, the focused card, an
/// enabled switch, the play button. Light uses a deeper amber so a chart line
/// still stands out on the light surface.
const ACCENT: [&str; 2] = ["#F5A524", "#D98200"];
/// The accent as text (a connected network, the mode badge): the light
/// accent fill is too pale to read as text, so text takes a deep brown-amber.
const ACCENT_TEXT: [&str; 2] = ["#F5A524", "#8A4F00"];
/// Secondary and tertiary text are alphas over the window foreground. Light
/// needs more opacity than dark for the same contrast against its surfaces.
const FG_SECONDARY_ALPHA: [&str; 2] = ["0.68", "0.80"];
const FG_TERTIARY_ALPHA: [&str; 2] = ["0.56", "0.72"];
/// Text on an `@accent_color` fill: the amber is light in both themes.
const ON_ACCENT: [&str; 2] = ["#1C1404", "#1C1404"];
/// The selected row's soft pill: neutral, no leading stripe (direction C).
const SELECTED_ALPHA: [&str; 2] = ["0.08", "0.07"];
/// The one fill step over the window (cards, tiles, controls): never nested.
const FILL_ALPHA: [&str; 2] = ["0.045", "0.055"];
/// Drop shadows under the OSD cards: a light surface needs far less.
const SHADOW_ALPHA: [&str; 2] = ["0.45", "0.18"];
/// The unfilled part of a slider: at least 3:1 against the surface (a
/// non-text control part), which a light surface needs far more alpha for.
const TROUGH_ALPHA: [&str; 2] = ["0.40", "0.58"];

#[derive(Debug, PartialEq, Eq)]
struct ThemePalette {
    window_bg: &'static str,
    window_fg: &'static str,
    accent: &'static str,
    accent_text: &'static str,
    amber: &'static str,
    green: &'static str,
    red: &'static str,
    on_accent: &'static str,
    fg_secondary_alpha: &'static str,
    fg_tertiary_alpha: &'static str,
    selected_alpha: &'static str,
    fill_alpha: &'static str,
    shadow_alpha: &'static str,
    trough_alpha: &'static str,
}

impl ThemePalette {
    fn for_theme(is_dark: bool) -> Self {
        let i = if is_dark { 0 } else { 1 };
        let (amber, green, red) = SEMANTIC_COLORS[i];
        Self {
            window_bg: WINDOW_BG[i],
            window_fg: WINDOW_FG[i],
            accent: ACCENT[i],
            accent_text: ACCENT_TEXT[i],
            amber,
            green,
            red,
            on_accent: ON_ACCENT[i],
            fg_secondary_alpha: FG_SECONDARY_ALPHA[i],
            fg_tertiary_alpha: FG_TERTIARY_ALPHA[i],
            selected_alpha: SELECTED_ALPHA[i],
            fill_alpha: FILL_ALPHA[i],
            shadow_alpha: SHADOW_ALPHA[i],
            trough_alpha: TROUGH_ALPHA[i],
        }
    }
}

/// Type sizes and row geometry from the font-size and density preferences.
/// The type scale is 11/13/15/17 at the default 15px body (docs/DESIGN.md):
/// secondary text two steps below the body, never under the 11px floor.
#[derive(Debug, PartialEq, Eq)]
struct Metrics {
    font_size: u32,
    subtitle_size: u32,
    search_size: u32,
    panel_title_size: u32,
    /// R7.2: rows are 44px (compact) or 52px (comfortable) tall, labels carry
    /// no min-height of their own, and the vertical padding follows density.
    row_height: u32,
    row_padding: u32,
}

impl Metrics {
    /// GTK's `min-height` excludes padding, so the CSS value is the row
    /// height minus the padding above and below.
    fn row_min_height(&self) -> u32 {
        self.row_height - 2 * self.row_padding
    }

    fn new(font_size: u32, density: &str) -> Self {
        let comfortable = density == "comfortable";
        Self {
            font_size,
            subtitle_size: font_size.saturating_sub(2).max(11),
            search_size: font_size + 2,
            panel_title_size: font_size.saturating_sub(2).max(11),
            row_height: if comfortable { 52 } else { 44 },
            row_padding: if comfortable { 5 } else { 2 },
        }
    }
}

/// The stylesheet with every `__TOKEN__` replaced for one theme and size.
fn render_css(
    template: &str,
    palette: &ThemePalette,
    metrics: &Metrics,
    font_family: &str,
) -> String {
    let dashboard_clock_size = 72u32;
    template
        .replace("__WINDOW_BG__", palette.window_bg)
        .replace("__WINDOW_FG__", palette.window_fg)
        .replace("__ACCENT_TEXT__", palette.accent_text)
        .replace("__ACCENT__", palette.accent)
        .replace("__FILL_ALPHA__", palette.fill_alpha)
        .replace("__COLOR_AMBER__", palette.amber)
        .replace("__COLOR_GREEN__", palette.green)
        .replace("__COLOR_RED__", palette.red)
        .replace("__COLOR_ON_ACCENT__", palette.on_accent)
        .replace("__FG_SECONDARY_ALPHA__", palette.fg_secondary_alpha)
        .replace("__FG_TERTIARY_ALPHA__", palette.fg_tertiary_alpha)
        .replace("__SELECTED_ALPHA__", palette.selected_alpha)
        .replace("__TROUGH_ALPHA__", palette.trough_alpha)
        .replace("__SHADOW_ALPHA__", palette.shadow_alpha)
        .replace("__FONT_FAMILY__", font_family)
        .replace("__FONT_SIZE__", &metrics.font_size.to_string())
        .replace("__SUBTITLE_SIZE__", &metrics.subtitle_size.to_string())
        .replace("__SEARCH_SIZE__", &metrics.search_size.to_string())
        .replace(
            "__PANEL_TITLE_SIZE__",
            &metrics.panel_title_size.to_string(),
        )
        .replace(
            "__DASHBOARD_CLOCK_SIZE__",
            &dashboard_clock_size.to_string(),
        )
        .replace("__ROW_HEIGHT__", &metrics.row_min_height().to_string())
        .replace("__ROW_PADDING__", &metrics.row_padding.to_string())
}

/// Whether the UI is dark. `system` asks the desktop portal first.
fn resolve_is_dark(theme: &str) -> bool {
    match theme {
        "light" => false,
        "dark" => true,
        _ => {
            let fallback = gtk::Settings::default()
                .map(|s| s.is_gtk_application_prefer_dark_theme())
                .unwrap_or(true);
            dark_from_portal(
                PORTAL_SCHEME.with(Cell::get).or_else(portal_color_scheme),
                fallback,
            )
        }
    }
}

/// `org.freedesktop.appearance color-scheme`: 0 no preference, 1 dark, 2 light.
fn dark_from_portal(scheme: Option<u32>, fallback: bool) -> bool {
    match scheme {
        Some(1) => true,
        Some(2) => false,
        _ => fallback,
    }
}

fn portal_color_scheme() -> Option<u32> {
    let proxy = gio::DBusProxy::for_bus_sync(
        gio::BusType::Session,
        // DO_NOT_AUTO_START: a portal that is not running must not be
        // activated (up to 25 s) while the window waits to appear.
        gio::DBusProxyFlags::DO_NOT_AUTO_START
            | gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES
            | gio::DBusProxyFlags::DO_NOT_CONNECT_SIGNALS,
        None,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
        gio::Cancellable::NONE,
    )
    .ok()?;
    let reply = proxy
        .call_sync(
            "Read",
            Some(&("org.freedesktop.appearance", "color-scheme").to_variant()),
            gio::DBusCallFlags::NONE,
            500,
            gio::Cancellable::NONE,
        )
        .ok()?;
    // Read returns (v), and the value itself is a variant: unwrap both.
    let (value,): (glib::Variant,) = reply.get()?;
    value.as_variant().unwrap_or(value).get::<u32>()
}

fn apply_gtk_theme(theme: &str) {
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    let (nick, dark) = match theme {
        "dark" => ("dark", true),
        "light" => ("light", false),
        _ => ("default", false),
    };
    // GTK 4.20 replaced prefer-dark-theme with gtk-interface-color-scheme
    // ("default" follows the system). The enum is set by nick so the build
    // does not need the v4_20 feature; older GTK has no such property.
    if let Some(pspec) = settings.find_property("gtk-interface-color-scheme") {
        if let Some(value) = glib::EnumClass::with_type(pspec.value_type())
            .and_then(|class| class.to_value_by_nick(nick))
        {
            settings.set_property_from_value("gtk-interface-color-scheme", &value);
        }
    } else if theme == "dark" || theme == "light" {
        #[allow(deprecated)] // only reached on GTK < 4.20, where this is the one key
        settings.set_gtk_application_prefer_dark_theme(dark);
    }
}

fn css_font_family(value: &str) -> String {
    let filtered = value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '-' | '_' | ','))
        .collect::<String>();
    let filtered = filtered.trim();
    if filtered.is_empty() {
        "Outfit, Inter, Noto Sans, sans-serif".to_string()
    } else {
        filtered.to_string()
    }
}

/// GSK renderer for a `ui_renderer` preference value (Q2.3). Cairo stays the
/// default: GTK's GL/Vulkan renderers clip glyph tops on some drivers. `gl`
/// opts into NGL once `scripts/measure.sh --gui` shows it is worth it.
pub(crate) fn renderer_for_preference(value: Option<&str>) -> &'static str {
    match value
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("gl" | "ngl") => "ngl",
        Some("vulkan") => "vulkan",
        _ => "cairo",
    }
}

/// The renderer from `preferences.toml`. Read before GTK starts, because
/// GSK picks its renderer once per process; `GSK_RENDERER` overrides it.
pub fn preferred_renderer() -> &'static str {
    let preferences =
        load_preferences_or_default(&home_dir().join(".config/zeshicast/preferences.toml"));
    renderer_for_preference(preferences.get("ui_renderer").map(String::as_str))
}

#[cfg(test)]
mod renderer_tests {
    use super::renderer_for_preference;

    #[test]
    fn renderer_preference_maps_to_gsk_names_and_defaults_to_cairo() {
        assert_eq!(renderer_for_preference(None), "cairo");
        assert_eq!(renderer_for_preference(Some("cairo")), "cairo");
        assert_eq!(renderer_for_preference(Some(" GL ")), "ngl");
        assert_eq!(renderer_for_preference(Some("ngl")), "ngl");
        assert_eq!(renderer_for_preference(Some("vulkan")), "vulkan");
        // A typo keeps the safe default rather than an unknown GSK name.
        assert_eq!(renderer_for_preference(Some("opengl!")), "cairo");
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;

    #[test]
    fn portal_color_scheme_decides_system_theme_with_a_fallback() {
        assert!(dark_from_portal(Some(1), false));
        assert!(!dark_from_portal(Some(2), true));
        // 0 = no preference, None = no portal: keep the GTK setting.
        assert!(dark_from_portal(Some(0), true));
        assert!(!dark_from_portal(None, false));
    }

    #[test]
    fn setting_changed_payload_yields_only_the_color_scheme() {
        let v = |ns: &str, key: &str, n: u32| {
            (ns, key, glib::Variant::from(n).to_variant()).to_variant()
        };
        assert_eq!(
            color_scheme_from_signal(&v("org.freedesktop.appearance", "color-scheme", 1)),
            Some(1)
        );
        assert_eq!(
            color_scheme_from_signal(&v("org.freedesktop.appearance", "accent-color", 1)),
            None
        );
        assert_eq!(
            color_scheme_from_signal(&v("org.gnome.desktop", "color-scheme", 1)),
            None
        );
    }

    #[test]
    fn replacing_the_provider_slot_returns_the_old_one_and_keeps_one() {
        let mut slot = None;
        assert_eq!(replace_slot(&mut slot, 1), None);
        assert_eq!(replace_slot(&mut slot, 2), Some(1));
        assert_eq!(slot, Some(2));
    }

    #[test]
    fn palettes_differ_per_theme_and_light_text_is_more_opaque() {
        let dark = ThemePalette::for_theme(true);
        let light = ThemePalette::for_theme(false);
        assert_ne!(dark.red, light.red);
        assert_eq!(dark.on_accent, "#1C1404");
        assert_ne!(dark.window_bg, light.window_bg);
        assert_ne!(dark.accent_text, light.accent_text);
        let alpha = |s: &str| s.parse::<f64>().unwrap();
        assert!(alpha(light.fg_secondary_alpha) > alpha(dark.fg_secondary_alpha));
        assert!(alpha(light.fg_tertiary_alpha) > alpha(dark.fg_tertiary_alpha));
    }

    #[test]
    fn density_changes_the_row_height_and_the_type_scale_keeps_its_floor() {
        let compact = Metrics::new(15, "compact");
        let comfortable = Metrics::new(15, "comfortable");
        assert_eq!((compact.row_height, comfortable.row_height), (44, 52));
        assert!(comfortable.row_padding > compact.row_padding);
        // min-height excludes padding: content box + padding is the row height.
        assert_eq!(
            (compact.row_min_height(), comfortable.row_min_height()),
            (40, 42)
        );
        for m in [&compact, &comfortable] {
            assert_eq!(m.row_min_height() + 2 * m.row_padding, m.row_height);
        }
        // 11/13/15/17 at the default body size.
        assert_eq!(
            (
                compact.subtitle_size,
                compact.font_size,
                compact.search_size
            ),
            (13, 15, 17)
        );
        // The smallest body size never pushes secondary text under 11px.
        assert_eq!(Metrics::new(12, "compact").subtitle_size, 11);
        // An unknown density is compact.
        assert_eq!(Metrics::new(15, "roomy"), compact);
    }

    #[test]
    fn selection_and_shadows_are_per_theme() {
        let dark = ThemePalette::for_theme(true);
        let light = ThemePalette::for_theme(false);
        assert_eq!(
            (dark.selected_alpha, light.selected_alpha),
            ("0.08", "0.07")
        );
        let alpha = |s: &str| s.parse::<f64>().unwrap();
        assert!(alpha(light.shadow_alpha) < alpha(dark.shadow_alpha));
    }

    #[test]
    fn the_rendered_stylesheet_has_no_tokens_left() {
        let css = render_css(
            include_str!("../../resources/style.css"),
            &ThemePalette::for_theme(false),
            &Metrics::new(15, "compact"),
            "Outfit",
        );
        assert!(!css.contains("__"), "a placeholder was not replaced");
        assert!(css.contains("min-height: 40px"));
    }

    #[test]
    fn stylesheet_has_no_unreplaced_placeholders() {
        // Every `__NAME__` token in style.css must be handled by install_css.
        let css = include_str!("../../resources/style.css");
        let known = [
            "__COLOR_AMBER__",
            "__COLOR_GREEN__",
            "__COLOR_RED__",
            "__COLOR_ON_ACCENT__",
            "__FG_SECONDARY_ALPHA__",
            "__FG_TERTIARY_ALPHA__",
            "__FONT_FAMILY__",
            "__FONT_SIZE__",
            "__SUBTITLE_SIZE__",
            "__SEARCH_SIZE__",
            "__PANEL_TITLE_SIZE__",
            "__DASHBOARD_CLOCK_SIZE__",
            "__ROW_HEIGHT__",
            "__ROW_PADDING__",
            "__SELECTED_ALPHA__",
            "__TROUGH_ALPHA__",
            "__SHADOW_ALPHA__",
            "__WINDOW_BG__",
            "__WINDOW_FG__",
            "__ACCENT__",
            "__ACCENT_TEXT__",
            "__FILL_ALPHA__",
        ];
        let mut rest = css;
        while let Some(start) = rest.find("__") {
            let tail = &rest[start + 2..];
            let Some(end) = tail.find("__") else { break };
            let token = &rest[start..start + end + 4];
            if token.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                assert!(known.contains(&token), "unhandled placeholder {token}");
            }
            rest = &rest[start + 2..];
        }
    }
}
