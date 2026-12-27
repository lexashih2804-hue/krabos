use crate::bootinfo::FramebufferInfo;
use crate::font::{glyph, GLYPH_H, GLYPH_W};

pub struct Canvas {
    pub fb: FramebufferInfo,
    pub backbuf: Option<*mut u32>,
}

impl Canvas {
    pub fn new(fb: FramebufferInfo) -> Self {
        Self { fb, backbuf: None }
    }

    /// Render all drawing commands into a RAM backbuffer to eliminate flicker.
    pub fn with_backbuffer(fb: FramebufferInfo, buf: *mut u32) -> Self {
        Self { fb, backbuf: Some(buf) }
    }

    /// Copy rendered frame from RAM backbuffer to the hardware GOP framebuffer.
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
            rgb & 0x00FF_FFFF // BGRX little-endian memory layout: [B, G, R, X] == 0x00RRGGBB
        } else {
            let r = (rgb >> 16) & 0xFF;
            let g = (rgb >> 8) & 0xFF;
            let b = rgb & 0xFF;
            (b << 16) | (g << 8) | r
        }
    }

    #[inline]
    pub fn put_pixel(&mut self, x: usize, y: usize, rgb: u32) {
        if x >= self.fb.width as usize || y >= self.fb.height as usize {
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

    pub fn draw_cursor(&mut self, x: usize, y: usize, accent: u32) {
        const ARROW: [&[u8]; 12] = [
            b"X.......",
            b"XX......",
            b"X#X.....",
            b"X##X....",
            b"X###X...",
            b"X####X..",
            b"X#####X.",
            b"X######X",
            b"X###XXXX",
            b"X#X#X...",
            b"XX.X#X..",
            b"X...XX..",
        ];
        for (ry, row) in ARROW.iter().enumerate() {
            for (rx, &c) in row.iter().enumerate() {
                match c {
                    b'X' => self.put_pixel(x + rx, y + ry, 0x090D16),
                    b'#' => self.put_pixel(x + rx, y + ry, if rx + ry < 7 { 0xFFFFFF } else { accent }),
                    _ => {}
                }
            }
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
        self.fill_rect(x, y, w, h, bg);
        self.rect_outline(x, y, w, h, 2, border);
    }

    pub fn draw_char(&mut self, x: usize, y: usize, ch: u8, fg: u32, bg: Option<u32>, sx: usize, sy: usize) {
        let rows = glyph(ch);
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

    pub fn draw_str(&mut self, x: usize, y: usize, s: &str, fg: u32, bg: Option<u32>, sx: usize, sy: usize) {
        let step = GLYPH_W * sx;
        let mut cx = x;
        let mut cy = y;
        for b in s.bytes() {
            if b == b'\n' {
                cx = x;
                cy += GLYPH_H * sy + 4;
                continue;
            }
            if cx + step > self.width() {
                break;
            }
            self.draw_char(cx, cy, b, fg, bg, sx, sy);
            cx += step;
        }
    }

    pub fn draw_str_centered(&mut self, y: usize, s: &str, fg: u32, bg: Option<u32>, sx: usize, sy: usize) {
        let tw = s.len() * GLYPH_W * sx;
        let x = self.width().saturating_sub(tw) / 2;
        self.draw_str(x, y, s, fg, bg, sx, sy);
    }

    pub fn draw_progress(&mut self, x: usize, y: usize, w: usize, h: usize, pct: usize, accent: u32) {
        let pct = pct.min(100);
        self.draw_panel(x, y, w, h, 0x0B1120, 0x334155);
        let inner = w.saturating_sub(6);
        let fill_w = inner * pct / 100;
        if fill_w > 0 {
            self.fill_rect(x + 3, y + 3, fill_w, h.saturating_sub(6), accent);
        }
    }

    /// Tiny geometric crab logo (pixel art) for KrabOS branding.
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
        // Cute eyes
        self.fill_rect(x + 4 * px, y + 4 * px, px, px, 0x0F172A);
        self.fill_rect(x + 8 * px, y + 4 * px, px, px, 0x0F172A);
    }
}
