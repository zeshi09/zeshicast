use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::{CssProvider, STYLE_PROVIDER_PRIORITY_APPLICATION, gdk};

use super::theme_colors::{self, Rgba, ThemeSource};

use crate::config::{home_dir, load_preferences_or_default};

thread_local! {
    /// The provider currently installed on the display, so a re-install
    /// replaces it instead of stacking a second stylesheet on top.
    static INSTALLED_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
    /// The theme colours the installed stylesheet was derived from.
    static INSTALLED_SOURCE: Cell<Option<ThemeSource>> = const { Cell::new(None) };
    static THEME_WATCHED: Cell<bool> = const { Cell::new(false) };
}

/// Put `new` in the slot and return what it held: the caller removes the old
/// value from the display before adding the new one.
fn replace_slot<T>(slot: &mut Option<T>, new: T) -> Option<T> {
    slot.replace(new)
}

pub fn install_css() {
    watch_theme();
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
        .unwrap_or("comfortable");
    let metrics = Metrics::new(font_size, density);

    let theme = preferences
        .get("ui_theme")
        .map(String::as_str)
        .unwrap_or("system");
    apply_gtk_theme(theme);

    let source = theme_source();
    INSTALLED_SOURCE.with(|installed| installed.set(Some(source)));
    let palette = ThemePalette::derive(&source);
    let css = render_css(
        include_str!("../../resources/style.css"),
        &palette,
        &metrics,
        &font_family,
    );

    let provider = CssProvider::new();
    provider.load_from_string(&css);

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

/// Follow a day/night switch or another GTK theme: the tokens are computed
/// from the theme's colours and baked into the CSS. GTK tracks the desktop's
/// colour scheme itself and says so through its settings.
fn watch_theme() {
    if THEME_WATCHED.with(|watched| watched.replace(true)) {
        return;
    }
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    for property in [
        "gtk-interface-color-scheme",
        "gtk-application-prefer-dark-theme",
        "gtk-theme-name",
    ] {
        // GTK before 4.20 has no `gtk-interface-color-scheme`.
        if settings.find_property(property).is_some() {
            settings.connect_notify_local(Some(property), |_, _| {
                glib::idle_add_local_once(reinstall_for_new_colors);
            });
        }
    }
}

/// `install_css` sets these settings too, so only a real change of the
/// colours installs again.
fn reinstall_for_new_colors() {
    let source = theme_source();
    if INSTALLED_SOURCE.with(Cell::get) != Some(source) {
        install_css();
    }
}

/// The colours the theme (with the user's `gtk.css`) gives right now.
fn theme_source() -> ThemeSource {
    let probe = gtk::Label::new(None);
    #[allow(deprecated)] // `StyleContext` colour lookup is the GTK 4 way to read theme colours
    let lookup = |name: &str| {
        probe.style_context().lookup_color(name).map(|c| Rgba {
            rgb: [c.red(), c.green(), c.blue()].map(f64::from),
            alpha: f64::from(c.alpha()),
        })
    };
    ThemeSource::from_lookup(lookup)
}

// Per-theme tokens, [dark, light]. scripts/contrast-check.py parses these
// constants: every text token must stay >= 4.5:1 on the base, selected and
// card surfaces in both themes. Dark uses vibrant tones, light deep ones.
// They are starting points: `ThemePalette::derive` raises what a theme with
// less contrast needs (theme_colors.rs).
const SEMANTIC_COLORS: [(&str, &str, &str); 2] = [
    ("#F5A623", "#4BD98A", "#FF867B"),
    ("#A14A08", "#137537", "#C81E1E"),
];
/// Secondary and tertiary text are alphas over the window foreground. Light
/// needs more opacity than dark for the same contrast against its surfaces.
/// Dark tertiary is 0.60 so a dimmer theme foreground (Stylix #d8d8d8 on
/// #181818) still clears 4.5:1 on the selected pill.
const FG_SECONDARY_ALPHA: [&str; 2] = ["0.68", "0.80"];
const FG_TERTIARY_ALPHA: [&str; 2] = ["0.60", "0.72"];
/// The selected row's soft pill: neutral, no leading stripe (direction C).
const SELECTED_ALPHA: [&str; 2] = ["0.08", "0.07"];
/// The one fill step over the window (cards, tiles, controls): never nested.
const FILL_ALPHA: [&str; 2] = ["0.045", "0.055"];
/// The focused dashboard card, whose label is the accent.
const FOCUSED_CARD_ALPHA: &str = "0.085";
/// Drop shadows under the OSD cards: a light surface needs far less.
const SHADOW_ALPHA: [&str; 2] = ["0.45", "0.18"];
/// The unfilled part of a slider: at least 3:1 against the surface (a
/// non-text control part), which a light surface needs far more alpha for.
const TROUGH_ALPHA: [&str; 2] = ["0.40", "0.58"];

/// The tint under the selected process's Terminate, at rest and hovered.
const DANGER_TINT_ALPHA: [&str; 2] = ["0.10", "0.16"];
/// The accent tint under an active chip or the mode badge.
const ACCENT_TINT_ALPHA: &str = "0.16";

/// The faintest the stylesheet writes primary text; anything quieter uses the
/// `@fg_secondary` and `@fg_tertiary` tokens.
const STRONG_ALPHA: f64 = 0.85;

/// Every colour token of the stylesheet, computed for one theme.
#[derive(Debug, PartialEq, Eq)]
struct ThemePalette {
    window: String,
    fg: String,
    accent: String,
    amber: String,
    green: String,
    red: String,
    /// Red text on its own tint (Terminate).
    red_on_tint: String,
    accent_text: String,
    accent_on_tint: String,
    accent_fill: String,
    on_accent: String,
    fg_secondary_alpha: String,
    fg_tertiary_alpha: String,
    selected_alpha: &'static str,
    fill_alpha: &'static str,
    shadow_alpha: &'static str,
    trough_alpha: String,
}

/// The per-theme constants above are written as they appear in the CSS.
fn number(value: &str) -> f64 {
    value.parse().unwrap_or(1.0)
}

impl ThemePalette {
    fn derive(source: &ThemeSource) -> Self {
        use theme_colors::{TEXT_CONTRAST, hex, over, readable, strong_enough};

        let i = if source.is_dark() { 0 } else { 1 };
        let source = &source.with_readable_fg(STRONG_ALPHA, number(FOCUSED_CARD_ALPHA));
        let (window, fg) = (source.window, source.fg);
        let row = fg.over(window, number(SELECTED_ALPHA[i]));
        let card = fg.over(window, number(FILL_ALPHA[i]));
        let focused_card = fg.over(window, number(FOCUSED_CARD_ALPHA));
        let text = |color: [f64; 3]| readable(color, source, &[window, row, focused_card]);

        let (amber, green, red) = SEMANTIC_COLORS[i];
        let [amber, green, red] = [amber, green, red].map(|name| text(theme_colors::parse(name)));
        let danger_tints = DANGER_TINT_ALPHA.map(|alpha| over(red, row, number(alpha)));
        let accent_tint = over(source.accent, card, number(ACCENT_TINT_ALPHA));
        let accent_text = text(source.accent);
        let (accent_fill, on_accent) =
            theme_colors::fill_pair(source.accent_fill, source.on_accent);

        let tier = |alpha: &str| strong_enough(number(alpha), fg, row, TEXT_CONTRAST);
        Self {
            window: source.window_css(),
            fg: fg.css(),
            accent: hex(source.accent),
            amber: hex(amber),
            green: hex(green),
            red: hex(red),
            red_on_tint: hex(readable(red, source, &danger_tints)),
            accent_text: hex(accent_text),
            accent_on_tint: hex(readable(accent_text, source, &[accent_tint])),
            accent_fill: hex(accent_fill),
            on_accent: hex(on_accent),
            fg_secondary_alpha: tier(FG_SECONDARY_ALPHA[i]),
            fg_tertiary_alpha: tier(FG_TERTIARY_ALPHA[i]),
            selected_alpha: SELECTED_ALPHA[i],
            fill_alpha: FILL_ALPHA[i],
            shadow_alpha: SHADOW_ALPHA[i],
            trough_alpha: strong_enough(
                number(TROUGH_ALPHA[i]),
                fg,
                window,
                theme_colors::PART_CONTRAST,
            ),
        }
    }
}

/// Type sizes and row geometry from the font-size and density preferences.
/// Every text size is a step below the body, so the preference moves them all
/// and a header never outgrows a row's title.
#[derive(Debug, PartialEq, Eq)]
struct Metrics {
    font_size: u32,
    /// Secondary text.
    subtitle_size: u32,
    /// Section headers, badges and table cells.
    label_size: u32,
    /// Keycaps and the smallest notes.
    caption_size: u32,
    search_size: u32,
    /// R7.2: rows are 44px (compact) or 52px (comfortable) tall, labels carry
    /// no min-height of their own, and the vertical padding follows density.
    row_height: u32,
    row_padding: u32,
}

/// No text is smaller than this, whatever the preference.
const MIN_FONT_SIZE: u32 = 11;

impl Metrics {
    /// GTK's `min-height` excludes padding, so the CSS value is the row
    /// height minus the padding above and below.
    fn row_min_height(&self) -> u32 {
        self.row_height - 2 * self.row_padding
    }

    fn new(font_size: u32, density: &str) -> Self {
        let comfortable = density == "comfortable";
        let step = |down: u32| font_size.saturating_sub(down).max(MIN_FONT_SIZE);
        Self {
            font_size,
            subtitle_size: step(2),
            label_size: step(3),
            caption_size: step(4),
            // Direction C: the query reads larger than the rows (20px at 15).
            search_size: font_size + 5,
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
        .replace("__WINDOW_BG__", &palette.window)
        .replace("__WINDOW_FG__", &palette.fg)
        .replace("__ACCENT__", &palette.accent)
        .replace("__FILL_ALPHA__", palette.fill_alpha)
        .replace("__COLOR_AMBER__", &palette.amber)
        .replace("__COLOR_GREEN__", &palette.green)
        .replace("__COLOR_RED__", &palette.red)
        .replace("__RED_ON_TINT__", &palette.red_on_tint)
        .replace("__DANGER_TINT__", DANGER_TINT_ALPHA[0])
        .replace("__DANGER_TINT_HOVER__", DANGER_TINT_ALPHA[1])
        .replace("__ACCENT_TEXT__", &palette.accent_text)
        .replace("__ACCENT_ON_TINT__", &palette.accent_on_tint)
        .replace("__ACCENT_TINT__", ACCENT_TINT_ALPHA)
        .replace("__ACCENT_FILL__", &palette.accent_fill)
        .replace("__ON_ACCENT__", &palette.on_accent)
        .replace("__FG_SECONDARY_ALPHA__", &palette.fg_secondary_alpha)
        .replace("__FG_TERTIARY_ALPHA__", &palette.fg_tertiary_alpha)
        .replace("__FOCUSED_CARD_ALPHA__", FOCUSED_CARD_ALPHA)
        .replace("__SELECTED_ALPHA__", palette.selected_alpha)
        .replace("__TROUGH_ALPHA__", &palette.trough_alpha)
        .replace("__SHADOW_ALPHA__", palette.shadow_alpha)
        .replace("__FONT_FAMILY__", font_family)
        .replace("__FONT_SIZE__", &metrics.font_size.to_string())
        .replace("__SUBTITLE_SIZE__", &metrics.subtitle_size.to_string())
        .replace("__SEARCH_SIZE__", &metrics.search_size.to_string())
        .replace("__LABEL_SIZE__", &metrics.label_size.to_string())
        .replace("__CAPTION_SIZE__", &metrics.caption_size.to_string())
        .replace(
            "__DASHBOARD_CLOCK_SIZE__",
            &dashboard_clock_size.to_string(),
        )
        .replace("__ROW_HEIGHT__", &metrics.row_min_height().to_string())
        .replace("__ROW_PADDING__", &metrics.row_padding.to_string())
}

fn apply_gtk_theme(theme: &str) {
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    let forced = match theme {
        "dark" => Some(("dark", true)),
        "light" => Some(("light", false)),
        _ => None,
    };
    // GTK 4.20 replaced prefer-dark-theme with gtk-interface-color-scheme.
    // The enum is set by nick so the build does not need the v4_20 feature;
    // older GTK has no such property. `system` resets the override, so
    // switching back to it while running returns to the desktop's value.
    if let Some(pspec) = settings.find_property("gtk-interface-color-scheme") {
        let Some((nick, _)) = forced else {
            settings.reset_property("gtk-interface-color-scheme");
            return;
        };
        if let Some(value) = glib::EnumClass::with_type(pspec.value_type())
            .and_then(|class| class.to_value_by_nick(nick))
        {
            settings.set_property_from_value("gtk-interface-color-scheme", &value);
        }
    } else if let Some((_, dark)) = forced {
        #[allow(deprecated)] // only reached on GTK < 4.20, where this is the one key
        settings.set_gtk_application_prefer_dark_theme(dark);
    } else {
        settings.reset_property("gtk-application-prefer-dark-theme");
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
    fn replacing_the_provider_slot_returns_the_old_one_and_keeps_one() {
        let mut slot = None;
        assert_eq!(replace_slot(&mut slot, 1), None);
        assert_eq!(replace_slot(&mut slot, 2), Some(1));
        assert_eq!(slot, Some(2));
    }

    #[test]
    fn palettes_differ_per_theme_and_light_text_is_more_opaque() {
        let dark = ThemePalette::derive(&ThemeSource::stock(true));
        let light = ThemePalette::derive(&ThemeSource::stock(false));
        assert_ne!(dark.red, light.red);
        let alpha = |s: &str| s.parse::<f64>().unwrap();
        assert!(alpha(&light.fg_secondary_alpha) > alpha(&dark.fg_secondary_alpha));
        assert!(alpha(&light.fg_tertiary_alpha) > alpha(&dark.fg_tertiary_alpha));
    }

    #[test]
    fn stock_themes_keep_their_own_accent_and_tiers() {
        for (i, dark) in [(0, true), (1, false)] {
            let source = ThemeSource::stock(dark);
            let palette = ThemePalette::derive(&source);
            assert_eq!(palette.accent_text, theme_colors::hex(source.accent));
            assert_eq!(palette.fg_secondary_alpha, FG_SECONDARY_ALPHA[i]);
            assert_eq!(palette.fg_tertiary_alpha, FG_TERTIARY_ALPHA[i]);
            assert_eq!(palette.trough_alpha, TROUGH_ALPHA[i]);
            assert_eq!(palette.red, SEMANTIC_COLORS[i].2.to_lowercase());
        }
    }

    #[test]
    fn a_dark_window_gets_dark_tokens_whatever_the_scheme_setting_says() {
        // Stylix writes a fixed dark palette; the scheme setting may be light.
        let stylix = ThemeSource {
            window: theme_colors::parse("#181818"),
            window_alpha: 1.0,
            fg: Rgba::opaque(theme_colors::parse("#d8d8d8")),
            accent: theme_colors::parse("#7cafc2"),
            accent_fill: theme_colors::parse("#7cafc2"),
            on_accent: theme_colors::parse("#181818"),
        };
        let palette = ThemePalette::derive(&stylix);
        assert_eq!(palette.red, "#ff867b");
        assert_eq!(palette.accent_text, "#7cafc2");
        assert_eq!(palette.accent_fill, "#7cafc2");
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
        // 13/15/20 at the default body size: the query reads largest.
        assert_eq!(
            (
                compact.subtitle_size,
                compact.font_size,
                compact.search_size
            ),
            (13, 15, 20)
        );
        // The smallest body size never pushes secondary text under 11px.
        assert_eq!(Metrics::new(12, "compact").subtitle_size, 11);
        // The steps never cross, at either end of the preference.
        for size in [12, 15, 22] {
            let m = Metrics::new(size, "compact");
            let scale = [
                MIN_FONT_SIZE,
                m.caption_size,
                m.label_size,
                m.subtitle_size,
                m.font_size,
                m.search_size,
            ];
            assert!(scale.is_sorted(), "{scale:?}");
        }
        // An unknown density is compact.
        assert_eq!(Metrics::new(15, "roomy"), compact);
    }

    #[test]
    fn selection_and_shadows_are_per_theme() {
        let dark = ThemePalette::derive(&ThemeSource::stock(true));
        let light = ThemePalette::derive(&ThemeSource::stock(false));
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
            &ThemePalette::derive(&ThemeSource::stock(false)),
            &Metrics::new(15, "compact"),
            "Outfit",
        );
        assert!(!css.contains("__"), "a placeholder was not replaced");
        assert!(css.contains("min-height: 40px"));
    }

    #[test]
    fn text_fainter_than_the_strong_tier_uses_a_token() {
        let css = include_str!("../../resources/style.css");
        let alphas = css.lines().filter_map(|line| {
            let value = line.trim().strip_prefix("color: alpha(@window_fg, ")?;
            value.strip_suffix(");")?.parse::<f64>().ok()
        });
        for alpha in alphas {
            assert!(alpha >= STRONG_ALPHA, "{alpha}");
        }
    }

    #[test]
    fn a_title_is_never_weaker_than_its_subtitle() {
        for (window, fg) in [("#fdf6e3", "#586e75"), ("#002b36", "#839496")] {
            let source = ThemeSource {
                window: theme_colors::parse(window),
                fg: Rgba::opaque(theme_colors::parse(fg)),
                ..ThemeSource::stock(false)
            };
            let palette = ThemePalette::derive(&source);
            let secondary = number(&palette.fg_secondary_alpha);
            assert!(secondary <= STRONG_ALPHA, "{secondary}");
            assert!(number(&palette.fg_tertiary_alpha) <= secondary);
        }
    }

    #[test]
    fn only_display_figures_have_a_fixed_size() {
        let css = include_str!("../../resources/style.css");
        for line in css.lines() {
            if let Some(value) = line.trim().strip_prefix("font-size: ")
                && let Some(px) = value
                    .strip_suffix("px;")
                    .and_then(|px| px.parse::<u32>().ok())
            {
                assert!(px >= 20, "text size outside the scale: {line}");
            }
        }
    }

    #[test]
    fn stylesheet_has_no_unreplaced_placeholders() {
        // Every `__NAME__` token in style.css must be handled by install_css.
        let css = include_str!("../../resources/style.css");
        let known = [
            "__WINDOW_BG__",
            "__WINDOW_FG__",
            "__ACCENT__",
            "__COLOR_AMBER__",
            "__COLOR_GREEN__",
            "__COLOR_RED__",
            "__RED_ON_TINT__",
            "__DANGER_TINT__",
            "__DANGER_TINT_HOVER__",
            "__ACCENT_TEXT__",
            "__ACCENT_ON_TINT__",
            "__ACCENT_TINT__",
            "__ACCENT_FILL__",
            "__ON_ACCENT__",
            "__FG_SECONDARY_ALPHA__",
            "__FG_TERTIARY_ALPHA__",
            "__FONT_FAMILY__",
            "__FONT_SIZE__",
            "__SUBTITLE_SIZE__",
            "__SEARCH_SIZE__",
            "__LABEL_SIZE__",
            "__CAPTION_SIZE__",
            "__DASHBOARD_CLOCK_SIZE__",
            "__ROW_HEIGHT__",
            "__ROW_PADDING__",
            "__SELECTED_ALPHA__",
            "__FOCUSED_CARD_ALPHA__",
            "__TROUGH_ALPHA__",
            "__SHADOW_ALPHA__",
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
