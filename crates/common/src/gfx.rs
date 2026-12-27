//! Fluent / Glassmorphism 2D renderer for UEFI GOP & double-buffered kernel desktop.
//! Supports alpha blending, rounded rectangles, feathered shadows, procedural Aurora
//! wallpaper, and full UTF-8 Latin + Cyrillic text rendering.

use crate::bootinfo::FramebufferInfo;
use crate::config::AccentTheme;
use crate::font::{glyph_char, GLYPH_H, GLYPH_W};

pub struct Canvas {
    pub fb: FramebufferInfo,
    pub backbuf: Option<*mut u32>,
}

#[inline]
pub fn blend_rgb(dst: u32, src: u32, alpha: u8) -> u32 {
    let a = alpha as u32;
    let ia = 255 - a;
    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;
    let r = (sr * a + dr * ia) / 255;
    let g = (sg * a + dg * ia) / 255;
    let b = (sb * a + db * ia) / 255;
    (r << 16) | (g << 8) | b
}

#[inline]
pub fn aurora_pixel(x: usize, y: usize, w: usize, h: usize, theme: AccentTheme) -> u32 {
    let wy = y as u64;
    let wh = h.max(1) as u64;
    let ww = w.max(1) as u64;

    // Deep midnight base gradient
    let mut r = 8u32 + ((12 * (wh - wy)) / wh) as u32;
    let mut g = 11u32 + ((14 * (wh - wy)) / wh) as u32;
    let mut b = 26u32 + ((28 * (wh - wy)) / wh) as u32;

    let c1 = theme.rgb();
    let c2 = theme.secondary_rgb();

    // Orb 1: sweeping accent bloom (upper-right / center-right)
    let dx1 = (x as i64) - ((ww * 68 / 100) as i64);
    let dy1 = (y as i64) - ((wh * 32 / 100) as i64);
    let max_d1 = (ww * ww / 3) as i64;
    let d1 = dx1 * dx1 + dy1 * dy1;
    if d1 < max_d1 {
        let s = (((max_d1 - d1) * 145) / max_d1) as u32;
        let t = (s * s) / 255;
        r = (r + (((c1 >> 16) & 0xFF) * t) / 255).min(255);
        g = (g + (((c1 >> 8) & 0xFF) * t) / 255).min(255);
        b = (b + ((c1 & 0xFF) * t) / 255).min(255);
    }

    // Orb 2: secondary aurora bloom (lower-left)
    let dx2 = (x as i64) - ((ww * 24 / 100) as i64);
    let dy2 = (y as i64) - ((wh * 72 / 100) as i64);
    let max_d2 = (ww * ww / 3) as i64;
    let d2 = dx2 * dx2 + dy2 * dy2;
    if d2 < max_d2 {
        let s = (((max_d2 - d2) * 135) / max_d2) as u32;
        let t = (s * s) / 255;
        r = (r + (((c2 >> 16) & 0xFF) * t) / 255).min(255);
        g = (g + (((c2 >> 8) & 0xFF) * t) / 255).min(255);
        b = (b + ((c2 & 0xFF) * t) / 255).min(255);
    }

    // Subtle central Win11-style bloom petal
    let dx3 = (x as i64) - ((ww * 46 / 100) as i64);
    let dy3 = (y as i64) - ((wh * 52 / 100) as i64);
    let max_d3 = (ww * ww / 7) as i64;
    let d3 = dx3 * dx3 + dy3 * dy3;
    if d3 < max_d3 {
        let s = (((max_d3 - d3) * 85) / max_d3) as u32;
        let t = (s * s) / 255;
        r = (r + ((((c1 >> 16) & 0xFF) + 120) * t) / 510).min(255);
        g = (g + ((((c1 >> 8) & 0xFF) + 140) * t) / 510).min(255);
        b = (b + (((c1 & 0xFF) + 220) * t) / 510).min(255);
    }

    // Delicate 1-bit dither to prevent gradient banding
    let dither = ((x ^ y) & 1) as u32;
    r = (r + dither).min(255);
    g = (g + dither).min(255);
    b = (b + dither).min(255);

    (r << 16) | (g << 8) | b
}

impl Canvas {
    pub fn new(fb: FramebufferInfo) -> Self {
        Self { fb, backbuf: None }
    }

    pub fn with_backbuffer(fb: FramebufferInfo, buf: *mut u32) -> Self {
        Self { fb, backbuf: Some(buf) }
    }

    pub fn present(&mut self) {
        let Some(src) = self.backbuf else { return };
        let dst = self.fb.base as *mut u32;
        if dst.is_null() {
            return;
        }
        let w = self.width();
        let h = self.height();
        let stride = self.fb.stride as usize;
        unsafe {
            if stride == w {
                core::ptr::copy_nonoverlapping(src, dst, w * h);
            } else {
                for row in 0..h {
                    core::ptr::copy_nonoverlapping(src.add(row * w), dst.add(row * stride), w);
                }
            }
        }
    }

    #[inline]
    pub fn width(&self) -> usize {
        self.fb.width as usize
    }

    #[inline]
    pub fn height(&self) -> usize {
        self.fb.height as usize
    }

    #[inline]
    fn encode(&self, rgb: u32) -> u32 {
        if self.fb.is_bgr != 0 {
            rgb & 0x00FF_FFFF
        } else {
            let r = (rgb >> 16) & 0xFF;
            let g = (rgb >> 8) & 0xFF;
            let b = rgb & 0xFF;
            (b << 16) | (g << 8) | r
        }
    }

    #[inline]
    fn decode(&self, raw: u32) -> u32 {
        if self.fb.is_bgr != 0 {
            raw & 0x00FF_FFFF
        } else {
            let b = (raw >> 16) & 0xFF;
            let g = (raw >> 8) & 0xFF;
            let r = raw & 0xFF;
            (r << 16) | (g << 8) | b
        }
    }

    #[inline]
    pub fn get_pixel(&self, x: usize, y: usize) -> u32 {
        if x >= self.width() || y >= self.height() {
            return 0;
        }
        unsafe {
            if let Some(buf) = self.backbuf {
                self.decode(*buf.add(y * self.width() + x))
            } else {
                let ptr = self.fb.base as *const u32;
                if ptr.is_null() {
                    0
                } else {
                    self.decode(ptr.add(y * self.fb.stride as usize + x).read_volatile())
                }
            }
        }
    }

    #[inline]
    pub fn put_pixel(&mut self, x: usize, y: usize, rgb: u32) {
        if x >= self.width() || y >= self.height() {
            return;
        }
        let color = self.encode(rgb);
        unsafe {
            if let Some(buf) = self.backbuf {
                *buf.add(y * self.width() + x) = color;
            } else {
                let ptr = self.fb.base as *mut u32;
                if !ptr.is_null() {
                    ptr.add(y * self.fb.stride as usize + x).write_volatile(color);
                }
            }
        }
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: usize, y: usize, rgb: u32, alpha: u8) {
        if x >= self.width() || y >= self.height() {
            return;
        }
        if alpha == 255 {
            self.put_pixel(x, y, rgb);
            return;
        }
        if alpha == 0 {
            return;
        }
        let dst = self.get_pixel(x, y);
        self.put_pixel(x, y, blend_rgb(dst, rgb, alpha));
    }

    pub fn draw_aurora_wallpaper(&mut self, theme: AccentTheme) {
        let w = self.width();
        let h = self.height();
        for y in 0..h {
            for x in 0..w {
                let rgb = aurora_pixel(x, y, w, h, theme);
                self.put_pixel(x, y, rgb);
            }
        }
    }

    pub fn clear(&mut self, rgb: u32) {
        self.fill_rect(0, 0, self.width(), self.height(), rgb);
    }

    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, rgb: u32) {
        let color = self.encode(rgb);
        let max_x = (x + w).min(self.width());
        let max_y = (y + h).min(self.height());
        if let Some(buf) = self.backbuf {
            let bw = self.width();
            for row in y..max_y {
                let row_ptr = unsafe { buf.add(row * bw) };
                for col in x..max_x {
                    unsafe {
                        *row_ptr.add(col) = color;
                    }
                }
            }
            return;
        }
        let ptr = self.fb.base as *mut u32;
        if ptr.is_null() {
            return;
        }
        let stride = self.fb.stride as usize;
        for row in y..max_y {
            let row_ptr = unsafe { ptr.add(row * stride) };
            for col in x..max_x {
                unsafe {
                    row_ptr.add(col).write_volatile(color);
                }
            }
        }
    }

    pub fn fill_rect_alpha(&mut self, x: usize, y: usize, w: usize, h: usize, rgb: u32, alpha: u8) {
        let max_x = (x + w).min(self.width());
        let max_y = (y + h).min(self.height());
        for row in y..max_y {
            for col in x..max_x {
                self.blend_pixel(col, row, rgb, alpha);
            }
        }
    }

    pub fn fill_rounded_rect(&mut self, x: usize, y: usize, w: usize, h: usize, r: usize, rgb: u32) {
        self.fill_rounded_rect_alpha(x, y, w, h, r, rgb, 255);
    }

    pub fn fill_rounded_rect_alpha(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        r: usize,
        rgb: u32,
        alpha: u8,
    ) {
        if w == 0 || h == 0 {
            return;
        }
        let rad = r.min(w / 2).min(h / 2);
        if rad == 0 {
            if alpha == 255 {
                self.fill_rect(x, y, w, h, rgb);
            } else {
                self.fill_rect_alpha(x, y, w, h, rgb, alpha);
            }
            return;
        }
        let rr = (rad * rad) as isize;
        for dy in 0..h {
            let py = y + dy;
            if py >= self.height() {
                break;
            }
            let inset = if dy < rad {
                let yy = (rad - 1 - dy) as isize;
                corner_inset(rad, yy, rr)
            } else if dy >= h - rad {
                let yy = (dy - (h - rad)) as isize;
                corner_inset(rad, yy, rr)
            } else {
                0
            };
            let start_x = x + inset;
            let span = w.saturating_sub(inset * 2);
            if alpha == 255 {
                self.fill_rect(start_x, py, span, 1, rgb);
            } else {
                let end_x = (start_x + span).min(self.width());
                for px in start_x..end_x {
                    self.blend_pixel(px, py, rgb, alpha);
                }
            }
        }
    }

    pub fn stroke_rounded_rect_alpha(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        r: usize,
        rgb: u32,
        alpha: u8,
    ) {
        if w < 2 || h < 2 {
            return;
        }
        let rad = r.min(w / 2).min(h / 2);
        let rr = (rad * rad) as isize;
        for dy in 0..h {
            let py = y + dy;
            if py >= self.height() {
                break;
            }
            let inset = if dy < rad {
                corner_inset(rad, (rad - 1 - dy) as isize, rr)
            } else if dy >= h - rad {
                corner_inset(rad, (dy - (h - rad)) as isize, rr)
            } else {
                0
            };
            let lx = x + inset;
            let rx = (x + w).saturating_sub(inset + 1);
            if dy == 0 || dy + 1 == h {
                for px in lx..=rx {
                    self.blend_pixel(px, py, rgb, alpha);
                }
            } else {
                self.blend_pixel(lx, py, rgb, alpha);
                if rx != lx {
                    self.blend_pixel(rx, py, rgb, alpha);
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: usize, cy: usize, r: usize, rgb: u32) {
        let rr = (r * r) as isize;
        let ri = r as isize;
        for dy in -ri..=ri {
            let py = cy as isize + dy;
            if py < 0 || py as usize >= self.height() {
                continue;
            }
            for dx in -ri..=ri {
                if dx * dx + dy * dy <= rr {
                    let px = cx as isize + dx;
                    if px >= 0 && (px as usize) < self.width() {
                        self.put_pixel(px as usize, py as usize, rgb);
                    }
                }
            }
        }
    }

    /// Frosted glass Acrylic/Mica panel with feathered drop shadow and crisp specular rim.
    pub fn draw_glass_panel(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        r: usize,
        tint: u32,
        tint_alpha: u8,
        border_rgb: u32,
        border_alpha: u8,
        shadow: bool,
    ) {
        if shadow {
            self.fill_rounded_rect_alpha(x + 4, y + 6, w, h, r, 0x02040A, 90);
            self.fill_rounded_rect_alpha(x + 2, y + 3, w, h, r, 0x02040A, 80);
        }
        self.fill_rounded_rect_alpha(x, y, w, h, r, tint, tint_alpha);
        self.stroke_rounded_rect_alpha(x, y, w, h, r, border_rgb, border_alpha);
        // Subtle Fluent top specular edge
        if w > r * 2 + 8 {
            self.fill_rect_alpha(x + r + 2, y + 1, w - r * 2 - 4, 1, 0xFFFFFF, 46);
        }
    }

    pub fn rect_outline(&mut self, x: usize, y: usize, w: usize, h: usize, t: usize, rgb: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.fill_rect(x, y, w, t, rgb);
        self.fill_rect(x, y + h.saturating_sub(t), w, t, rgb);
        self.fill_rect(x, y, t, h, rgb);
        self.fill_rect(x + w.saturating_sub(t), y, t, h, rgb);
    }

    pub fn draw_panel(&mut self, x: usize, y: usize, w: usize, h: usize, bg: u32, border: u32) {
        self.fill_rounded_rect(x, y, w, h, 8, bg);
        self.stroke_rounded_rect_alpha(x, y, w, h, 8, border, 230);
    }

    pub fn draw_char_utf8(
        &mut self,
        x: usize,
        y: usize,
        ch: char,
        fg: u32,
        bg: Option<u32>,
        sx: usize,
        sy: usize,
    ) {
        let rows = glyph_char(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..GLYPH_W {
                let on = (bits & (0x80 >> rx)) != 0;
                if on {
                    self.fill_rect(x + rx * sx, y + ry * sy, sx, sy, fg);
                } else if let Some(b) = bg {
                    self.fill_rect(x + rx * sx, y + ry * sy, sx, sy, b);
                }
            }
        }
    }

    pub fn draw_char(&mut self, x: usize, y: usize, ch: u8, fg: u32, bg: Option<u32>, sx: usize, sy: usize) {
        self.draw_char_utf8(x, y, ch as char, fg, bg, sx, sy);
    }

    pub fn draw_str(&mut self, x: usize, y: usize, s: &str, fg: u32, bg: Option<u32>, sx: usize, sy: usize) {
        let step = GLYPH_W * sx;
        let mut cx = x;
        let mut cy = y;
        for ch in s.chars() {
            if ch == '\n' {
                cx = x;
                cy += GLYPH_H * sy + 4;
                continue;
            }
            if cx + step > self.width() {
                break;
            }
            self.draw_char_utf8(cx, cy, ch, fg, bg, sx, sy);
            cx += step;
        }
    }

    /// Semibold header text (1px horizontal faux-bold, crisp at native 8x8 or 2x).
    pub fn draw_str_bold(&mut self, x: usize, y: usize, s: &str, fg: u32, sx: usize, sy: usize) {
        self.draw_str(x, y, s, fg, None, sx, sy);
        self.draw_str(x + 1, y, s, fg, None, sx, sy);
    }

    pub fn text_width(s: &str, sx: usize) -> usize {
        s.chars().count() * GLYPH_W * sx
    }

    pub fn draw_str_centered(&mut self, y: usize, s: &str, fg: u32, bg: Option<u32>, sx: usize, sy: usize) {
        let tw = Self::text_width(s, sx);
        let x = self.width().saturating_sub(tw) / 2;
        self.draw_str(x, y, s, fg, bg, sx, sy);
    }

    pub fn draw_progress(&mut self, x: usize, y: usize, w: usize, h: usize, pct: usize, accent: u32) {
        let pct = pct.min(100);
        let r = h / 2;
        self.fill_rounded_rect_alpha(x, y, w, h, r, 0x050814, 180);
        self.stroke_rounded_rect_alpha(x, y, w, h, r, 0xFFFFFF, 45);
        let inner = w.saturating_sub(4);
        let fill_w = (inner * pct) / 100;
        if fill_w > 4 {
            self.fill_rounded_rect(x + 2, y + 2, fill_w, h.saturating_sub(4), h.saturating_sub(4) / 2, accent);
        }
    }

    /// Smooth geometric crab emblem for KrabOS branding.
    pub fn draw_crab_logo(&mut self, x: usize, y: usize, px: usize, color: u32) {
        const ART: [&[u8]; 9] = [
            b"..#.......#..",
            b".###.....###.",
            b".##..###..##.",
            b"..#########..",
            b".##.#####.##.",
            b"#############",
            b"#.##.###.##.#",
            b"...#.#.#.#...",
            b"..#..#.#..#..",
        ];
        for (ry, row) in ART.iter().enumerate() {
            for (rx, &c) in row.iter().enumerate() {
                if c == b'#' {
                    self.fill_rect(x + rx * px, y + ry * px, px, px, color);
                }
            }
        }
        self.fill_rect(x + 4 * px, y + 4 * px, px, px, 0x0A0F1F);
        self.fill_rect(x + 8 * px, y + 4 * px, px, px, 0x0A0F1F);
    }

    /// Modern pointer cursor with subtle drop shadow.
    pub fn draw_cursor(&mut self, x: usize, y: usize, accent: u32) {
        const ARROW: [&[u8]; 14] = [
            b"X.........",
            b"XX........",
            b"X#X.......",
            b"X##X......",
            b"X###X.....",
            b"X####X....",
            b"X#####X...",
            b"X######X..",
            b"X#######X.",
            b"X########X",
            b"X####XXXXX",
            b"X#X##X....",
            b"XX.X##X...",
            b"X...XX....",
        ];
        // Soft shadow pass
        for (ry, row) in ARROW.iter().enumerate() {
            for (rx, &c) in row.iter().enumerate() {
                if c != b'.' {
                    self.blend_pixel(x + rx + 2, y + ry + 2, 0x02040A, 110);
                }
            }
        }
        // Crisp pointer pass
        for (ry, row) in ARROW.iter().enumerate() {
            for (rx, &c) in row.iter().enumerate() {
                match c {
                    b'X' => self.put_pixel(x + rx, y + ry, 0x0A0F1F),
                    b'#' => self.put_pixel(x + rx, y + ry, if ry < 9 { 0xF8FAFC } else { accent }),
                    _ => {}
                }
            }
        }
    }
}

#[inline]
fn corner_inset(rad: usize, dy: isize, rr: isize) -> usize {
    for dx in 0..rad {
        let xx = (rad - 1 - dx) as isize;
        if xx * xx + dy * dy <= rr {
            return dx;
        }
    }
    rad
}
