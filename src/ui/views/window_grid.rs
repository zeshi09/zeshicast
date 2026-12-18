use std::cell::RefCell;
use std::rc::Rc;

use gtk::cairo;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, DrawingArea, Label, Orientation};

use crate::services::compositor::{WindowSnapPosition, snap_window};
use crate::ui::views::metric_graph::{ThemeColors, set_source};

#[derive(Clone)]
pub struct WindowGridView {
    pub root: GtkBox,
    pub drawing_area: DrawingArea,
    pub status_label: Label,
    pub current_position: Rc<RefCell<WindowSnapPosition>>,
}

/// Key, label and target of every snap hint, one inner slice per grid row.
/// The keys are the ones the launcher's key handler listens for.
const HINT_ROWS: [&[(&str, &str, WindowSnapPosition)]; 3] = [
    &[
        ("H", "Left half", WindowSnapPosition::LeftHalf),
        ("L", "Right half", WindowSnapPosition::RightHalf),
        ("K", "Top half", WindowSnapPosition::TopHalf),
        ("J", "Bottom half", WindowSnapPosition::BottomHalf),
        ("F", "Fullscreen", WindowSnapPosition::Fullscreen),
    ],
    &[
        ("C", "Center", WindowSnapPosition::Center),
        ("1", "Left ⅓", WindowSnapPosition::FirstThird),
        ("2", "Mid ⅓", WindowSnapPosition::CenterThird),
        ("3", "Right ⅓", WindowSnapPosition::RightThird),
        ("4", "Left ⅔", WindowSnapPosition::LeftTwoThirds),
    ],
    &[
        ("5", "Right ⅔", WindowSnapPosition::RightTwoThirds),
        ("U", "Top-left ¼", WindowSnapPosition::TopLeftQuarter),
        ("O", "Top-right ¼", WindowSnapPosition::TopRightQuarter),
        ("N", "Bottom-left ¼", WindowSnapPosition::BottomLeftQuarter),
        (
            "M",
            "Bottom-right ¼",
            WindowSnapPosition::BottomRightQuarter,
        ),
    ],
];

pub fn window_grid_view() -> WindowGridView {
    let root = GtkBox::new(Orientation::Vertical, 12);
    root.add_css_class("window-grid-view");
    root.set_vexpand(true);
    root.set_hexpand(true);
    root.set_margin_start(14);
    root.set_margin_end(14);
    root.set_margin_top(12);
    root.set_margin_bottom(12);

    // The back chip above already names the view; the header row carries only
    // the status, in the secondary tone (an instruction is not a selection).
    let status_label = Label::new(Some("Select window tile region"));
    status_label.add_css_class("window-grid-status");
    status_label.set_xalign(1.0);
    status_label.set_hexpand(true);
    root.append(&status_label);

    let current_position = Rc::new(RefCell::new(WindowSnapPosition::LeftHalf));

    let drawing_area = DrawingArea::builder()
        .content_width(520)
        .content_height(280)
        .hexpand(true)
        .vexpand(true)
        .build();

    let cur_pos_draw = Rc::clone(&current_position);
    drawing_area.set_draw_func(move |area, cr, width, height| {
        draw_grid(
            cr,
            &ThemeColors::of(area),
            width as f64,
            height as f64,
            *cur_pos_draw.borrow(),
        );
    });

    root.append(&drawing_area);

    // Keyboard shortcuts: one homogeneous grid, so the cells align in columns.
    let hints = gtk::Grid::new();
    hints.add_css_class("grid-hints-box");
    hints.set_column_homogeneous(true);
    hints.set_row_homogeneous(true);
    hints.set_column_spacing(8);
    hints.set_row_spacing(6);
    for (row, items) in HINT_ROWS.iter().enumerate() {
        for (col, (key, label, pos)) in items.iter().enumerate() {
            hints.attach(
                &grid_hint_btn(
                    key,
                    label,
                    *pos,
                    &current_position,
                    &drawing_area,
                    &status_label,
                ),
                col as i32,
                row as i32,
                1,
                1,
            );
        }
    }
    root.append(&hints);

    WindowGridView {
        root,
        drawing_area,
        status_label,
        current_position,
    }
}

fn grid_hint_btn(
    key: &str,
    label: &str,
    pos: WindowSnapPosition,
    current_pos: &Rc<RefCell<WindowSnapPosition>>,
    area: &DrawingArea,
    status: &Label,
) -> Button {
    let btn = Button::builder().hexpand(true).build();
    btn.add_css_class("dashboard-button");

    let h_box = GtkBox::new(Orientation::Horizontal, 8);
    // The shared keycap: body face, tabular numerals, no brackets.
    let key_lbl = Label::new(Some(key));
    key_lbl.add_css_class("keycap");
    // Every key cell is the same width, so key cells differ by shape only
    // and no key looks like a different size of the same glyph.
    key_lbl.set_width_chars(2);
    key_lbl.set_xalign(0.5);

    let text_lbl = Label::new(Some(label));
    text_lbl.add_css_class("result-title");
    text_lbl.set_xalign(0.0);
    text_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);

    h_box.append(&key_lbl);
    h_box.append(&text_lbl);
    btn.set_child(Some(&h_box));
    crate::ui::a11y::name(&btn, label, Some(&format!("Key {key}")));

    let cur_pos_c = Rc::clone(current_pos);
    let area_c = area.clone();
    let status_c = status.clone();
    btn.connect_clicked(move |_| {
        *cur_pos_c.borrow_mut() = pos;
        area_c.queue_draw();
        snap_window(pos);
        status_c.set_text(&format!("Applied: {}", pos.label()));
    });

    btn
}

fn draw_grid(cr: &cairo::Context, theme: &ThemeColors, w: f64, h: f64, pos: WindowSnapPosition) {
    let margin = 16.0;
    let mon_w = w - (margin * 2.0);
    let mon_h = h - (margin * 2.0);
    let x0 = margin;
    let y0 = margin;
    let radius = 10.0;

    // Outer screen frame (dark bezel)
    cr.save().ok();
    cr.new_sub_path();
    cr.arc(
        x0 + mon_w - radius,
        y0 + radius,
        radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    cr.arc(
        x0 + mon_w - radius,
        y0 + mon_h - radius,
        radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    cr.arc(
        x0 + radius,
        y0 + mon_h - radius,
        radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        x0 + radius,
        y0 + radius,
        radius,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();

    set_source(cr, theme.fg_alpha(0.05));
    cr.fill_preserve().ok();

    set_source(cr, theme.fg_alpha(0.30));
    cr.set_line_width(1.5);
    cr.stroke().ok();
    cr.restore().ok();

    // Grid guide lines (subtle dashed lines)
    cr.save().ok();
    set_source(cr, theme.fg_alpha(0.12));
    cr.set_line_width(1.0);

    // Half vertical
    cr.move_to(x0 + mon_w * 0.5, y0);
    cr.line_to(x0 + mon_w * 0.5, y0 + mon_h);
    // Half horizontal
    cr.move_to(x0, y0 + mon_h * 0.5);
    cr.line_to(x0 + mon_w, y0 + mon_h * 0.5);

    // Thirds vertical
    cr.move_to(x0 + mon_w * (1.0 / 3.0), y0);
    cr.line_to(x0 + mon_w * (1.0 / 3.0), y0 + mon_h);
    cr.move_to(x0 + mon_w * (2.0 / 3.0), y0);
    cr.line_to(x0 + mon_w * (2.0 / 3.0), y0 + mon_h);

    cr.stroke().ok();
    cr.restore().ok();

    // Highlight target snap region
    let (rx, ry, rw, rh) = match pos {
        WindowSnapPosition::LeftHalf => (x0, y0, mon_w * 0.5, mon_h),
        WindowSnapPosition::RightHalf => (x0 + mon_w * 0.5, y0, mon_w * 0.5, mon_h),
        WindowSnapPosition::TopHalf => (x0, y0, mon_w, mon_h * 0.5),
        WindowSnapPosition::BottomHalf => (x0, y0 + mon_h * 0.5, mon_w, mon_h * 0.5),
        WindowSnapPosition::Fullscreen => (x0, y0, mon_w, mon_h),
        WindowSnapPosition::Center => (
            x0 + mon_w * 0.15,
            y0 + mon_h * 0.1,
            mon_w * 0.7,
            mon_h * 0.8,
        ),
        WindowSnapPosition::TopLeftQuarter => (x0, y0, mon_w * 0.5, mon_h * 0.5),
        WindowSnapPosition::TopRightQuarter => (x0 + mon_w * 0.5, y0, mon_w * 0.5, mon_h * 0.5),
        WindowSnapPosition::BottomLeftQuarter => (x0, y0 + mon_h * 0.5, mon_w * 0.5, mon_h * 0.5),
        WindowSnapPosition::BottomRightQuarter => {
            (x0 + mon_w * 0.5, y0 + mon_h * 0.5, mon_w * 0.5, mon_h * 0.5)
        }
        WindowSnapPosition::FirstThird => (x0, y0, mon_w / 3.0, mon_h),
        WindowSnapPosition::CenterThird => (x0 + mon_w / 3.0, y0, mon_w / 3.0, mon_h),
        WindowSnapPosition::RightThird => (x0 + mon_w * (2.0 / 3.0), y0, mon_w / 3.0, mon_h),
        WindowSnapPosition::LeftTwoThirds => (x0, y0, mon_w * (2.0 / 3.0), mon_h),
        WindowSnapPosition::RightTwoThirds => {
            (x0 + mon_w * (1.0 / 3.0), y0, mon_w * (2.0 / 3.0), mon_h)
        }
    };

    let inner_pad = 4.0;
    let hx = rx + inner_pad;
    let hy = ry + inner_pad;
    let hw = rw - (inner_pad * 2.0);
    let hh = rh - (inner_pad * 2.0);
    let snap_radius = 6.0;

    cr.save().ok();
    cr.new_sub_path();
    cr.arc(
        hx + hw - snap_radius,
        hy + snap_radius,
        snap_radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    cr.arc(
        hx + hw - snap_radius,
        hy + hh - snap_radius,
        snap_radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    cr.arc(
        hx + snap_radius,
        hy + hh - snap_radius,
        snap_radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        hx + snap_radius,
        hy + snap_radius,
        snap_radius,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();

    // The target region is the selection, so it takes the accent.
    let (ar, ag, ab) = theme.accent;
    cr.set_source_rgba(ar, ag, ab, 0.30);
    cr.fill_preserve().ok();

    cr.set_source_rgba(ar, ag, ab, 0.90);
    cr.set_line_width(2.0);
    cr.stroke().ok();
    cr.restore().ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hint_keys_and_targets_are_unique() {
        let all: Vec<_> = HINT_ROWS.iter().flat_map(|row| row.iter()).collect();
        assert_eq!(all.len(), 15);
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.0, b.0, "one key, one snap position");
                assert!(a.2 != b.2, "one snap position per key: {}", a.1);
            }
        }
    }

    #[test]
    fn hint_rows_fit_five_homogeneous_columns() {
        let columns = HINT_ROWS.iter().map(|row| row.len()).max().unwrap_or(0);
        assert_eq!(columns, 5, "15 hints fill 5 columns by 3 rows");
        assert!(HINT_ROWS.iter().all(|row| row.len() <= columns));
    }
}
