//! The notice slide in its looks: a label, a headline, a line, then rows (each an icon, a text and
//! a small note; the first may be the large one, e.g. a phone number) and a footer, laid out in six
//! ways on the station's colour.

use dabforge_config::Notice;
use image::{GrayImage, Luma, Rgb, RgbImage};

use crate::draw::{self, Color};
use crate::styles::{accent_fill, Assets, Style};
use crate::text::Font;
use crate::{icons, H, W};

const WHITE: Color = [255, 255, 255];
const INK: Color = [14, 16, 22];
const GREY: Color = [178, 186, 200];

/// (id, name, what it looks like) of every look of the notice.
pub const NOTICE_LOOKS: [(&str, &str, &str); 6] = [
    ("bar", "Side bar", "set from the left, the main line in a box of colour"),
    ("banner", "Banner", "the headline on a band of colour across the top"),
    ("panel", "Panel", "a panel of colour with the icon, the words beside it"),
    ("frame", "Frame", "centred in a thin frame"),
    ("poster", "Poster", "the headline very large"),
    ("bubble", "Bubble", "the headline in a speech bubble"),
];

struct Row<'a> {
    icon: Option<&'a str>,
    text: &'a str,
    note: &'a str,
}

/// What a notice says, in the order it is laid out.
struct Content<'a> {
    label: String,
    headline: &'a str,
    line: &'a str,
    rows: Vec<Row<'a>>,
    footer: &'a str,
}

fn content(n: &Notice) -> Content<'_> {
    let icon = n.icon.as_deref().filter(|k| icons::ICONS.contains(k));
    let mut rows = Vec::new();
    if !n.big.trim().is_empty() || icon.is_some() {
        rows.push(Row { icon, text: n.big.trim(), note: "" });
    }
    for r in n.rows.iter().filter(|r| !r.text.trim().is_empty()).take(4 - rows.len().min(4)) {
        rows.push(Row { icon: r.icon.as_deref().filter(|k| icons::ICONS.contains(k)), text: r.text.trim(), note: r.note.trim() });
    }
    Content { label: n.label.trim().to_uppercase(), headline: n.headline.trim(), line: n.line.trim(), rows, footer: n.footer.trim() }
}

fn luma(c: Color) -> f32 {
    (0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2])) / 255.0
}

fn on(c: Color) -> Color {
    if luma(c) > 0.58 {
        INK
    } else {
        WHITE
    }
}

fn tone(c: Color, l: f32, s_max: f32) -> Color {
    let (h, _, s) = draw::rgb_to_hls(c);
    draw::hls_to_rgb(h, l, s.min(s_max))
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    [0, 1, 2].map(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8)
}

/// The colour of a notice when the station sets none.
const WARM: Color = [226, 80, 26];

struct Kit<'a> {
    fb: Font,
    fm: Font,
    accent: Color,
    base: Color,
    assets: &'a Assets,
}

impl Kit<'_> {
    /// One line of text fitted into `w`, drawn at the baseline; from the left or centred.
    #[allow(clippy::too_many_arguments)]
    fn line(&self, img: &mut RgbImage, bold: bool, text: &str, x: f32, base: f32, w: f32, size: u32, min: u32, color: Color, centre: bool) {
        if text.is_empty() {
            return;
        }
        let f = if bold { &self.fb } else { &self.fm };
        let (l, s) = f.fit_lines(text, w, size, min, 1);
        if centre {
            f.draw_centered(img, s, x + w / 2.0, base, &l[0], color);
        } else {
            f.draw(img, s, x, base, &l[0], color);
        }
    }

    /// The height the rows take: fewer rows are larger.
    fn rows_h(&self, rows: &[Row]) -> f32 {
        rows.iter().map(|r| self.row_h(rows.len(), r)).sum::<f32>() + 6.0 * rows.len().saturating_sub(1) as f32
    }

    fn row_size(count: usize) -> (u32, u32) {
        match count {
            0 | 1 => (27, 15),
            2 => (19, 13),
            _ => (15, 11),
        }
    }

    fn row_h(&self, count: usize, r: &Row) -> f32 {
        let (size, _) = Self::row_size(count);
        size as f32 * 1.25 + if r.note.is_empty() { 0.0 } else { 14.0 } + if count == 1 { 14.0 } else { 0.0 }
    }

    /// The rows from `y` down in a column of width `w`. `boxed`: a single row sits in a box of the
    /// accent colour. Returns the y after them.
    #[allow(clippy::too_many_arguments)]
    fn rows(&self, img: &mut RgbImage, rows: &[Row], x: f32, y: f32, w: f32, text: Color, centre: bool, boxed: bool) -> f32 {
        let mut y = y;
        let (size, min) = Self::row_size(rows.len());
        for r in rows {
            let h = self.row_h(rows.len(), r);
            let side = (size as f32 * 0.95).round() as u32;
            let gap = if r.icon.is_some() && !r.text.is_empty() { (size as f32 * 0.4).round() } else { 0.0 };
            let taken = r.icon.map_or(0.0, |_| side as f32 + gap);
            let single = rows.len() == 1;
            let pad = if single && boxed { 14.0 } else { 0.0 };
            let (line, s) = if r.text.is_empty() {
                (String::new(), size as f32)
            } else {
                let (l, s) = self.fb.fit_lines(r.text, w - taken - 2.0 * pad, size, min, 1);
                (l[0].clone(), s)
            };
            let tw = if line.is_empty() { 0.0 } else { self.fb.width(s, &line) };
            let total = taken + tw + 2.0 * pad;
            let x0 = if centre { (x + (w - total) / 2.0).round() } else { x };
            let line_h = size as f32 * 1.25 + if single { 14.0 } else { 0.0 };
            let (ink, icon_ink) = if single && boxed {
                let plate = draw::rounded_rect_layer(W, H, (x0, y, x0 + total, y + line_h), 10.0, 255);
                draw::fill_masked(img, self.accent, &plate, 0, 0, 1.0);
                (on(self.accent), on(self.accent))
            } else if single {
                (self.accent, self.accent)
            } else {
                (text, self.accent)
            };
            let mid = y + line_h / 2.0;
            let mut tx = x0 + pad;
            if let Some(kind) = r.icon {
                icons::icon(img, kind, tx as i32, (mid - side as f32 / 2.0).round() as i32, side, icon_ink);
                tx += side as f32 + gap;
            }
            if !line.is_empty() {
                self.fb.draw(img, s, tx, mid + s * 0.36, &line, ink);
            }
            if !r.note.is_empty() {
                let note_x = if centre { x } else { x0 + pad + taken };
                self.line(img, false, r.note, note_x, y + line_h + 10.0, if centre { w } else { w - taken - pad }, 11, 9, GREY, centre);
            }
            y += h + 6.0;
        }
        y
    }

    /// The logo with its lower edge at `bottom`: from x, or centred in the slide.
    fn logo(&self, img: &mut RgbImage, x: i32, bottom: i32, max_w: u32, max_h: u32, centre: bool) {
        if let Some(wide) = &self.assets.logo_wide {
            let l = draw::fit_logo(wide, max_w, max_h);
            let lx = if centre { (W as i32 - l.width() as i32) / 2 } else { x };
            draw::paste_rgba(img, &l, lx, bottom - l.height() as i32);
        } else if let Some(square) = &self.assets.logo {
            let s = max_h.min(30);
            let lx = if centre { (W as i32 - s as i32) / 2 } else { x };
            draw::paste_tile(img, square, lx, bottom - s as i32, s, 6.0, false, 0);
        }
    }

    fn has_logo(&self) -> bool {
        self.assets.logo_wide.is_some() || self.assets.logo.is_some()
    }
}

fn field(k: &Kit) -> RgbImage {
    draw::vertical_gradient(W, H, tone(k.base, 0.19, 0.6), tone(k.base, 0.08, 0.5))
}

/// Heights of the header lines that are there: (label, headline, line).
fn header_h(c: &Content, headline: f32) -> f32 {
    (if c.label.is_empty() { 0.0 } else { 18.0 }) + (if c.headline.is_empty() { 0.0 } else { headline + 6.0 }) + (if c.line.is_empty() { 0.0 } else { 20.0 })
}

fn bar(k: &Kit, c: &Content) -> RgbImage {
    let mut img = field(k);
    draw::fill_masked(&mut img, tone(k.base, 0.42, 0.8), &draw::ellipse_mask(W, H, (196.0, 110.0, 440.0, 354.0)), 0, 0, 0.22);
    draw::fill_masked(&mut img, tone(k.base, 0.50, 0.85), &draw::ellipse_mask(W, H, (236.0, 150.0, 400.0, 314.0)), 0, 0, 0.20);
    draw::fill_rect(&mut img, 0, 0, 5, H as i32, k.accent);
    let (x, w) = (24.0, 272.0);
    let room = if k.has_logo() { 194.0 } else { 224.0 };
    let total = header_h(c, 26.0) + k.rows_h(&c.rows) + if c.footer.is_empty() { 0.0 } else { 20.0 } + 8.0;
    let mut y = (14.0 + (room - 14.0 - total) / 2.0).max(12.0).round();
    if !c.label.is_empty() {
        k.fb.draw_spaced(&mut img, 11.0, x, y + 13.0, &c.label, k.accent, 1.5);
        y += 18.0;
    }
    if !c.headline.is_empty() {
        k.line(&mut img, true, c.headline, x, y + 23.0, w, 24, 14, WHITE, false);
        y += 32.0;
    }
    if !c.line.is_empty() {
        k.line(&mut img, false, c.line, x, y + 14.0, w, 14, 10, GREY, false);
        y += 20.0;
    }
    y = k.rows(&mut img, &c.rows, x, y + 6.0, w, WHITE, false, true);
    k.line(&mut img, false, c.footer, x, y + 12.0, w, 12, 9, GREY, false);
    k.logo(&mut img, x as i32, 228, 150, 26, false);
    img
}

fn banner(k: &Kit, c: &Content) -> RgbImage {
    let mut img = field(k);
    let ink = on(k.accent);
    let band = if c.label.is_empty() { 58 } else { 74 };
    draw::fill_rect(&mut img, 0, 0, W as i32, band, k.accent);
    let (x, w) = (18.0, 284.0);
    if !c.label.is_empty() {
        k.fb.draw_spaced(&mut img, 10.5, x, 22.0, &c.label, mix(ink, k.accent, 0.25), 1.5);
    }
    k.line(&mut img, true, c.headline, x, band as f32 - 18.0, w, 26, 14, ink, false);
    let room = if k.has_logo() { 196.0 } else { 228.0 };
    let total = (if c.line.is_empty() { 0.0 } else { 22.0 }) + k.rows_h(&c.rows) + if c.footer.is_empty() { 0.0 } else { 20.0 };
    let mut y = (band as f32 + 8.0 + (room - band as f32 - 8.0 - total) / 2.0).max(band as f32 + 8.0).round();
    if !c.line.is_empty() {
        k.line(&mut img, false, c.line, x, y + 15.0, w, 15, 10, [226, 230, 238], false);
        y += 24.0;
    }
    y = k.rows(&mut img, &c.rows, x, y, w, WHITE, false, false);
    k.line(&mut img, false, c.footer, x, y + 12.0, w, 12, 9, GREY, false);
    k.logo(&mut img, x as i32, 230, 150, 26, false);
    img
}

fn panel(k: &Kit, c: &Content) -> RgbImage {
    let mut img = field(k);
    let ink = on(k.accent);
    let pw = 92;
    draw::fill_rect(&mut img, 0, 0, pw, H as i32, k.accent);
    // the icon of the notice large on the panel; the logo under it
    let first = c.rows.iter().find_map(|r| r.icon);
    if let Some(kind) = first {
        icons::icon(&mut img, kind, (pw - 48) / 2, 70, 48, ink);
    }
    if let Some(square) = &k.assets.logo {
        draw::paste_tile(&mut img, square, (pw - 44) / 2, if first.is_some() { 164 } else { 98 }, 44, 9.0, false, 0);
    }
    let (x, w) = (pw as f32 + 16.0, (W as i32 - pw - 30) as f32);
    // the rows without their icon when there is only one: it is on the panel
    let rows: Vec<Row> = c.rows.iter().map(|r| Row { icon: if c.rows.len() == 1 { None } else { r.icon }, text: r.text, note: r.note }).collect();
    let total = header_h(c, 24.0) + k.rows_h(&rows) + if c.footer.is_empty() { 0.0 } else { 20.0 } + 6.0;
    let mut y = ((H as f32 - total) / 2.0).max(12.0).round();
    if !c.label.is_empty() {
        k.fb.draw_spaced(&mut img, 10.5, x, y + 13.0, &c.label, k.accent, 1.5);
        y += 18.0;
    }
    if !c.headline.is_empty() {
        k.line(&mut img, true, c.headline, x, y + 21.0, w, 22, 13, WHITE, false);
        y += 30.0;
    }
    if !c.line.is_empty() {
        k.line(&mut img, false, c.line, x, y + 14.0, w, 14, 10, GREY, false);
        y += 20.0;
    }
    y = k.rows(&mut img, &rows, x, y + 6.0, w, WHITE, false, false);
    k.line(&mut img, false, c.footer, x, y + 12.0, w, 12, 9, GREY, false);
    img
}

fn frame(k: &Kit, c: &Content) -> RgbImage {
    let mut img = RgbImage::from_pixel(W, H, Rgb(tone(k.base, 0.10, 0.5)));
    // a thin frame: an outer box of the accent with the ground put back inside
    draw::fill_masked(&mut img, k.accent, &draw::rounded_rect_layer(W, H, (10.0, 10.0, 310.0, 230.0), 12.0, 255), 0, 0, 1.0);
    draw::fill_masked(&mut img, tone(k.base, 0.12, 0.5), &draw::rounded_rect_layer(W, H, (12.0, 12.0, 308.0, 228.0), 10.0, 255), 0, 0, 1.0);
    let (x, w) = (26.0, 268.0);
    let room = if k.has_logo() { 190.0 } else { 220.0 };
    let total = header_h(c, 24.0) + k.rows_h(&c.rows) + if c.footer.is_empty() { 0.0 } else { 20.0 } + 6.0;
    let mut y = (20.0 + (room - 20.0 - total) / 2.0).max(18.0).round();
    if !c.label.is_empty() {
        let lw = k.fb.spaced_width(10.5, &c.label, 1.5);
        k.fb.draw_spaced(&mut img, 10.5, W as f32 / 2.0 - lw / 2.0, y + 13.0, &c.label, k.accent, 1.5);
        y += 18.0;
    }
    if !c.headline.is_empty() {
        k.line(&mut img, true, c.headline, x, y + 21.0, w, 22, 13, WHITE, true);
        y += 30.0;
    }
    if !c.line.is_empty() {
        k.line(&mut img, false, c.line, x, y + 14.0, w, 14, 10, GREY, true);
        y += 20.0;
    }
    y = k.rows(&mut img, &c.rows, x, y + 6.0, w, WHITE, true, false);
    k.line(&mut img, false, c.footer, x, y + 12.0, w, 12, 9, GREY, true);
    k.logo(&mut img, 0, 220, 130, 22, true);
    img
}

fn poster(k: &Kit, c: &Content) -> RgbImage {
    let mut img = RgbImage::from_pixel(W, H, Rgb([11, 11, 14]));
    let big = Font::get("anton");
    let (x, w) = (14.0, 292.0);
    let mut y = 14.0;
    if !c.label.is_empty() {
        k.fb.draw_spaced(&mut img, 10.5, x, y + 12.0, &c.label, k.accent, 1.5);
        y += 20.0;
    }
    if !c.headline.is_empty() {
        // as large as leaves room for what comes under it, above the logo
        let under = (if c.line.is_empty() { 0.0 } else { 22.0 }) + k.rows_h(&c.rows) + if c.footer.is_empty() { 0.0 } else { 18.0 } + 20.0;
        let upper = c.headline.to_uppercase();
        let (mut lines, mut s) = big.fit_lines(&upper, w, 44, 18, 3);
        for size in [38, 32, 27, 23, 20] {
            if y + lines.len() as f32 * (s * 1.04).round() + under <= if k.has_logo() { 200.0 } else { 230.0 } {
                break;
            }
            (lines, s) = big.fit_lines(&upper, w, size, 16, 2);
        }
        for l in &lines {
            y += (s * 1.04).round();
            big.draw(&mut img, s, x, y - (s * 0.1).round(), l, WHITE);
        }
        y += 8.0;
        draw::fill_rect(&mut img, x as i32, y as i32, x as i32 + 56, y as i32 + 3, k.accent);
        y += 12.0;
    }
    if !c.line.is_empty() {
        k.line(&mut img, false, c.line, x, y + 14.0, w, 14, 10, GREY, false);
        y += 22.0;
    }
    y = k.rows(&mut img, &c.rows, x, y, w, WHITE, false, false);
    k.line(&mut img, false, c.footer, x, y + 12.0, 180.0, 12, 9, GREY, false);
    k.logo(&mut img, 204, 230, 104, 26, false);
    img
}

fn bubble(k: &Kit, c: &Content) -> RgbImage {
    let mut img = field(k);
    let ink = on(k.accent);
    // the bubble with its tail, as wide as the slide allows
    let (bx0, by0, bx1) = (16.0, 14.0, 304.0);
    let bh = if c.label.is_empty() { 58.0 } else { 74.0 };
    let mut mask = draw::rounded_rect_layer(W, H, (bx0, by0, bx1, by0 + bh), 16.0, 255);
    let tail: GrayImage = GrayImage::from_fn(W, H, |x, y| {
        let (fx, fy) = (x as f32 - 44.0, y as f32 - (by0 + bh - 1.0));
        Luma([if (0.0..=16.0).contains(&fy) && (0.0..=22.0 - fy * 1.375).contains(&fx) { 255 } else { 0 }])
    });
    for (m, t) in mask.pixels_mut().zip(tail.pixels()) {
        m.0[0] = m.0[0].max(t.0[0]);
    }
    draw::fill_masked(&mut img, k.accent, &mask, 0, 0, 1.0);
    let (x, w) = (32.0, 256.0);
    if !c.label.is_empty() {
        k.fb.draw_spaced(&mut img, 10.5, x, by0 + 22.0, &c.label, mix(ink, k.accent, 0.25), 1.5);
    }
    k.line(&mut img, true, c.headline, x, by0 + bh - 18.0, w, 25, 13, ink, false);
    let top = by0 + bh + 20.0;
    let room = 228.0;
    let total = (if c.line.is_empty() { 0.0 } else { 22.0 }) + k.rows_h(&c.rows) + if c.footer.is_empty() { 0.0 } else { 20.0 };
    let mut y = (top + (room - top - total) / 2.0).max(top).round();
    if !c.line.is_empty() {
        k.line(&mut img, false, c.line, 24.0, y + 15.0, 272.0, 15, 10, [226, 230, 238], false);
        y += 24.0;
    }
    y = k.rows(&mut img, &c.rows, 24.0, y, 272.0, WHITE, false, false);
    k.line(&mut img, false, c.footer, 24.0, y + 12.0, 170.0, 12, 9, GREY, false);
    // the logo in the corner the text leaves free
    k.logo(&mut img, 204, 230, 98, 24, false);
    img
}

/// The notice in a look by its id (the first look for a name that is none).
pub fn render(look: &str, st: &Style, assets: &Assets, n: &Notice) -> RgbImage {
    // the colour set for the notices, else the station's own, else the logo's when the station
    // takes its colours from the logo, else a warm orange: a notice has no cover to take one from
    let logo = || assets.logo.as_ref().and_then(draw::vivid_color);
    let own = st
        .notice_colour
        .or_else(|| match st.colours.as_str() {
            "logo" => logo().or(st.accent),
            _ => st.accent,
        })
        .unwrap_or(WARM);
    let font = |set: &str, default: &str| Font::get(if set.is_empty() { default } else { set });
    let k = Kit { fb: font(&st.font_artist, "montserrat-extrabold"), fm: font(&st.font_song, "montserrat-medium"), accent: accent_fill(own), base: own, assets };
    let c = content(n);
    match look {
        "banner" => banner(&k, &c),
        "panel" => panel(&k, &c),
        "frame" => frame(&k, &c),
        "poster" => poster(&k, &c),
        "bubble" => bubble(&k, &c),
        _ => bar(&k, &c),
    }
}
