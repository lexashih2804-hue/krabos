//! KrabOS 0.3 Aurora — Fluent glassmorphism desktop, floating centered dock,
//! rounded overlapping windows (minimize/maximize/close/drag), Start Menu,
//! live EN/RU Cyrillic UI, and 6 native apps over real Rust drivers.

use core::sync::atomic::Ordering;

use common::bootinfo::BootInfo;
use common::config::{AccentTheme, BufWriter, Language, OsConfig};
use common::fat32::{DirEntry, Fat32Fs};
use common::font::GLYPH_W;
use common::gfx::{aurora_pixel, Canvas};

use crate::arch::{self, KeyEvent, TICKS};
use crate::drivers::ahci::AhciDisk;
use crate::drivers::mouse;
use crate::drivers::pci::PciDevice;
use crate::drivers::rtc;

const MAX_BB_W: usize = 1280;
const MAX_BB_H: usize = 800;

#[repr(C, align(4096))]
struct FbBuf([u32; MAX_BB_W * MAX_BB_H]);

static mut BACKBUF: FbBuf = FbBuf([0; MAX_BB_W * MAX_BB_H]);
static mut WALLBUF: FbBuf = FbBuf([0; MAX_BB_W * MAX_BB_H]);

const NUM_APPS: usize = 6;
const APP_FILES: usize = 0;
const APP_NOTES: usize = 1;
const APP_DEVICES: usize = 2;
const APP_MONITOR: usize = 3;
const APP_SETTINGS: usize = 4;
const APP_SNAKE: usize = 5;

const C_OK: u32 = 0x34D399;
const C_ERR: u32 = 0xF87171;
const C_WARN: u32 = 0xFBBF24;
const C_TEXT: u32 = 0xF1F5F9;
const C_MUTED: u32 = 0xCBD5E1;

#[derive(Clone, Copy)]
struct Window {
    open: bool,
    minimized: bool,
    maximized: bool,
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    rx: i32,
    ry: i32,
    rw: usize,
    rh: usize,
}

pub struct Desktop<'a> {
    canvas: Canvas,
    info: &'a BootInfo,
    cfg: OsConfig,
    pci_devs: &'a [PciDevice],
    ahci: Option<AhciDisk>,
    fat32: Option<Fat32Fs>,
    cpu_vendor: [u8; 12],
    cpu_brand: [u8; 48],
    cpu_brand_len: usize,
    wins: [Window; NUM_APPS],
    z_order: [usize; NUM_APPS],
    dragging: Option<(usize, i32, i32)>,
    prev_left: bool,
    start_open: bool,
    dirty: bool,
    last_sec: u64,
    last_blink: u64,
    cursor_on: bool,
    wall_cached: bool,

    // Files
    cur_dir_cluster: u32,
    cur_dir_label: [u8; 16],
    cur_dir_label_len: usize,
    dir_entries: [DirEntry; 16],
    dir_count: usize,
    files_status: &'static str,

    // Notes
    note_name: [u8; 16],
    note_name_len: usize,
    note_dir_cluster: u32,
    note_buf: [u8; 512],
    note_len: usize,
    note_status: &'static str,

    settings_status: &'static str,

    // Monitor sparkline
    activity: [u8; 32],
    activity_idx: usize,

    // Snake
    snake_body: [(usize, usize); 128],
    snake_len: usize,
    snake_dir: (isize, isize),
    snake_food: (usize, usize),
    snake_score: u32,
    snake_alive: bool,
    snake_seed: u64,
    snake_tick: u64,
}

impl<'a> Desktop<'a> {
    pub fn new(
        info: &'a BootInfo,
        cfg: OsConfig,
        pci_devs: &'a [PciDevice],
        mut ahci: Option<AhciDisk>,
    ) -> Self {
        let fb = info.fb;
        let canvas = if (fb.width as usize) <= MAX_BB_W && (fb.height as usize) <= MAX_BB_H {
            Canvas::with_backbuffer(fb, unsafe { core::ptr::addr_of_mut!(BACKBUF.0) as *mut u32 })
        } else {
            Canvas::new(fb)
        };

        let mut cpu_vendor = [0u8; 12];
        arch::cpu_vendor(&mut cpu_vendor);
        let mut cpu_brand = [0u8; 48];
        let cpu_brand_len = arch::cpu_brand(&mut cpu_brand);

        let fat32 = if let Some(ref mut d) = ahci {
            Fat32Fs::mount(d).ok()
        } else {
            None
        };

        let w = fb.width as i32;
        let open_default = !cfg.minimal_preset;
        let wins = [
            Window { open: open_default, minimized: false, maximized: false, x: (w - 426).max(120), y: 48, w: 392, h: 332, rx: 0, ry: 0, rw: 392, rh: 332 },
            Window { open: false,        minimized: false, maximized: false, x: 240, y: 112, w: 484, h: 356, rx: 0, ry: 0, rw: 484, rh: 356 },
            Window { open: open_default, minimized: false, maximized: false, x: 112, y: 48,  w: 468, h: 454, rx: 0, ry: 0, rw: 468, rh: 454 },
            Window { open: false,        minimized: false, maximized: false, x: 290, y: 140, w: 456, h: 300, rx: 0, ry: 0, rw: 456, rh: 300 },
            Window { open: false,        minimized: false, maximized: false, x: 230, y: 120, w: 466, h: 368, rx: 0, ry: 0, rw: 466, rh: 368 },
            Window { open: false,        minimized: false, maximized: false, x: 310, y: 116, w: 372, h: 306, rx: 0, ry: 0, rw: 372, rh: 306 },
        ];

        let mut d = Self {
            canvas,
            info,
            cfg,
            pci_devs,
            ahci,
            fat32,
            cpu_vendor,
            cpu_brand,
            cpu_brand_len,
            wins,
            z_order: [APP_NOTES, APP_MONITOR, APP_SETTINGS, APP_SNAKE, APP_FILES, APP_DEVICES],
            dragging: None,
            prev_left: false,
            start_open: false,
            dirty: true,
            last_sec: u64::MAX,
            last_blink: 0,
            cursor_on: true,
            wall_cached: false,
            cur_dir_cluster: 2,
            cur_dir_label: *b"/               ",
            cur_dir_label_len: 1,
            dir_entries: [DirEntry::empty(); 16],
            dir_count: 0,
            files_status: "OK",
            note_name: [0; 16],
            note_name_len: 0,
            note_dir_cluster: 2,
            note_buf: [0; 512],
            note_len: 0,
            note_status: "Ready",
            settings_status: "",
            activity: [3; 32],
            activity_idx: 0,
            snake_body: [(0, 0); 128],
            snake_len: 4,
            snake_dir: (1, 0),
            snake_food: (14, 7),
            snake_score: 0,
            snake_alive: true,
            snake_seed: arch::read_tsc() | 1,
            snake_tick: 0,
        };
        d.rebuild_wallpaper();
        d.set_note_target(2, "NOTES.TXT");
        d.set_note_text(if d.cfg.lang == Language::Ru {
            "Привет, KrabOS 0.3!\nНажми Сохранить для записи на диск через AHCI + FAT32."
        } else {
            "Welcome to KrabOS 0.3!\nClick Save to persist to disk via AHCI + FAT32."
        });
        d.reload_dir(2, "/");
        d.reset_snake();
        if let (Some(fs), Some(ref mut disk)) = (d.fat32, &mut d.ahci) {
            if let Ok(Some(os_dir)) = fs.find_entry(disk, fs.root_cluster, "OS") {
                d.note_dir_cluster = os_dir.first_cluster;
                if let Ok(Some(notes)) = fs.find_entry(disk, os_dir.first_cluster, "NOTES.TXT") {
                    if let Ok(n) = fs.read_file(disk, &notes, &mut d.note_buf) {
                        d.note_len = n;
                        d.note_status = "Loaded \\OS\\NOTES.TXT";
                    }
                }
            }
        }
        d
    }

    pub fn has_ahci(&self) -> bool { self.ahci.is_some() }
    pub fn has_fat32(&self) -> bool { self.fat32.is_some() }

    fn t<'b>(&self, en: &'b str, ru: &'b str) -> &'b str {
        if self.cfg.lang == Language::Ru { ru } else { en }
    }

    fn app_title(&self, id: usize) -> &'static str {
        match (self.cfg.lang, id) {
            (Language::Ru, APP_FILES) => "Файлы (FAT32)",
            (Language::Ru, APP_NOTES) => "Заметки",
            (Language::Ru, APP_DEVICES) => "Устройства и драйверы",
            (Language::Ru, APP_MONITOR) => "Монитор системы",
            (Language::Ru, APP_SETTINGS) => "Настройки",
            (Language::Ru, _) => "Змейка",
            (Language::En, APP_FILES) => "Files (FAT32)",
            (Language::En, APP_NOTES) => "Notes",
            (Language::En, APP_DEVICES) => "Devices & Drivers",
            (Language::En, APP_MONITOR) => "System Monitor",
            (Language::En, APP_SETTINGS) => "Settings",
            (Language::En, _) => "Snake",
        }
    }

    fn app_short(&self, id: usize) -> &'static str {
        match (self.cfg.lang, id) {
            (Language::Ru, APP_FILES) => "Файлы",
            (Language::Ru, APP_NOTES) => "Заметки",
            (Language::Ru, APP_DEVICES) => "Драйверы",
            (Language::Ru, APP_MONITOR) => "Монитор",
            (Language::Ru, APP_SETTINGS) => "Настр.",
            (Language::Ru, _) => "Змейка",
            (Language::En, APP_FILES) => "Files",
            (Language::En, APP_NOTES) => "Notes",
            (Language::En, APP_DEVICES) => "Devices",
            (Language::En, APP_MONITOR) => "Monitor",
            (Language::En, APP_SETTINGS) => "Settings",
            (Language::En, _) => "Snake",
        }
    }

    fn app_color(&self, id: usize) -> u32 {
        match id {
            APP_FILES => 0x38BDF8,
            APP_NOTES => 0xFBBF24,
            APP_DEVICES => self.cfg.theme.rgb(),
            APP_MONITOR => 0x34D399,
            APP_SETTINGS => 0xC084FC,
            _ => 0xFB7185,
        }
    }

    fn rebuild_wallpaper(&mut self) {
        let w = self.canvas.width().min(MAX_BB_W);
        let h = self.canvas.height().min(MAX_BB_H);
        let wp = unsafe { core::ptr::addr_of_mut!(WALLBUF.0) as *mut u32 };
        let bgr = self.canvas.fb.is_bgr != 0;
        for y in 0..h {
            for x in 0..w {
                let rgb = aurora_pixel(x, y, w, h, self.cfg.theme);
                let enc = if bgr {
                    rgb & 0x00FF_FFFF
                } else {
                    ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF)
                };
                unsafe { *wp.add(y * w + x) = enc };
            }
        }
        self.wall_cached = true;
    }

    fn set_note_target(&mut self, dir_cluster: u32, name: &str) {
        self.note_dir_cluster = dir_cluster;
        let len = name.len().min(16);
        self.note_name[..len].copy_from_slice(&name.as_bytes()[..len]);
        self.note_name_len = len;
    }

    fn set_note_text(&mut self, s: &str) {
        let len = s.len().min(self.note_buf.len());
        self.note_buf[..len].copy_from_slice(&s.as_bytes()[..len]);
        self.note_len = len;
    }

    fn reload_dir(&mut self, cluster: u32, label: &str) {
        let Some(fs) = self.fat32 else { return };
        let Some(ref mut disk) = self.ahci else { return };
        let target_c = if cluster == 0 { fs.root_cluster } else { cluster };
        match fs.list_dir(disk, target_c, &mut self.dir_entries) {
            Ok(n) => {
                self.cur_dir_cluster = target_c;
                self.dir_count = n;
                let l = label.len().min(16);
                self.cur_dir_label[..l].copy_from_slice(&label.as_bytes()[..l]);
                self.cur_dir_label_len = l;
                self.files_status = if self.cfg.lang == Language::Ru { "Обновлено через AHCI" } else { "Refreshed via AHCI" };
            }
            Err(e) => self.files_status = e,
        }
    }

    fn top_window(&self) -> Option<usize> {
        self.z_order.iter().rev().copied().find(|&id| self.wins[id].open && !self.wins[id].minimized)
    }

    fn focus_window(&mut self, id: usize) {
        self.wins[id].open = true;
        self.wins[id].minimized = false;
        if let Some(pos) = self.z_order.iter().position(|&x| x == id) {
            for i in pos..NUM_APPS - 1 {
                self.z_order[i] = self.z_order[i + 1];
            }
            self.z_order[NUM_APPS - 1] = id;
        }
        self.dirty = true;
    }

    fn toggle_maximize(&mut self, id: usize) {
        let w = self.canvas.width();
        let h = self.canvas.height();
        let win = &mut self.wins[id];
        if win.maximized {
            win.x = win.rx;
            win.y = win.ry;
            win.w = win.rw;
            win.h = win.rh;
            win.maximized = false;
        } else {
            win.rx = win.x;
            win.ry = win.y;
            win.rw = win.w;
            win.rh = win.h;
            win.x = 18;
            win.y = 18;
            win.w = w.saturating_sub(36);
            win.h = h.saturating_sub(92);
            win.maximized = true;
        }
        self.dirty = true;
    }

    fn reset_snake(&mut self) {
        self.snake_body[0] = (8, 7);
        self.snake_body[1] = (7, 7);
        self.snake_body[2] = (6, 7);
        self.snake_body[3] = (5, 7);
        self.snake_len = 4;
        self.snake_dir = (1, 0);
        self.snake_food = (15, 7);
        self.snake_score = 0;
        self.snake_alive = true;
        self.snake_tick = TICKS.load(Ordering::Relaxed);
    }

    fn dock_rect(&self) -> (usize, usize, usize, usize) {
        let w = self.canvas.width();
        let h = self.canvas.height();
        let dw = 636usize.min(w.saturating_sub(24));
        let dh = 52usize;
        let dx = w.saturating_sub(dw) / 2;
        let dy = h.saturating_sub(dh + 12);
        (dx, dy, dw, dh)
    }

    pub fn tick(&mut self) {
        let now = TICKS.load(Ordering::Relaxed);
        let secs = now / 100;
        if secs != self.last_sec {
            self.last_sec = secs;
            let io = self.ahci.as_ref().map_or(0, |a| a.reads + a.writes);
            self.activity[self.activity_idx] = ((now % 6) as u8 + (io % 10) as u8 + 3).min(18);
            self.activity_idx = (self.activity_idx + 1) % self.activity.len();
            self.dirty = true;
        }
        if now.wrapping_sub(self.last_blink) >= 50 {
            self.last_blink = now;
            self.cursor_on = !self.cursor_on;
            if self.top_window() == Some(APP_NOTES) {
                self.dirty = true;
            }
        }
        if mouse::take_dirty() {
            self.dirty = true;
        }
        self.handle_mouse();
        if self.wins[APP_SNAKE].open && !self.wins[APP_SNAKE].minimized && self.top_window() == Some(APP_SNAKE) && self.snake_alive {
            if now.wrapping_sub(self.snake_tick) >= 14 {
                self.snake_tick = now;
                self.step_snake();
                self.dirty = true;
            }
        }
        if self.dirty {
            self.render();
            self.dirty = false;
        }
    }

    pub fn handle_key(&mut self, ev: KeyEvent) {
        if let KeyEvent::Esc = ev {
            self.start_open = false;
            self.dirty = true;
            return;
        }
        if let KeyEvent::Char(c) = ev {
            if self.top_window() == Some(APP_NOTES) {
                if self.note_len < self.note_buf.len() - 1 && (0x20..=0x7E).contains(&c) {
                    self.note_buf[self.note_len] = c;
                    self.note_len += 1;
                    self.dirty = true;
                }
                return;
            }
            if self.top_window() == Some(APP_SNAKE) {
                match c {
                    b'w' | b'W' if self.snake_dir.1 == 0 => self.snake_dir = (0, -1),
                    b's' | b'S' if self.snake_dir.1 == 0 => self.snake_dir = (0, 1),
                    b'a' | b'A' if self.snake_dir.0 == 0 => self.snake_dir = (-1, 0),
                    b'd' | b'D' if self.snake_dir.0 == 0 => self.snake_dir = (1, 0),
                    b'r' | b'R' => self.reset_snake(),
                    _ => {}
                }
                self.dirty = true;
                return;
            }
            if (b'1'..=b'6').contains(&c) {
                self.focus_window((c - b'1') as usize);
            }
            return;
        }
        match ev {
            KeyEvent::Backspace if self.top_window() == Some(APP_NOTES) => {
                if self.note_len > 0 {
                    self.note_len -= 1;
                    self.dirty = true;
                }
            }
            KeyEvent::Enter if self.top_window() == Some(APP_NOTES) => {
                if self.note_len < self.note_buf.len() - 1 {
                    self.note_buf[self.note_len] = b'\n';
                    self.note_len += 1;
                    self.dirty = true;
                }
            }
            KeyEvent::Up if self.top_window() == Some(APP_SNAKE) && self.snake_dir.1 == 0 => self.snake_dir = (0, -1),
            KeyEvent::Down if self.top_window() == Some(APP_SNAKE) && self.snake_dir.1 == 0 => self.snake_dir = (0, 1),
            KeyEvent::Left if self.top_window() == Some(APP_SNAKE) && self.snake_dir.0 == 0 => self.snake_dir = (-1, 0),
            KeyEvent::Right if self.top_window() == Some(APP_SNAKE) && self.snake_dir.0 == 0 => self.snake_dir = (1, 0),
            _ => {}
        }
    }

    fn step_snake(&mut self) {
        const GW: usize = 21;
        const GH: usize = 13;
        let nx = (self.snake_body[0].0 as isize + self.snake_dir.0).rem_euclid(GW as isize) as usize;
        let ny = (self.snake_body[0].1 as isize + self.snake_dir.1).rem_euclid(GH as isize) as usize;
        if self.snake_body[..self.snake_len].iter().any(|&(x, y)| x == nx && y == ny) {
            self.snake_alive = false;
            return;
        }
        let tail = self.snake_body[self.snake_len - 1];
        for i in (1..self.snake_len).rev() {
            self.snake_body[i] = self.snake_body[i - 1];
        }
        self.snake_body[0] = (nx, ny);
        if (nx, ny) == self.snake_food {
            self.snake_score += 10;
            if self.snake_len < self.snake_body.len() {
                self.snake_body[self.snake_len] = tail;
                self.snake_len += 1;
            }
            self.snake_seed = self.snake_seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.snake_food = ((self.snake_seed as usize >> 16) % GW, (self.snake_seed as usize >> 32) % GH);
        }
    }

    fn handle_mouse(&mut self) {
        let ms = mouse::state();
        let down = ms.left && !self.prev_left;
        let up = !ms.left && self.prev_left;
        self.prev_left = ms.left;

        if up {
            self.dragging = None;
        }
        if let Some((id, ox, oy)) = self.dragging {
            if ms.left && !self.wins[id].maximized {
                let max_x = self.canvas.width() as i32 - 80;
                let max_y = self.canvas.height() as i32 - 110;
                self.wins[id].x = (ms.x - ox).clamp(0, max_x.max(0));
                self.wins[id].y = (ms.y - oy).clamp(0, max_y.max(0));
                self.dirty = true;
            }
            return;
        }
        if !down {
            return;
        }

        let x = ms.x;
        let y = ms.y;
        let (dx, dy, dw, dh) = self.dock_rect();

        // 1. Floating Dock clicks
        if x >= dx as i32 && x <= (dx + dw) as i32 && y >= dy as i32 && y <= (dy + dh) as i32 {
            // Start button
            if x <= (dx + 58) as i32 {
                self.start_open = !self.start_open;
                self.dirty = true;
                return;
            }
            // Pinned app icons (6 * 48px)
            let mut ix = dx as i32 + 70;
            for id in 0..NUM_APPS {
                if x >= ix && x <= ix + 42 {
                    if self.top_window() == Some(id) {
                        self.wins[id].minimized = true;
                    } else {
                        self.focus_window(id);
                    }
                    self.start_open = false;
                    self.dirty = true;
                    return;
                }
                ix += 48;
            }
            // Language pill toggle on dock tray
            let lang_x = (dx + dw - 184) as i32;
            if x >= lang_x && x <= lang_x + 38 {
                self.cfg.lang = self.cfg.lang.toggle();
                self.dirty = true;
                return;
            }
            self.start_open = false;
            self.dirty = true;
            return;
        }

        // 2. Centered Start Menu click
        if self.start_open {
            let mw = 420usize;
            let mh = 290usize;
            let mx = self.canvas.width().saturating_sub(mw) / 2;
            let my = dy.saturating_sub(mh + 12);
            if x >= mx as i32 && x < (mx + mw) as i32 && y >= my as i32 && y < (my + mh) as i32 {
                let rx = x - mx as i32;
                let ry = y - my as i32;
                // 3x2 app grid
                if ry >= 58 && ry <= 222 {
                    let col = ((rx - 22) / 128).clamp(0, 2) as usize;
                    let row = ((ry - 58) / 82).clamp(0, 1) as usize;
                    self.focus_window(row * 3 + col);
                    self.start_open = false;
                    return;
                }
                // Power buttons inside Start Menu footer
                if ry >= 238 && ry <= 274 {
                    if rx >= 236 && rx <= 316 { arch::reboot(); }
                    if rx >= 324 && rx <= 400 { arch::halt_forever(); }
                }
                return;
            }
            self.start_open = false;
            self.dirty = true;
        }

        // 3. Windows hit-test (front to back)
        for &id in self.z_order.iter().rev() {
            let win = self.wins[id];
            if !win.open || win.minimized {
                continue;
            }
            if x >= win.x && x < win.x + win.w as i32 && y >= win.y && y < win.y + win.h as i32 {
                self.focus_window(id);
                let right = win.x + win.w as i32;
                // Window control dots (top-right: Close, Max, Min)
                if y <= win.y + 30 {
                    if x >= right - 30 {
                        self.wins[id].open = false;
                        self.dirty = true;
                        return;
                    }
                    if x >= right - 54 {
                        self.toggle_maximize(id);
                        return;
                    }
                    if x >= right - 78 {
                        self.wins[id].minimized = true;
                        self.dirty = true;
                        return;
                    }
                    if !self.wins[id].maximized {
                        self.dragging = Some((id, x - win.x, y - win.y));
                    }
                    return;
                }
                self.handle_window_click(id, x - win.x, y - (win.y + 34));
                return;
            }
        }

        // 4. Desktop icons (left column)
        if x >= 16 && x <= 96 {
            for id in 0..NUM_APPS {
                let iy = 22 + id as i32 * 84;
                if y >= iy && y <= iy + 70 {
                    self.focus_window(id);
                    return;
                }
            }
        }
    }

    fn handle_window_click(&mut self, id: usize, rx: i32, ry: i32) {
        match id {
            APP_FILES => {
                if ry >= 8 && ry <= 34 {
                    if rx >= 14 && rx <= 76 { self.reload_dir(2, "/"); return; }
                    if rx >= 84 && rx <= 168 { self.reload_dir(self.cur_dir_cluster, "CUR"); return; }
                    if rx >= 176 && rx <= 284 {
                        self.set_note_target(self.cur_dir_cluster, "NEW.TXT");
                        self.set_note_text("New file created from Files.\n");
                        self.note_status = "Editing NEW.TXT";
                        self.focus_window(APP_NOTES);
                        return;
                    }
                }
                if ry >= 48 && self.fat32.is_some() {
                    let idx = ((ry - 48) / 24) as usize;
                    if idx < self.dir_count {
                        let e = self.dir_entries[idx];
                        let mut nbuf = [0u8; 16];
                        let nl = e.name_len.min(16);
                        nbuf[..nl].copy_from_slice(&e.name[..nl]);
                        let ns = core::str::from_utf8(&nbuf[..nl]).unwrap_or("/");
                        if e.is_dir {
                            self.reload_dir(e.first_cluster, ns);
                        } else if let (Some(fs), Some(ref mut disk)) = (self.fat32, &mut self.ahci) {
                            if let Ok(n) = fs.read_file(disk, &e, &mut self.note_buf) {
                                self.note_len = n;
                                self.set_note_target(self.cur_dir_cluster, ns);
                                self.note_status = "Opened from FAT32";
                                self.focus_window(APP_NOTES);
                            }
                        }
                    }
                }
            }
            APP_NOTES => {
                let w = self.wins[APP_NOTES].w as i32;
                if ry >= 8 && ry <= 36 && rx >= w - 142 && rx <= w - 16 {
                    self.save_note_to_disk();
                }
            }
            APP_SETTINGS => {
                // Language pills
                if ry >= 34 && ry <= 68 {
                    if rx >= 20 && rx <= 140 { self.cfg.lang = Language::En; self.dirty = true; return; }
                    if rx >= 152 && rx <= 272 { self.cfg.lang = Language::Ru; self.dirty = true; return; }
                }
                // Theme cards
                if ry >= 104 && ry <= 148 {
                    for (i, t) in AccentTheme::ALL.iter().enumerate() {
                        let sx = 20 + i as i32 * 106;
                        if rx >= sx && rx <= sx + 98 {
                            self.cfg.theme = *t;
                            self.rebuild_wallpaper();
                            self.settings_status = if self.cfg.lang == Language::Ru { "Тема применена" } else { "Theme applied" };
                            self.dirty = true;
                            return;
                        }
                    }
                }
                // Save button
                if ry >= 176 && ry <= 212 && rx >= 20 && rx <= 240 {
                    self.save_config_to_disk();
                    return;
                }
                // Power buttons
                if ry >= 262 && ry <= 298 {
                    if rx >= 20 && rx <= 190 { arch::reboot(); }
                    if rx >= 206 && rx <= 376 { arch::halt_forever(); }
                }
            }
            APP_SNAKE => {
                if ry >= 232 && ry <= 262 && rx >= 244 && rx <= 346 {
                    self.reset_snake();
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    fn save_note_to_disk(&mut self) {
        let Some(fs) = self.fat32 else { self.note_status = "No FAT32 disk"; return; };
        let Some(ref mut disk) = self.ahci else { self.note_status = "No AHCI"; return; };
        let mut nbuf = [0u8; 16];
        let nl = self.note_name_len.min(16);
        nbuf[..nl].copy_from_slice(&self.note_name[..nl]);
        let name = core::str::from_utf8(&nbuf[..nl]).unwrap_or("NOTES.TXT");
        match fs.write_file(disk, self.note_dir_cluster, name, &self.note_buf[..self.note_len]) {
            Ok(()) => {
                self.note_status = if self.cfg.lang == Language::Ru { "✓ Сохранено на диск (AHCI)!" } else { "✓ Saved to disk via AHCI!" };
                if self.cur_dir_cluster == self.note_dir_cluster {
                    let _ = fs.list_dir(disk, self.cur_dir_cluster, &mut self.dir_entries).map(|n| self.dir_count = n);
                }
            }
            Err(e) => self.note_status = e,
        }
        self.dirty = true;
    }

    fn save_config_to_disk(&mut self) {
        let Some(fs) = self.fat32 else { self.settings_status = "No FAT32 disk"; return; };
        let Some(ref mut disk) = self.ahci else { self.settings_status = "No AHCI"; return; };
        let mut buf = [0u8; 512];
        let len = self.cfg.serialize(&mut buf);
        match fs.find_entry(disk, fs.root_cluster, "OS") {
            Ok(Some(os_dir)) => match fs.write_file(disk, os_dir.first_cluster, "OS.CFG", &buf[..len]) {
                Ok(()) => self.settings_status = if self.cfg.lang == Language::Ru { "✓ Сохранено в \\OS\\OS.CFG" } else { "✓ Saved \\OS\\OS.CFG" },
                Err(e) => self.settings_status = e,
            },
            _ => self.settings_status = "\\OS folder missing",
        }
        self.dirty = true;
    }

    fn render(&mut self) {
        let w = self.canvas.width();
        let h = self.canvas.height();
        let accent = self.cfg.theme.rgb();
        let ms = mouse::state();

        // Blit cached Aurora wallpaper
        if self.wall_cached {
            if let Some(bb) = self.canvas.backbuf {
                let wp = unsafe { core::ptr::addr_of!(WALLBUF.0) as *const u32 };
                unsafe { core::ptr::copy_nonoverlapping(wp, bb, w.min(MAX_BB_W) * h.min(MAX_BB_H)) };
            } else {
                self.canvas.draw_aurora_wallpaper(self.cfg.theme);
            }
        }

        // Subtle brand emblem watermark (top-right)
        self.canvas.draw_crab_logo(w.saturating_sub(112), 26, 5, 0xFFFFFF);
        self.canvas.draw_str(w.saturating_sub(124), 76, "KrabOS 0.3", 0xCBD5E1, None, 1, 1);

        // Desktop icons (left column) with hover pill
        for id in 0..NUM_APPS {
            let iy = 22 + id * 84;
            let hover = ms.x >= 16 && ms.x <= 96 && ms.y >= iy as i32 && ms.y <= (iy + 70) as i32;
            self.draw_desktop_icon(20, iy, id, hover);
        }

        // Windows back-to-front
        let top = self.top_window();
        let order = self.z_order;
        for id in order {
            if self.wins[id].open && !self.wins[id].minimized {
                self.draw_window(id, top == Some(id), accent);
            }
        }

        // Centered Start Menu popup
        let (dx, dy, dw, dh) = self.dock_rect();
        if self.start_open {
            self.draw_start_menu(dy, accent);
        }

        // Floating Centered Frosted Glass Dock
        self.canvas.draw_glass_panel(dx, dy, dw, dh, 18, 0x0B1224, 178, 0xFFFFFF, 58, true);

        // Start button pill
        let start_hover = ms.x >= dx as i32 && ms.x <= (dx + 58) as i32 && ms.y >= dy as i32 && ms.y <= (dy + dh) as i32;
        self.canvas.fill_rounded_rect_alpha(
            dx + 8,
            dy + 8,
            44,
            36,
            12,
            if self.start_open { accent } else if start_hover { 0xFFFFFF } else { accent },
            if self.start_open { 215 } else if start_hover { 48 } else { 36 },
        );
        self.canvas.draw_crab_logo(dx + 17, dy + 17, 2, if self.start_open { 0x090D16 } else { accent });

        // App icon pills on dock
        let mut ix = dx + 70;
        for id in 0..NUM_APPS {
            let is_open = self.wins[id].open;
            let is_top = top == Some(id);
            let hover = ms.x >= ix as i32 && ms.x <= (ix + 42) as i32 && ms.y >= dy as i32 && ms.y <= (dy + dh) as i32;
            if is_top || hover {
                self.canvas.fill_rounded_rect_alpha(ix, dy + 7, 42, 36, 11, 0xFFFFFF, if is_top { 40 } else { 22 });
            }
            self.draw_mini_icon(ix + 11, dy + 15, id, self.app_color(id));
            if is_open {
                let ind_w = if is_top { 18 } else { 6 };
                self.canvas.fill_rounded_rect(ix + (42 - ind_w) / 2, dy + dh - 7, ind_w, 3, 2, if is_top { accent } else { 0x94A3B8 });
            }
            ix += 48;
        }

        // Subtle divider before system tray
        self.canvas.fill_rect_alpha(dx + dw - 216, dy + 12, 1, dh - 24, 0xFFFFFF, 40);

        // Status dots (disk + mouse)
        self.canvas.fill_circle(dx + dw - 200, dy + 20, 4, if self.fat32.is_some() { C_OK } else { C_ERR });
        self.canvas.fill_circle(dx + dw - 200, dy + 33, 4, if ms.present { accent } else { C_WARN });

        // Language pill
        let lang_x = dx + dw - 184;
        self.canvas.fill_rounded_rect_alpha(lang_x, dy + 14, 38, 24, 8, 0xFFFFFF, 26);
        self.canvas.draw_str_bold(lang_x + 11, dy + 22, if self.cfg.lang == Language::Ru { "RU" } else { "EN" }, 0xFFFFFF, 1, 1);

        // Dual-line CMOS RTC clock + date
        let dt = rtc::read_datetime();
        let mut tbuf = [0u8; 16];
        let mut tw = BufWriter::new(&mut tbuf);
        if dt.hour < 10 { tw.byte(b'0'); }
        tw.u32(dt.hour as u32);
        tw.byte(b':');
        if dt.min < 10 { tw.byte(b'0'); }
        tw.u32(dt.min as u32);
        tw.byte(b':');
        if dt.sec < 10 { tw.byte(b'0'); }
        tw.u32(dt.sec as u32);
        let time_s = core::str::from_utf8(&tw.buf[..tw.pos]).unwrap_or("00:00");

        let mut dbuf = [0u8; 16];
        let mut dwb = BufWriter::new(&mut dbuf);
        if dt.day < 10 { dwb.byte(b'0'); }
        dwb.u32(dt.day as u32);
        dwb.byte(b'.');
        if dt.month < 10 { dwb.byte(b'0'); }
        dwb.u32(dt.month as u32);
        dwb.byte(b'.');
        dwb.u32(dt.year as u32);
        let date_s = core::str::from_utf8(&dwb.buf[..dwb.pos]).unwrap_or("01.01.2026");

        self.canvas.draw_str_bold(dx + dw - 128, dy + 13, time_s, 0xFFFFFF, 1, 1);
        self.canvas.draw_str(dx + dw - 128, dy + 29, date_s, C_MUTED, None, 1, 1);

        // Cursor on top
        self.canvas.draw_cursor(ms.x as usize, ms.y as usize, accent);
        self.canvas.present();
    }

    fn draw_start_menu(&mut self, dock_y: usize, accent: u32) {
        let mw = 420usize;
        let mh = 290usize;
        let mx = self.canvas.width().saturating_sub(mw) / 2;
        let my = dock_y.saturating_sub(mh + 12);

        self.canvas.draw_glass_panel(mx, my, mw, mh, 18, 0x0B1224, 212, 0xFFFFFF, 64, true);

        let mut greet = [0u8; 64];
        let mut gw = BufWriter::new(&mut greet);
        gw.str(self.t("Hello, ", "Привет, "));
        gw.str(self.cfg.username());
        gw.byte(b'!');
        self.canvas.draw_str_bold(mx + 24, my + 20, core::str::from_utf8(&gw.buf[..gw.pos]).unwrap_or(""), 0xFFFFFF, 1, 2);
        self.canvas.fill_rect_alpha(mx + 22, my + 46, mw - 44, 1, 0xFFFFFF, 32);

        for id in 0..NUM_APPS {
            let col = id % 3;
            let row = id / 3;
            let tx = mx + 22 + col * 128;
            let ty = my + 58 + row * 82;
            let c = self.app_color(id);
            self.canvas.fill_rounded_rect_alpha(tx, ty, 118, 72, 12, 0xFFFFFF, 18);
            self.canvas.stroke_rounded_rect_alpha(tx, ty, 118, 72, 12, 0xFFFFFF, 32);
            self.canvas.fill_rounded_rect_alpha(tx + 41, ty + 10, 36, 32, 10, c, 55);
            self.draw_mini_icon(tx + 49, ty + 17, id, c);
            let lbl = self.app_short(id);
            let lx = tx + 118usize.saturating_sub(Canvas::text_width(lbl, 1)) / 2;
            self.canvas.draw_str(lx, ty + 52, lbl, C_TEXT, None, 1, 1);
        }

        // Bottom profile & power strip
        self.canvas.fill_rect_alpha(mx + 22, my + 230, mw - 44, 1, 0xFFFFFF, 32);
        self.canvas.fill_circle(mx + 38, my + 258, 12, accent);
        self.canvas.draw_str_bold(mx + 58, my + 254, self.cfg.username(), 0xFFFFFF, 1, 1);

        self.canvas.fill_rounded_rect_alpha(mx + 236, my + 242, 80, 30, 10, C_WARN, 42);
        self.canvas.draw_str(mx + 250, my + 253, self.t("Reboot", "Рестарт"), C_WARN, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(mx + 324, my + 242, 76, 30, 10, C_ERR, 42);
        self.canvas.draw_str(mx + 344, my + 253, self.t("Off", "Выкл"), C_ERR, None, 1, 1);
    }

    fn draw_mini_icon(&mut self, x: usize, y: usize, id: usize, color: u32) {
        match id {
            APP_FILES => {
                self.canvas.fill_rounded_rect(x, y + 2, 10, 4, 2, color);
                self.canvas.fill_rounded_rect(x, y + 5, 20, 13, 3, color);
            }
            APP_NOTES => {
                self.canvas.fill_rounded_rect(x + 2, y, 16, 18, 3, 0xF1F5F9);
                self.canvas.fill_rect(x + 5, y + 5, 10, 2, 0x0F172A);
                self.canvas.fill_rect(x + 5, y + 9, 10, 2, 0x0F172A);
                self.canvas.fill_rect(x + 5, y + 13, 7, 2, color);
            }
            APP_DEVICES => {
                self.canvas.fill_rounded_rect(x + 1, y + 1, 18, 16, 4, color);
                self.canvas.fill_rounded_rect(x + 5, y + 5, 10, 8, 2, 0x0B1224);
            }
            APP_MONITOR => {
                self.canvas.fill_rounded_rect(x + 1, y + 10, 5, 8, 2, color);
                self.canvas.fill_rounded_rect(x + 8, y + 5, 5, 13, 2, color);
                self.canvas.fill_rounded_rect(x + 15, y + 1, 5, 17, 2, color);
            }
            APP_SETTINGS => {
                self.canvas.fill_circle(x + 10, y + 9, 8, color);
                self.canvas.fill_circle(x + 10, y + 9, 3, 0x0B1224);
            }
            _ => {
                self.canvas.fill_rounded_rect(x, y + 10, 14, 5, 2, C_OK);
                self.canvas.fill_rounded_rect(x + 10, y + 4, 5, 11, 2, C_OK);
                self.canvas.fill_circle(x + 17, y + 5, 3, color);
            }
        }
    }

    fn draw_desktop_icon(&mut self, x: usize, y: usize, id: usize, hover: bool) {
        let color = self.app_color(id);
        if hover {
            self.canvas.fill_rounded_rect_alpha(x - 6, y - 4, 80, 74, 14, 0xFFFFFF, 28);
            self.canvas.stroke_rounded_rect_alpha(x - 6, y - 4, 80, 74, 14, 0xFFFFFF, 55);
        }
        self.canvas.fill_rounded_rect_alpha(x + 12, y, 44, 42, 13, 0x0B1224, 165);
        self.canvas.stroke_rounded_rect_alpha(x + 12, y, 44, 42, 13, color, 165);
        self.draw_mini_icon(x + 24, y + 12, id, color);

        let label = self.app_short(id);
        let lx = x + 68usize.saturating_sub(Canvas::text_width(label, 1)) / 2;
        self.canvas.draw_str(lx + 1, y + 51, label, 0x02040A, None, 1, 1);
        self.canvas.draw_str(lx, y + 50, label, 0xFFFFFF, None, 1, 1);
    }

    fn draw_window(&mut self, id: usize, focused: bool, accent: u32) {
        let win = self.wins[id];
        let x = win.x.max(0) as usize;
        let y = win.y.max(0) as usize;
        let rim = if focused { accent } else { 0xFFFFFF };
        let rim_a = if focused { 175 } else { 42 };
        let glass_a = if focused { 210 } else { 180 };

        self.canvas.draw_glass_panel(x, y, win.w, win.h, 14, 0x0C1324, glass_a, rim, rim_a, true);
        self.canvas.fill_rect_alpha(x + 14, y + 32, win.w.saturating_sub(28), 1, 0xFFFFFF, 26);

        let title = self.app_title(id);
        self.draw_mini_icon(x + 14, y + 8, id, self.app_color(id));
        self.canvas.draw_str_bold(x + 42, y + 13, title, if focused { 0xFFFFFF } else { C_MUTED }, 1, 1);

        // Circular Win11/macOS-style controls: Minimize, Maximize, Close
        self.canvas.fill_circle(x + win.w - 66, y + 16, 7, 0x475569);
        self.canvas.fill_rect(x + win.w - 70, y + 16, 8, 2, 0xFFFFFF);

        self.canvas.fill_circle(x + win.w - 42, y + 16, 7, 0xF59E0B);
        self.canvas.rect_outline(x + win.w - 46, y + 12, 8, 8, 1, 0x090D16);

        self.canvas.fill_circle(x + win.w - 18, y + 16, 7, 0xEF4444);
        self.canvas.draw_char(x + win.w - 22, y + 12, b'x', 0xFFFFFF, None, 1, 1);

        let cx = x + 4;
        let cy = y + 34;
        let cw = win.w.saturating_sub(8);
        match id {
            APP_FILES => self.draw_app_files(cx, cy, cw, accent),
            APP_NOTES => self.draw_app_notes(cx, cy, cw, accent),
            APP_DEVICES => self.draw_app_devices(cx, cy, cw, accent),
            APP_MONITOR => self.draw_app_monitor(cx, cy, cw, accent),
            APP_SETTINGS => self.draw_app_settings(cx, cy, cw, accent),
            APP_SNAKE => self.draw_app_snake(cx, cy, accent),
            _ => {}
        }
    }

    fn draw_app_files(&mut self, x: usize, y: usize, w: usize, accent: u32) {
        self.canvas.fill_rounded_rect_alpha(x + 12, y + 8, 62, 26, 8, 0xFFFFFF, 22);
        self.canvas.draw_str(x + 22, y + 17, self.t("Root", "Корень"), 0xFFFFFF, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 82, y + 8, 84, 26, 8, 0xFFFFFF, 22);
        self.canvas.draw_str(x + 92, y + 17, self.t("Refresh", "Обнов."), 0xFFFFFF, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 174, y + 8, 108, 26, 8, accent, 180);
        self.canvas.draw_str_bold(x + 186, y + 17, self.t("+ New Note", "+ Заметка"), 0x090D16, 1, 1);

        let dir_lbl = core::str::from_utf8(&self.cur_dir_label[..self.cur_dir_label_len]).unwrap_or("/");
        self.canvas.draw_str_bold(x + 292, y + 17, dir_lbl, C_WARN, 1, 1);

        if self.fat32.is_none() {
            self.canvas.draw_str(x + 16, y + 66, self.t("No GPT/FAT32 SATA disk mounted.", "Диск GPT/FAT32 не найден."), C_ERR, None, 1, 1);
            return;
        }
        let max_rows = 10.min(self.dir_count);
        let mut rbuf = [0u8; 48];
        for i in 0..max_rows {
            let e = self.dir_entries[i];
            let ry = y + 48 + i * 24;
            if i % 2 == 0 {
                self.canvas.fill_rounded_rect_alpha(x + 12, ry, w - 24, 22, 6, 0xFFFFFF, 12);
            }
            let mut rw = BufWriter::new(&mut rbuf);
            rw.str(if e.is_dir { "▸ " } else { "• " });
            rw.str(e.name_str());
            self.canvas.draw_str(
                x + 20,
                ry + 7,
                core::str::from_utf8(&rw.buf[..rw.pos]).unwrap_or(""),
                if e.is_dir { 0x38BDF8 } else { C_TEXT },
                None,
                1,
                1,
            );
            if !e.is_dir {
                let mut sb = [0u8; 16];
                let mut sw = BufWriter::new(&mut sb);
                sw.u32(e.size);
                sw.str(" B");
                self.canvas.draw_str(x + w - 92, ry + 7, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);
            }
        }
        self.canvas.draw_str(x + 14, y + 276, self.files_status, C_OK, None, 1, 1);
    }

    fn draw_app_notes(&mut self, x: usize, y: usize, w: usize, accent: u32) {
        let name = core::str::from_utf8(&self.note_name[..self.note_name_len]).unwrap_or("NOTES.TXT");
        self.canvas.draw_str_bold(x + 16, y + 17, name, C_WARN, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + w - 138, y + 8, 122, 28, 9, accent, 210);
        self.canvas.draw_str_bold(x + w - 122, y + 18, self.t("Save to Disk", "Сохранить"), 0x090D16, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 12, y + 44, w - 24, 240, 12, 0x050814, 175);
        self.canvas.stroke_rounded_rect_alpha(x + 12, y + 44, w - 24, 240, 12, 0xFFFFFF, 32);

        let text = core::str::from_utf8(&self.note_buf[..self.note_len]).unwrap_or("");
        let mut col = 0usize;
        let mut row = 0usize;
        let max_cols = ((w.saturating_sub(44)) / GLYPH_W).max(20);
        let max_rows = 16usize;
        for ch in text.chars() {
            if ch == '\n' { col = 0; row += 1; if row >= max_rows { break; } continue; }
            if col >= max_cols { col = 0; row += 1; if row >= max_rows { break; } }
            self.canvas.draw_char_utf8(x + 22 + col * GLYPH_W, y + 56 + row * 14, ch, C_TEXT, None, 1, 1);
            col += 1;
        }
        if self.cursor_on && row < max_rows {
            self.canvas.fill_rounded_rect(x + 22 + col * GLYPH_W, y + 55 + row * 14, 2, 11, 1, accent);
        }
        self.canvas.draw_str(x + 14, y + 296, self.note_status, C_OK, None, 1, 1);
    }

    fn draw_app_devices(&mut self, x: usize, y: usize, w: usize, accent: u32) {
        let ms = mouse::state();
        let mut buf = [0u8; 64];
        let mut ry = y + 12;

        self.canvas.draw_str_bold(x + 16, ry, self.t("ACTIVE DRIVERS", "АКТИВНЫЕ ДРАЙВЕРЫ"), accent, 1, 1);
        ry += 18;
        let rows: [(&str, bool); 4] = [
            (self.t("Core: GDT, Paging, IDT, PIC, PIT", "Ядро: GDT, Paging, IDT, PIC, PIT"), true),
            (self.t("PS/2 Keyboard (IRQ1)", "Клавиатура PS/2 (IRQ1)"), true),
            (if ms.vmmouse { self.t("VMware vmmouse (Absolute)", "Мышь VMware vmmouse (Абс.)") } else { self.t("PS/2 Mouse (IRQ12)", "Мышь PS/2 (IRQ12)") }, ms.present),
            (self.t("CMOS RTC Clock", "Часы CMOS RTC"), true),
        ];
        for (lbl, ok) in rows {
            self.canvas.fill_rounded_rect_alpha(x + 14, ry - 2, 34, 15, 7, if ok { C_OK } else { C_ERR }, 55);
            self.canvas.draw_str_bold(x + 22, ry + 2, if ok { "OK" } else { "--" }, if ok { C_OK } else { C_ERR }, 1, 1);
            self.canvas.draw_str(x + 56, ry + 2, lbl, C_TEXT, None, 1, 1);
            ry += 19;
        }

        let mut bw = BufWriter::new(&mut buf);
        bw.str("  x=");
        bw.u32(ms.x.max(0) as u32);
        bw.str(" y=");
        bw.u32(ms.y.max(0) as u32);
        bw.str("  events=");
        bw.u32(ms.irq_count);
        self.canvas.draw_str(x + 52, ry - 2, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);
        ry += 16;

        if let Some(ref a) = self.ahci {
            self.canvas.fill_rounded_rect_alpha(x + 14, ry - 2, 34, 15, 7, C_OK, 55);
            self.canvas.draw_str_bold(x + 22, ry + 2, "OK", C_OK, 1, 1);
            let mut ab = BufWriter::new(&mut buf);
            ab.str("AHCI p");
            ab.u32(a.port as u32);
            ab.str(": ");
            ab.u64((a.total_sectors * 512) / (1024 * 1024));
            ab.str(" MiB  R:");
            ab.u32(a.reads);
            ab.str(" W:");
            ab.u32(a.writes);
            self.canvas.draw_str(x + 56, ry + 2, core::str::from_utf8(&ab.buf[..ab.pos]).unwrap_or(""), C_TEXT, None, 1, 1);
            ry += 16;
            self.canvas.draw_str(x + 56, ry, a.model_str(), C_MUTED, None, 1, 1);
        } else {
            self.canvas.draw_str(x + 16, ry, self.t("AHCI SATA not found", "AHCI SATA не найден"), C_ERR, None, 1, 1);
        }
        ry += 20;

        self.canvas.fill_rect_alpha(x + 14, ry - 4, w - 28, 1, 0xFFFFFF, 28);
        let mut hdr = BufWriter::new(&mut buf);
        hdr.str("PCI BUS (");
        hdr.u32(self.pci_devs.len() as u32);
        hdr.str(")");
        self.canvas.draw_str_bold(x + 16, ry + 2, core::str::from_utf8(&hdr.buf[..hdr.pos]).unwrap_or(""), accent, 1, 1);
        ry += 18;

        for d in &self.pci_devs[..self.pci_devs.len().min(16)] {
            let mut lw = BufWriter::new(&mut buf);
            lw.hex64(d.bus as u64, 2);
            lw.byte(b':');
            lw.hex64(d.dev as u64, 2);
            lw.byte(b'.');
            lw.u32(d.func as u32);
            lw.str("  ");
            lw.hex64(d.vendor_id as u64, 4);
            lw.byte(b':');
            lw.hex64(d.device_id as u64, 4);
            lw.str("  ");
            lw.str(d.class_name());
            self.canvas.draw_str(x + 16, ry, core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or(""), C_TEXT, None, 1, 1);
            ry += 14;
        }
    }

    fn draw_app_monitor(&mut self, x: usize, y: usize, w: usize, accent: u32) {
        let mut buf = [0u8; 80];
        let vendor = core::str::from_utf8(&self.cpu_vendor).unwrap_or("?");
        let brand = core::str::from_utf8(&self.cpu_brand[..self.cpu_brand_len]).unwrap_or("x86_64");
        self.canvas.draw_str_bold(x + 16, y + 14, brand, 0xFFFFFF, 1, 1);
        let mut bw = BufWriter::new(&mut buf);
        bw.str(vendor);
        bw.str("  •  ");
        bw.str(self.cfg.username());
        bw.str("@");
        bw.str(self.cfg.hostname());
        self.canvas.draw_str(x + 16, y + 32, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);

        let total_mb = (self.info.total_ram_bytes / (1024 * 1024)).max(1);
        let used_mb = 9u64; // kernel + backbuffer + wallpaper cache
        let pct = ((used_mb * 100) / total_mb).clamp(1, 100) as usize;
        let mut mbw = BufWriter::new(&mut buf);
        mbw.str(self.t("RAM footprint: ~", "Память ОЗУ: ~"));
        mbw.u64(used_mb);
        mbw.str(" / ");
        mbw.u64(total_mb);
        mbw.str(" MiB");
        self.canvas.draw_str(x + 16, y + 60, core::str::from_utf8(&mbw.buf[..mbw.pos]).unwrap_or(""), C_TEXT, None, 1, 1);
        self.canvas.draw_progress(x + 16, y + 78, w - 32, 16, pct, accent);

        let ticks = TICKS.load(Ordering::Relaxed);
        let mut uw = BufWriter::new(&mut buf);
        uw.u32(self.info.fb.width);
        uw.str("x");
        uw.u32(self.info.fb.height);
        uw.str(self.t("  •  Uptime: ", "  •  Аптайм: "));
        uw.u64(ticks / 100);
        uw.str("s");
        self.canvas.draw_str(x + 16, y + 108, core::str::from_utf8(&uw.buf[..uw.pos]).unwrap_or(""), C_OK, None, 1, 1);

        self.canvas.fill_rounded_rect_alpha(x + 16, y + 136, w - 32, 108, 12, 0x050814, 165);
        self.canvas.stroke_rounded_rect_alpha(x + 16, y + 136, w - 32, 108, 12, 0xFFFFFF, 28);
        self.canvas.draw_str(x + 26, y + 146, self.t("Live I/O & Timer Activity", "Активность ядра и диска"), C_MUTED, None, 1, 1);
        for i in 0..self.activity.len() {
            let idx = (self.activity_idx + i) % self.activity.len();
            let bh = (self.activity[idx] as usize * 4).clamp(6, 68);
            self.canvas.fill_rounded_rect(x + 28 + i * 12, y + 234 - bh, 7, bh, 3, accent);
        }
    }

    fn draw_app_settings(&mut self, x: usize, y: usize, _w: usize, accent: u32) {
        self.canvas.draw_str_bold(x + 20, y + 14, self.t("Language / Язык:", "Язык / Language:"), C_TEXT, 1, 1);
        let en_sel = self.cfg.lang == Language::En;
        self.canvas.fill_rounded_rect_alpha(x + 20, y + 34, 120, 32, 10, if en_sel { accent } else { 0xFFFFFF }, if en_sel { 200 } else { 22 });
        self.canvas.draw_str_bold(x + 48, y + 46, "English", if en_sel { 0x090D16 } else { 0xFFFFFF }, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 152, y + 34, 120, 32, 10, if !en_sel { accent } else { 0xFFFFFF }, if !en_sel { 200 } else { 22 });
        self.canvas.draw_str_bold(x + 180, y + 46, "Русский", if !en_sel { 0x090D16 } else { 0xFFFFFF }, 1, 1);

        self.canvas.draw_str_bold(x + 20, y + 84, self.t("Aurora Theme:", "Тема Aurora:"), C_TEXT, 1, 1);
        for (i, t) in AccentTheme::ALL.iter().enumerate() {
            let sx = x + 20 + i * 106;
            let sel = self.cfg.theme == *t;
            self.canvas.fill_rounded_rect_alpha(sx, y + 104, 98, 42, 11, t.rgb(), if sel { 235 } else { 110 });
            self.canvas.stroke_rounded_rect_alpha(sx, y + 104, 98, 42, 11, 0xFFFFFF, if sel { 245 } else { 55 });
            self.canvas.draw_str_bold(sx + 10, y + 121, t.name(), 0x090D16, 1, 1);
        }

        self.canvas.fill_rounded_rect_alpha(x + 20, y + 174, 220, 36, 11, accent, 215);
        self.canvas.draw_str_bold(x + 44, y + 188, self.t("Save (OS.CFG)", "Сохранить (OS.CFG)"), 0x090D16, 1, 1);
        self.canvas.draw_str(x + 20, y + 220, self.settings_status, C_OK, None, 1, 1);

        let mut pbuf = [0u8; 64];
        let mut pw = BufWriter::new(&mut pbuf);
        pw.str("GPT ESP: ");
        pw.u32(self.cfg.esp_mb);
        pw.str(" MiB");
        if self.cfg.data_part_mb > 0 {
            pw.str("  •  DATA: ");
            pw.u32(self.cfg.data_part_mb);
            pw.str(" MiB");
        }
        self.canvas.draw_str(x + 20, y + 238, core::str::from_utf8(&pw.buf[..pw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);

        self.canvas.fill_rounded_rect_alpha(x + 20, y + 262, 170, 34, 10, C_WARN, 45);
        self.canvas.draw_str_bold(x + 64, y + 275, self.t("Reboot VM", "Рестарт ВМ"), C_WARN, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 206, y + 262, 170, 34, 10, C_ERR, 45);
        self.canvas.draw_str_bold(x + 250, y + 275, self.t("Power Off", "Выключить"), C_ERR, 1, 1);
    }

    fn draw_app_snake(&mut self, x: usize, y: usize, accent: u32) {
        let cell = 16usize;
        let ox = x + 14;
        let oy = y + 12;
        self.canvas.fill_rounded_rect_alpha(ox, oy, 21 * cell, 13 * cell, 10, 0x050814, 210);
        self.canvas.stroke_rounded_rect_alpha(ox, oy, 21 * cell, 13 * cell, 10, accent, 160);
        self.canvas.fill_circle(ox + self.snake_food.0 * cell + 8, oy + self.snake_food.1 * cell + 8, 6, C_ERR);
        for i in 0..self.snake_len {
            let (sx, sy) = self.snake_body[i];
            self.canvas.fill_rounded_rect(ox + sx * cell + 1, oy + sy * cell + 1, cell - 2, cell - 2, 4, if i == 0 { accent } else { C_OK });
        }
        let mut sb = [0u8; 36];
        let mut sw = BufWriter::new(&mut sb);
        sw.str(if self.snake_alive { self.t("Score: ", "Счёт: ") } else { self.t("Game Over: ", "Игра окончена: ") });
        sw.u32(self.snake_score);
        self.canvas.draw_str_bold(ox, y + 236, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), accent, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 244, y + 228, 102, 28, 9, accent, 180);
        self.canvas.draw_str_bold(x + 266, y + 238, self.t("Restart", "Заново"), 0x090D16, 1, 1);
    }
}
