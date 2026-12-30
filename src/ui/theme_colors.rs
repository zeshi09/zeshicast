//! The theme's colours and the arithmetic that keeps ours readable on them.
//! A theme promises a readable pair for fills only; its accent as text, and our
//! own tones on its surfaces, are measured here (WCAG 2.1 contrast).

type Rgb = [f64; 3];

/// The least contrast of text, and of a non-text part of a control.
pub(super) const TEXT_CONTRAST: f64 = 4.5;
pub(super) const PART_CONTRAST: f64 = 3.0;

/// A colour with opacity: GTK's own light foreground is translucent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rgba {
    pub(super) rgb: Rgb,
    pub(super) alpha: f64,
}

impl Rgba {
    pub(super) fn opaque(rgb: Rgb) -> Self {
        Self { rgb, alpha: 1.0 }
    }

    /// As the stylesheet writes it.
    pub(super) fn css(self) -> String {
        let [r, g, b] = self.rgb.map(|channel| (channel * 255.0).round() as u8);
        format!("rgba({r}, {g}, {b}, {:.3})", self.alpha)
    }

    /// What `alpha(@color, opacity)` looks like on `surface`.
    pub(super) fn over(self, surface: Rgb, opacity: f64) -> Rgb {
        over(self.rgb, surface, self.alpha * opacity)
    }
}

/// What a GTK theme defines and everything else is derived from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ThemeSource {
    pub(super) window: Rgb,
    pub(super) fg: Rgba,
    pub(super) accent: Rgb,
    pub(super) accent_fill: Rgb,
    pub(super) on_accent: Rgb,
}

impl ThemeSource {
    /// libadwaita's colours, for whatever a theme leaves undefined.
    pub(super) fn stock(dark: bool) -> Self {
        let (window, fg, accent) = if dark {
            ("#222226", Rgba::opaque([1.0; 3]), "#81d0ff")
        } else {
            let fg = Rgba {
                rgb: parse("#000006"),
                alpha: 0.8,
            };
            ("#fafafb", fg, "#0461be")
        };
        Self {
            window: parse(window),
            fg,
            accent: parse(accent),
            accent_fill: parse("#3584e4"),
            on_accent: [1.0; 3],
        }
    }

    /// The first defined name counts: libadwaita's, which adw-gtk3 and Stylix
    /// use too, then the ones in GTK's own theme.
    pub(super) fn from_lookup(lookup: impl Fn(&str) -> Option<Rgba>) -> Self {
        let first = |names: [&str; 2]| names.into_iter().find_map(&lookup);
        let window = first(["window_bg_color", "theme_bg_color"]).map(|color| color.rgb);
        let stock = Self::stock(window.is_none_or(|window| luminance(window) < 0.18));
        let window = window.unwrap_or(stock.window);
        // An accent with opacity is seen over the window.
        let solid =
            |names, fallback: Rgb| first(names).map_or(fallback, |color| color.over(window, 1.0));
        Self {
            window,
            fg: first(["window_fg_color", "theme_fg_color"]).unwrap_or(stock.fg),
            accent: solid(["accent_color", "theme_selected_bg_color"], stock.accent),
            accent_fill: solid(
                ["accent_bg_color", "theme_selected_bg_color"],
                stock.accent_fill,
            ),
            on_accent: solid(
                ["accent_fg_color", "theme_selected_fg_color"],
                stock.on_accent,
            ),
        }
    }

    /// Whether the window really is dark: light text on a darker surface.
    pub(super) fn is_dark(&self) -> bool {
        luminance(self.window) < luminance(self.solid_fg())
    }

    fn solid_fg(&self) -> Rgb {
        self.fg.over(self.window, 1.0)
    }
}

/// `#rrggbb`; anything else is black (only used on our own constants).
pub(super) fn parse(hex: &str) -> Rgb {
    let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    [value >> 16, value >> 8, value].map(|channel| f64::from(channel & 0xff) / 255.0)
}

pub(super) fn hex(color: Rgb) -> String {
    let [r, g, b] = color.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub(super) fn over(top: Rgb, surface: Rgb, opacity: f64) -> Rgb {
    std::array::from_fn(|i| top[i] * opacity + surface[i] * (1.0 - opacity))
}

fn luminance(color: Rgb) -> f64 {
    let [r, g, b] = color.map(|channel| {
        if channel <= 0.03928 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `from`, moved towards `to` no further than `enough` asks, at most `limit`
/// percent of the way. The colour is judged as it is written, in 8 bits.
fn moved_until(from: Rgb, to: Rgb, limit: u32, enough: impl Fn(Rgb) -> bool) -> Option<Rgb> {
    (0..=limit)
        .map(|percent| parse(&hex(over(to, from, f64::from(percent) / 100.0))))
        .find(|color| enough(*color))
}

/// `color` as text on every one of `surfaces`: itself when it is readable
/// there, else with as little of the theme's foreground mixed in as needed.
pub(super) fn readable(color: Rgb, source: &ThemeSource, surfaces: &[Rgb]) -> Rgb {
    let fg = source.solid_fg();
    moved_until(color, fg, 100, |color| {
        surfaces
            .iter()
            .all(|surface| contrast(color, *surface) >= TEXT_CONTRAST)
    })
    .unwrap_or(fg)
}

/// The accent fill and the text on it. The theme's pair, with the fill moved a
/// little away from the text when that is enough (GTK's white on blue is
/// 3.7:1); otherwise the fill stays and the text becomes black or white.
pub(super) fn fill_pair(fill: Rgb, text: Rgb) -> (Rgb, Rgb) {
    const LITTLE: u32 = 20;
    let away = if luminance(text) > luminance(fill) {
        [0.0; 3]
    } else {
        [1.0; 3]
    };
    if let Some(fill) = moved_until(fill, away, LITTLE, |fill| {
        contrast(text, fill) >= TEXT_CONTRAST
    }) {
        return (fill, text);
    }
    let (black, white) = ([0.0; 3], [1.0; 3]);
    if contrast(black, fill) > contrast(white, fill) {
        (fill, black)
    } else {
        (fill, white)
    }
}

/// The opacity of a foreground tint: `alpha`, or as much more as it takes to
/// reach `min` against `surface`. Written as the stylesheet has it.
pub(super) fn strong_enough(alpha: f64, fg: Rgba, surface: Rgb, min: f64) -> String {
    let start = (alpha * 100.0).round() as u32;
    let percent = (start..100)
        .find(|percent| contrast(fg.over(surface, f64::from(*percent) / 100.0), surface) >= min)
        .unwrap_or(100);
    format!("{:.2}", f64::from(percent) / 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(window: &str, fg: &str, accent: &str) -> ThemeSource {
        ThemeSource {
            window: parse(window),
            fg: Rgba::opaque(parse(fg)),
            accent: parse(accent),
            accent_fill: parse(accent),
            on_accent: parse(window),
        }
    }

    #[test]
    fn contrast_matches_wcag() {
        assert!((contrast([0.0; 3], [1.0; 3]) - 21.0).abs() < 1e-9);
        assert!((contrast(parse("#777777"), [1.0; 3]) - 4.48).abs() < 0.01);
    }

    #[test]
    fn a_pale_accent_on_a_light_window_becomes_readable_text() {
        // A light Stylix scheme with the accent of a dark one: 2.26:1 as it is.
        for accent in ["#7cafc2", "#e5a50a", "#f8f8f8"] {
            let theme = source("#f8f8f8", "#383838", accent);
            let row = theme.fg.over(theme.window, 0.07);
            let text = readable(theme.accent, &theme, &[theme.window, row]);
            assert!(contrast(text, row) >= TEXT_CONTRAST, "{accent}");
            assert_ne!(text, theme.accent);
        }
    }

    #[test]
    fn readable_colours_are_left_alone() {
        let theme = source("#181818", "#d8d8d8", "#7cafc2");
        let text = readable(theme.accent, &theme, &[theme.window]);
        assert_eq!(hex(text), "#7cafc2");
        assert_eq!(fill_pair(theme.accent, theme.window).1, theme.window);
    }

    #[test]
    fn the_text_on_an_accent_fill_always_reads() {
        for (fill, text) in [
            ("#3584e4", "#ffffff"),
            ("#e5a50a", "#ffffff"),
            ("#7cafc2", "#f8f8f8"),
            ("#9a9996", "#ffffff"),
            ("#202020", "#303030"),
        ] {
            let (new_fill, on) = fill_pair(parse(fill), parse(text));
            assert!(contrast(on, new_fill) >= TEXT_CONTRAST, "{fill} {text}");
        }
        // GTK's blue keeps its white text.
        assert_eq!(fill_pair(parse("#3584e4"), [1.0; 3]).1, [1.0; 3]);
        // On yellow the text turns, the yellow stays.
        assert_eq!(
            fill_pair(parse("#e5a50a"), [1.0; 3]),
            (parse("#e5a50a"), [0.0; 3])
        );
    }

    #[test]
    fn dim_themes_get_stronger_tints() {
        let solarized = source("#002b36", "#839496", "#268bd2");
        let row = solarized.fg.over(solarized.window, 0.08);
        let raised: f64 = strong_enough(0.60, solarized.fg, row, TEXT_CONTRAST)
            .parse()
            .unwrap();
        assert!(raised > 0.60);
        assert_eq!(
            strong_enough(0.60, Rgba::opaque([1.0; 3]), parse("#222226"), 4.5),
            "0.60"
        );
    }

    #[test]
    fn darkness_is_read_from_the_colours() {
        assert!(source("#181818", "#d8d8d8", "#7cafc2").is_dark());
        assert!(!source("#f8f8f8", "#383838", "#7cafc2").is_dark());
        assert!(ThemeSource::stock(true).is_dark());
        assert!(!ThemeSource::stock(false).is_dark());
    }

    #[test]
    fn a_theme_that_defines_only_its_window_gets_a_matching_foreground() {
        let light = ThemeSource::from_lookup(|name| {
            (name == "window_bg_color").then(|| Rgba::opaque([1.0; 3]))
        });
        assert!(!light.is_dark());
        // GTK's own theme has only the old names.
        let gtk = ThemeSource::from_lookup(|name| match name {
            "theme_bg_color" => Some(Rgba::opaque(parse("#f6f5f4"))),
            "theme_fg_color" => Some(Rgba::opaque(parse("#2e3436"))),
            _ => None,
        });
        assert_eq!(hex(gtk.window), "#f6f5f4");
        assert_eq!(gtk.fg.css(), "rgba(46, 52, 54, 1.000)");
        let nothing = ThemeSource::from_lookup(|_| None);
        assert_eq!(nothing, ThemeSource::stock(true));
    }
}
