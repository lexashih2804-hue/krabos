//! KrabOS 0.2 graphical desktop, double-buffered window manager, and 6 native GUI apps.
//! No terminal: everything runs directly via PS/2 mouse, keyboard, PCI, RTC, AHCI, and FAT32.

use core::sync::atomic::Ordering;

use common::bootinfo::BootInfo;
use common::config::{AccentTheme, BufWriter, OsConfig};
use common::fat32::{DirEntry, Fat32Fs};
use common::font::GLYPH_W;
use common::gfx::Canvas;

use crate::arch::{self, KeyEvent, TICKS};
use crate::drivers::ahci::AhciDisk;
use crate::drivers::mouse;
use crate::drivers::pci::PciDevice;
use crate::drivers::rtc;

const MAX_BB_W: usize = 1280;
const MAX_BB_H: usize = 800;

#[repr(C, align(4096))]
struct Backbuffer([u32; MAX_BB_W * MAX_BB_H]);

static mut BACKBUF: Backbuffer = Backbuffer([0; MAX_BB_W * MAX_BB_H]);

const NUM_APPS: usize = 6;
const APP_FILES: usize = 0;
const APP_NOTES: usize = 1;
const APP_DEVICES: usize = 2;
const APP_MONITOR: usize = 3;
const APP_SETTINGS: usize = 4;
const APP_SNAKE: usize = 5;

const APP_TITLES: [&str; NUM_APPS] = [
    "Files (FAT32)",
    "Notes Editor",
    "Hardware & Drivers",
    "System Monitor",
    "Settings",
    "Snake",
];

const APP_SHORT: [&str; NUM_APPS] = ["Files", "Notes", "Devices", "Monitor", "Settings", "Snake"];

const C_BG: u32 = 0x0B1220;
const C_BG_BAND: u32 = 0x0F172A;
const C_BAR: u32 = 0x131D31;
const C_WIN: u32 = 0x0F172A;
const C_WIN_ALT: u32 = 0x162033;
const C_BORDER: u32 = 0x2A3A54;
const C_TEXT: u32 = 0xE2E8F0;
const C_MUTED: u32 = 0x94A3B8;
const C_OK: u32 = 0x34D399;
const C_ERR: u32 = 0xF87171;
const C_WARN: u32 = 0xFBBF24;

#[derive(Clone, Copy)]
struct Window {
    open: bool,
    x: i32,
    y: i32,
    w: usize,
    h: usize,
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
    z_order: [usize; NUM_APPS], // last element = topmost
    dragging: Option<(usize, i32, i32)>,
    prev_left: bool,
    start_open: bool,
    dirty: bool,
    last_sec: u64,
    last_blink: u64,
    cursor_on: bool,

    // Files app state
    cur_dir_cluster: u32,
    cur_dir_label: [u8; 16],
    cur_dir_label_len: usize,
    dir_entries: [DirEntry; 16],
    dir_count: usize,
    files_status: &'static str,

    // Notes app state
    note_name: [u8; 16],
    note_name_len: usize,
    note_dir_cluster: u32,
    note_buf: [u8; 512],
    note_len: usize,
    note_status: &'static str,

    // Settings status
    settings_status: &'static str,

    // Monitor sparkline
    activity: [u8; 32],
    activity_idx: usize,

    // Snake state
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
        let wins = [
            Window { open: true,  x: (w - 410).max(120), y: 40,  w: 380, h: 310 }, // Files
            Window { open: false, x: 260, y: 120, w: 470, h: 340 }, // Notes
            Window { open: true,  x: 118, y: 40,  w: 470, h: 430 }, // Devices
            Window { open: false, x: 300, y: 160, w: 440, h: 280 }, // Monitor
            Window { open: false, x: 240, y: 140, w: 430, h: 310 }, // Settings
            Window { open: false, x: 320, y: 120, w: 368, h: 300 }, // Snake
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
            z_order: [APP_NOTES, APP_MONITOR, APP_SETTINGS, APP_SNAKE, APP_DEVICES, APP_FILES],
            dragging: None,
            prev_left: false,
            start_open: false,
            dirty: true,
            last_sec: u64::MAX,
            last_blink: 0,
            cursor_on: true,
            cur_dir_cluster: 2,
            cur_dir_label: *b"/               ",
            cur_dir_label_len: 1,
            dir_entries: [DirEntry::empty(); 16],
            dir_count: 0,
            files_status: "Click a folder or file",
            note_name: [0; 16],
            note_name_len: 0,
            note_dir_cluster: 2,
            note_buf: [0; 512],
            note_len: 0,
            note_status: "Ready (click Save to persist)",
            settings_status: "Click a theme, then Save to Disk",
            activity: [2; 32],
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
        d.set_note_target(2, "NOTES.TXT");
        d.set_note_text("Welcome to KrabOS 0.2!\nEdit here and click Save to write to disk via AHCI + FAT32.");
        d.reload_dir(2, "/");
        d.reset_snake();
        if d.fat32.is_some() {
            d.files_status = "FAT32 mounted via AHCI DMA";
            if let Some(fs) = d.fat32 {
                if let Some(ref mut disk) = d.ahci {
                    if let Ok(Some(os_dir)) = fs.find_entry(disk, fs.root_cluster, "OS") {
                        d.note_dir_cluster = os_dir.first_cluster;
                        if let Ok(Some(notes)) = fs.find_entry(disk, os_dir.first_cluster, "NOTES.TXT") {
                            if let Ok(n) = fs.read_file(disk, &notes, &mut d.note_buf) {
                                d.note_len = n;
                                d.note_status = "Loaded \\OS\\NOTES.TXT from disk";
                            }
                        }
                    }
                }
            }
        } else {
            d.files_status = "No FAT32 AHCI disk detected";
        }
        d
    }

    pub fn has_ahci(&self) -> bool {
        self.ahci.is_some()
    }

    pub fn has_fat32(&self) -> bool {
        self.fat32.is_some()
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
                self.files_status = "Directory refreshed via AHCI";
            }
            Err(e) => self.files_status = e,
        }
    }

    fn top_window(&self) -> Option<usize> {
        self.z_order.iter().rev().copied().find(|&id| self.wins[id].open)
    }

    fn focus_window(&mut self, id: usize) {
        self.wins[id].open = true;
        if let Some(pos) = self.z_order.iter().position(|&x| x == id) {
            for i in pos..NUM_APPS - 1 {
                self.z_order[i] = self.z_order[i + 1];
            }
            self.z_order[NUM_APPS - 1] = id;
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

    pub fn tick(&mut self) {
        let now = TICKS.load(Ordering::Relaxed);
        let secs = now / 100;
        if secs != self.last_sec {
            self.last_sec = secs;
            self.activity[self.activity_idx] = ((now % 7) as u8 + (self.ahci.as_ref().map_or(0, |a| a.reads + a.writes) % 9) as u8 + 2).min(18);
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
        if self.wins[APP_SNAKE].open && self.top_window() == Some(APP_SNAKE) && self.snake_alive {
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
            if ms.left {
                let max_x = self.canvas.width() as i32 - 80;
                let max_y = self.canvas.height() as i32 - 80;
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
        let h = self.canvas.height() as i32;

        // 1. Taskbar click
        if y >= h - 44 {
            if x >= 10 && x <= 96 {
                self.start_open = !self.start_open;
                self.dirty = true;
                return;
            }
            let mut bx = 108i32;
            for id in 0..NUM_APPS {
                if self.wins[id].open {
                    if x >= bx && x <= bx + 84 {
                        self.focus_window(id);
                        self.start_open = false;
                        return;
                    }
                    bx += 90;
                }
            }
            self.start_open = false;
            self.dirty = true;
            return;
        }

        // 2. Start menu click
        if self.start_open {
            let menu_y = h - 44 - (NUM_APPS as i32 * 30 + 18);
            if x >= 10 && x <= 186 && y >= menu_y && y < h - 44 {
                let idx = ((y - menu_y - 8) / 30).clamp(0, NUM_APPS as i32 - 1) as usize;
                self.focus_window(idx);
                self.start_open = false;
                return;
            }
            self.start_open = false;
            self.dirty = true;
        }

        // 3. Windows hit-test (front to back)
        for &id in self.z_order.iter().rev() {
            let win = self.wins[id];
            if !win.open {
                continue;
            }
            if x >= win.x && x < win.x + win.w as i32 && y >= win.y && y < win.y + win.h as i32 {
                self.focus_window(id);
                // Close button (top-right 24x20)
                if x >= win.x + win.w as i32 - 28 && y <= win.y + 26 {
                    self.wins[id].open = false;
                    self.dirty = true;
                    return;
                }
                // Title bar drag
                if y <= win.y + 28 {
                    self.dragging = Some((id, x - win.x, y - win.y));
                    return;
                }
                // Window content click
                self.handle_window_click(id, x - win.x, y - (win.y + 28));
                return;
            }
        }

        // 4. Desktop icons (left column)
        if x >= 14 && x <= 96 {
            for id in 0..NUM_APPS {
                let iy = 20 + id as i32 * 76;
                if y >= iy && y <= iy + 64 {
                    self.focus_window(id);
                    return;
                }
            }
        }
    }

    fn handle_window_click(&mut self, id: usize, rx: i32, ry: i32) {
        match id {
            APP_FILES => {
                // Toolbar buttons
                if ry >= 8 && ry <= 32 {
                    if rx >= 12 && rx <= 68 {
                        self.reload_dir(2, "/");
                        return;
                    }
                    if rx >= 76 && rx <= 148 {
                        self.reload_dir(self.cur_dir_cluster, "CUR");
                        return;
                    }
                    if rx >= 156 && rx <= 260 {
                        self.set_note_target(self.cur_dir_cluster, "NEW.TXT");
                        self.set_note_text("New file created from Files app.\n");
                        self.note_status = "Editing NEW.TXT (click Save)";
                        self.focus_window(APP_NOTES);
                        return;
                    }
                }
                // Entry rows
                if ry >= 44 && self.fat32.is_some() {
                    let idx = ((ry - 44) / 22) as usize;
                    if idx < self.dir_count {
                        let e = self.dir_entries[idx];
                        if e.is_dir {
                            let mut nbuf = [0u8; 16];
                            let nl = e.name_len.min(16);
                            nbuf[..nl].copy_from_slice(&e.name[..nl]);
                            let ns = core::str::from_utf8(&nbuf[..nl]).unwrap_or("/");
                            self.reload_dir(e.first_cluster, ns);
                        } else {
                            let mut nbuf = [0u8; 16];
                            let nl = e.name_len.min(16);
                            nbuf[..nl].copy_from_slice(&e.name[..nl]);
                            let ns = core::str::from_utf8(&nbuf[..nl]).unwrap_or("FILE.TXT");
                            if let (Some(fs), Some(ref mut disk)) = (self.fat32, &mut self.ahci) {
                                if let Ok(n) = fs.read_file(disk, &e, &mut self.note_buf) {
                                    self.note_len = n;
                                    self.set_note_target(self.cur_dir_cluster, ns);
                                    self.note_status = "Opened from FAT32 disk";
                                    self.focus_window(APP_NOTES);
                                }
                            }
                        }
                    }
                }
            }
            APP_NOTES => {
                // Save button (top-right inside toolbar)
                if ry >= 8 && ry <= 34 && rx >= 342 && rx <= 456 {
                    self.save_note_to_disk();
                }
            }
            APP_SETTINGS => {
                // Theme swatches row
                if ry >= 54 && ry <= 94 {
                    for (i, theme) in AccentTheme::ALL.iter().enumerate() {
                        let sx = 18 + i as i32 * 98;
                        if rx >= sx && rx <= sx + 90 {
                            self.cfg.theme = *theme;
                            self.settings_status = "Theme applied (click Save to persist)";
                            self.dirty = true;
                            return;
                        }
                    }
                }
                // Save Settings button
                if ry >= 134 && ry <= 166 && rx >= 18 && rx <= 220 {
                    self.save_config_to_disk();
                    return;
                }
                // Reboot / Power Off
                if ry >= 210 && ry <= 246 {
                    if rx >= 18 && rx <= 178 {
                        arch::reboot();
                    }
                    if rx >= 194 && rx <= 354 {
                        arch::halt_forever();
                    }
                }
            }
            APP_SNAKE => {
                if ry >= 230 && ry <= 258 && rx >= 240 && rx <= 340 {
                    self.reset_snake();
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    fn save_note_to_disk(&mut self) {
        let Some(fs) = self.fat32 else {
            self.note_status = "Error: no FAT32 AHCI disk";
            return;
        };
        let Some(ref mut disk) = self.ahci else {
            self.note_status = "Error: AHCI unavailable";
            return;
        };
        let mut nbuf = [0u8; 16];
        let nl = self.note_name_len.min(16);
        nbuf[..nl].copy_from_slice(&self.note_name[..nl]);
        let name = core::str::from_utf8(&nbuf[..nl]).unwrap_or("NOTES.TXT");
        match fs.write_file(disk, self.note_dir_cluster, name, &self.note_buf[..self.note_len]) {
            Ok(()) => {
                self.note_status = "Saved persistently to disk via AHCI!";
                if self.cur_dir_cluster == self.note_dir_cluster {
                    let _ = fs.list_dir(disk, self.cur_dir_cluster, &mut self.dir_entries).map(|n| self.dir_count = n);
                }
            }
            Err(e) => self.note_status = e,
        }
        self.dirty = true;
    }

    fn save_config_to_disk(&mut self) {
        let Some(fs) = self.fat32 else {
            self.settings_status = "Error: no FAT32 AHCI disk";
            return;
        };
        let Some(ref mut disk) = self.ahci else {
            self.settings_status = "Error: AHCI unavailable";
            return;
        };
        let mut buf = [0u8; 512];
        let len = self.cfg.serialize(&mut buf);
        match fs.find_entry(disk, fs.root_cluster, "OS") {
            Ok(Some(os_dir)) => match fs.write_file(disk, os_dir.first_cluster, "OS.CFG", &buf[..len]) {
                Ok(()) => self.settings_status = "Saved \\OS\\OS.CFG via AHCI + FAT32!",
                Err(e) => self.settings_status = e,
            },
            _ => self.settings_status = "Error: \\OS folder missing",
        }
        self.dirty = true;
    }

    fn render(&mut self) {
        let w = self.canvas.width();
        let h = self.canvas.height();
        let accent = self.cfg.theme.rgb();

        // Wallpaper
        self.canvas.clear(C_BG);
        self.canvas.fill_rect(0, 0, w, 4, accent);
        self.canvas.fill_rect(0, h / 2, w, h / 2, C_BG_BAND);
        // Subtle diagonal accent line & crab watermark
        self.canvas.draw_crab_logo(w.saturating_sub(150), h.saturating_sub(156), 9, 0x162238);
        self.canvas.draw_str(w.saturating_sub(142), h.saturating_sub(70), "KrabOS 0.2", 0x1E2D47, None, 1, 1);

        // Desktop icons (left column)
        for id in 0..NUM_APPS {
            let iy = 20 + id * 76;
            self.draw_desktop_icon(18, iy, id, accent);
        }

        // Windows back-to-front
        let top = self.top_window();
        let order = self.z_order;
        for id in order {
            if self.wins[id].open {
                self.draw_window(id, top == Some(id), accent);
            }
        }

        // Start Menu popup
        if self.start_open {
            let mh = NUM_APPS * 30 + 18;
            let my = h - 44 - mh;
            self.canvas.draw_panel(10, my, 176, mh, C_WIN_ALT, accent);
            for id in 0..NUM_APPS {
                let ry = my + 8 + id * 30;
                self.canvas.fill_rect(18, ry + 5, 10, 10, accent);
                self.canvas.draw_str(36, ry + 6, APP_TITLES[id], C_TEXT, None, 1, 1);
            }
        }

        // Bottom Taskbar / Dock
        let ty = h - 44;
        self.canvas.fill_rect(0, ty, w, 44, C_BAR);
        self.canvas.fill_rect(0, ty, w, 2, accent);
        self.canvas.draw_panel(10, ty + 7, 86, 30, if self.start_open { accent } else { C_WIN_ALT }, accent);
        self.canvas.draw_crab_logo(17, ty + 11, 2, if self.start_open { C_BG } else { accent });
        self.canvas.draw_str(48, ty + 18, "Krab", if self.start_open { C_BG } else { C_TEXT }, None, 1, 1);

        let mut bx = 108usize;
        for id in 0..NUM_APPS {
            if self.wins[id].open {
                let focused = top == Some(id);
                self.canvas.draw_panel(bx, ty + 7, 84, 30, if focused { 0x22324D } else { C_WIN }, if focused { accent } else { C_BORDER });
                self.canvas.draw_str(bx + 10, ty + 18, APP_SHORT[id], if focused { 0xFFFFFF } else { C_MUTED }, None, 1, 1);
                bx += 90;
            }
        }

        // System tray: AHCI badge + live CMOS RTC clock
        let dt = rtc::read_datetime();
        let mut tbuf = [0u8; 40];
        let mut tw = BufWriter::new(&mut tbuf);
        tw.str(if self.fat32.is_some() { "DISK:OK  " } else { "DISK:--  " });
        if dt.hour < 10 { tw.byte(b'0'); }
        tw.u32(dt.hour as u32);
        tw.byte(b':');
        if dt.min < 10 { tw.byte(b'0'); }
        tw.u32(dt.min as u32);
        tw.byte(b':');
        if dt.sec < 10 { tw.byte(b'0'); }
        tw.u32(dt.sec as u32);
        tw.str("  ");
        tw.u32(dt.year as u32);
        tw.byte(b'-');
        if dt.month < 10 { tw.byte(b'0'); }
        tw.u32(dt.month as u32);
        tw.byte(b'-');
        if dt.day < 10 { tw.byte(b'0'); }
        tw.u32(dt.day as u32);
        let tray = core::str::from_utf8(&tw.buf[..tw.pos]).unwrap_or("");
        let rx = w.saturating_sub(tray.len() * GLYPH_W + 18);
        self.canvas.draw_str(rx, ty + 18, tray, C_TEXT, None, 1, 1);

        // Mouse cursor drawn last
        let ms = mouse::state();
        self.canvas.draw_cursor(ms.x as usize, ms.y as usize, accent);
        self.canvas.present();
    }

    fn draw_desktop_icon(&mut self, x: usize, y: usize, id: usize, accent: u32) {
        let color = match id {
            APP_FILES => 0x38BDF8,
            APP_NOTES => 0xFBBF24,
            APP_DEVICES => accent,
            APP_MONITOR => 0x34D399,
            APP_SETTINGS => 0xA78BFA,
            _ => 0xF87171,
        };
        self.canvas.draw_panel(x + 12, y, 44, 40, C_WIN_ALT, color);
        match id {
            APP_FILES => {
                self.canvas.fill_rect(x + 20, y + 12, 12, 5, color);
                self.canvas.fill_rect(x + 20, y + 16, 28, 16, color);
            }
            APP_NOTES => {
                self.canvas.fill_rect(x + 22, y + 9, 24, 22, 0xE2E8F0);
                self.canvas.fill_rect(x + 26, y + 14, 16, 2, C_BG);
                self.canvas.fill_rect(x + 26, y + 20, 16, 2, C_BG);
                self.canvas.fill_rect(x + 26, y + 26, 10, 2, C_BG);
            }
            APP_DEVICES => {
                self.canvas.fill_rect(x + 23, y + 10, 22, 20, color);
                self.canvas.fill_rect(x + 27, y + 14, 14, 12, C_BG);
            }
            APP_MONITOR => {
                self.canvas.fill_rect(x + 20, y + 22, 6, 10, color);
                self.canvas.fill_rect(x + 30, y + 14, 6, 18, color);
                self.canvas.fill_rect(x + 40, y + 10, 6, 22, color);
            }
            APP_SETTINGS => {
                self.canvas.rect_outline(x + 23, y + 10, 22, 20, 4, color);
                self.canvas.fill_rect(x + 31, y + 17, 6, 6, 0xFFFFFF);
            }
            _ => {
                self.canvas.fill_rect(x + 20, y + 18, 22, 6, C_OK);
                self.canvas.fill_rect(x + 36, y + 12, 6, 12, C_OK);
                self.canvas.fill_rect(x + 44, y + 12, 6, 6, color);
            }
        }
        let label = APP_SHORT[id];
        let lx = x + (68usize.saturating_sub(label.len() * GLYPH_W)) / 2;
        self.canvas.draw_str(lx, y + 48, label, C_TEXT, None, 1, 1);
    }

    fn draw_window(&mut self, id: usize, focused: bool, accent: u32) {
        let win = self.wins[id];
        let x = win.x.max(0) as usize;
        let y = win.y.max(0) as usize;
        let border = if focused { accent } else { C_BORDER };
        // Subtle drop shadow
        self.canvas.fill_rect(x + 4, y + 4, win.w, win.h, 0x050911);
        self.canvas.draw_panel(x, y, win.w, win.h, C_WIN, border);
        self.canvas.fill_rect(x + 2, y + 2, win.w - 4, 26, if focused { 0x1E293B } else { C_WIN_ALT });
        self.canvas.draw_str(x + 12, y + 11, APP_TITLES[id], if focused { 0xFFFFFF } else { C_MUTED }, None, 1, 1);
        // Close button
        self.canvas.fill_rect(x + win.w - 26, y + 6, 18, 18, C_ERR);
        self.canvas.draw_str(x + win.w - 21, y + 11, "x", 0xFFFFFF, None, 1, 1);

        let cx = x + 2;
        let cy = y + 28;
        let cw = win.w - 4;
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
        self.canvas.draw_panel(x + 10, y + 8, 56, 24, C_WIN_ALT, C_BORDER);
        self.canvas.draw_str(x + 22, y + 16, "Root", C_TEXT, None, 1, 1);
        self.canvas.draw_panel(x + 74, y + 8, 72, 24, C_WIN_ALT, C_BORDER);
        self.canvas.draw_str(x + 82, y + 16, "Refresh", C_TEXT, None, 1, 1);
        self.canvas.draw_panel(x + 154, y + 8, 104, 24, C_WIN_ALT, accent);
        self.canvas.draw_str(x + 164, y + 16, "+ New Note", accent, None, 1, 1);

        let dir_lbl = core::str::from_utf8(&self.cur_dir_label[..self.cur_dir_label_len]).unwrap_or("/");
        self.canvas.draw_str(x + 268, y + 16, dir_lbl, C_WARN, None, 1, 1);
        self.canvas.fill_rect(x + 10, y + 38, w - 20, 1, C_BORDER);

        if self.fat32.is_none() {
            self.canvas.draw_str(x + 16, y + 60, "No GPT/FAT32 SATA disk mounted.", C_ERR, None, 1, 1);
            return;
        }
        let max_rows = 10.min(self.dir_count);
        let mut rbuf = [0u8; 48];
        for i in 0..max_rows {
            let e = self.dir_entries[i];
            let ry = y + 44 + i * 22;
            if i % 2 == 0 {
                self.canvas.fill_rect(x + 10, ry, w - 20, 20, 0x131D31);
            }
            let mut rw = BufWriter::new(&mut rbuf);
            rw.str(if e.is_dir { "[DIR]  " } else { "[FILE] " });
            rw.str(e.name_str());
            self.canvas.draw_str(
                x + 16,
                ry + 6,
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
                self.canvas.draw_str(x + w - 92, ry + 6, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);
            }
        }
        self.canvas.draw_str(x + 12, y + 266, self.files_status, C_OK, None, 1, 1);
    }

    fn draw_app_notes(&mut self, x: usize, y: usize, w: usize, accent: u32) {
        let name = core::str::from_utf8(&self.note_name[..self.note_name_len]).unwrap_or("NOTES.TXT");
        self.canvas.draw_str(x + 14, y + 16, name, C_WARN, None, 1, 1);
        self.canvas.draw_panel(x + 340, y + 8, 114, 26, accent, 0xFFFFFF);
        self.canvas.draw_str(x + 354, y + 17, "Save to Disk", C_BG, None, 1, 1);
        self.canvas.draw_panel(x + 10, y + 40, w - 20, 232, 0x090E1A, C_BORDER);

        // Render text lines wrapped cleanly
        let text = core::str::from_utf8(&self.note_buf[..self.note_len]).unwrap_or("");
        let mut col = 0usize;
        let mut row = 0usize;
        let max_cols = 53usize;
        let max_rows = 16usize;
        for b in text.bytes() {
            if b == b'\n' {
                col = 0;
                row += 1;
                if row >= max_rows { break; }
                continue;
            }
            if col >= max_cols {
                col = 0;
                row += 1;
                if row >= max_rows { break; }
            }
            self.canvas.draw_char(x + 18 + col * GLYPH_W, y + 50 + row * 13, b, C_TEXT, None, 1, 1);
            col += 1;
        }
        if self.cursor_on && row < max_rows {
            self.canvas.fill_rect(x + 18 + col * GLYPH_W, y + 49 + row * 13, 6, 10, accent);
        }
        self.canvas.draw_str(x + 12, y + 286, self.note_status, C_OK, None, 1, 1);
    }

    fn draw_app_devices(&mut self, x: usize, y: usize, w: usize, accent: u32) {
        let ms = mouse::state();
        let mut buf = [0u8; 64];
        let mut ry = y + 12;

        self.canvas.draw_str(x + 14, ry, "CORE & DRIVERS:", accent, None, 1, 1);
        ry += 16;

        let rows: [(&str, bool); 4] = [
            ("GDT + Paging + IDT + PIC + PIT (100Hz)", true),
            ("PS/2 Keyboard (IRQ1)", true),
            ("PS/2 Mouse (IRQ12)", ms.present),
            ("CMOS RTC Real-Time Clock", true),
        ];
        for (name, ok) in rows {
            self.canvas.draw_str(x + 14, ry, if ok { "[OK] " } else { "[--] " }, if ok { C_OK } else { C_ERR }, None, 1, 1);
            self.canvas.draw_str(x + 54, ry, name, C_TEXT, None, 1, 1);
            ry += 14;
        }

        // Mouse coords live line
        {
            let mut bw = BufWriter::new(&mut buf);
            bw.str("     Cursor: (");
            bw.u32(ms.x.max(0) as u32);
            bw.str(", ");
            bw.u32(ms.y.max(0) as u32);
            bw.str(")  IRQ12 hits: ");
            bw.u32(ms.irq_count);
            self.canvas.draw_str(x + 14, ry, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);
            ry += 16;
        }

        // AHCI line
        if let Some(ref a) = self.ahci {
            self.canvas.draw_str(x + 14, ry, "[OK] ", C_OK, None, 1, 1);
            let mut bw = BufWriter::new(&mut buf);
            bw.str("AHCI SATA p");
            bw.u32(a.port as u32);
            bw.str(": ");
            bw.u64((a.total_sectors * 512) / (1024 * 1024));
            bw.str(" MiB | R:");
            bw.u32(a.reads);
            bw.str(" W:");
            bw.u32(a.writes);
            self.canvas.draw_str(x + 54, ry, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), C_TEXT, None, 1, 1);
            ry += 14;
            self.canvas.draw_str(x + 54, ry, a.model_str(), C_MUTED, None, 1, 1);
        } else {
            self.canvas.draw_str(x + 14, ry, "[--] AHCI SATA disk not found", C_ERR, None, 1, 1);
            ry += 14;
        }
        ry += 18;

        // PCI devices table
        self.canvas.fill_rect(x + 10, ry - 4, w - 20, 1, C_BORDER);
        let mut hdr = BufWriter::new(&mut buf);
        hdr.str("PCI BUS SCAN (");
        hdr.u32(self.pci_devs.len() as u32);
        hdr.str(" devices):");
        self.canvas.draw_str(x + 14, ry + 2, core::str::from_utf8(&hdr.buf[..hdr.pos]).unwrap_or(""), accent, None, 1, 1);
        ry += 18;

        let show = self.pci_devs.len().min(16);
        for d in &self.pci_devs[..show] {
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
            self.canvas.draw_str(x + 14, ry, core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or(""), C_TEXT, None, 1, 1);
            ry += 13;
        }
    }

    fn draw_app_monitor(&mut self, x: usize, y: usize, w: usize, accent: u32) {
        let mut buf = [0u8; 80];
        let vendor = core::str::from_utf8(&self.cpu_vendor).unwrap_or("?");
        let brand = core::str::from_utf8(&self.cpu_brand[..self.cpu_brand_len]).unwrap_or("x86_64");
        self.canvas.draw_str(x + 14, y + 14, brand, 0xFFFFFF, None, 1, 1);
        {
            let mut bw = BufWriter::new(&mut buf);
            bw.str("Vendor: ");
            bw.str(vendor);
            bw.str(" | User: ");
            bw.str(self.cfg.username());
            bw.str("@");
            bw.str(self.cfg.hostname());
            self.canvas.draw_str(x + 14, y + 32, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);
        }

        let total_mb = (self.info.total_ram_bytes / (1024 * 1024)).max(1);
        let used_mb = 6u64; // kernel + backbuffer (~4.5 MiB)
        let pct = ((used_mb * 100) / total_mb).clamp(1, 100) as usize;
        {
            let mut bw = BufWriter::new(&mut buf);
            bw.str("Memory Footprint: ~");
            bw.u64(used_mb);
            bw.str(" / ");
            bw.u64(total_mb);
            bw.str(" MiB  (includes 4 MiB backbuffer)");
            self.canvas.draw_str(x + 14, y + 60, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), C_TEXT, None, 1, 1);
        }
        self.canvas.draw_progress(x + 14, y + 78, w - 28, 22, pct, accent);

        let ticks = TICKS.load(Ordering::Relaxed);
        {
            let mut bw = BufWriter::new(&mut buf);
            bw.str("Display: ");
            bw.u32(self.info.fb.width);
            bw.str("x");
            bw.u32(self.info.fb.height);
            bw.str(" | Uptime: ");
            bw.u64(ticks / 100);
            bw.str("s (");
            bw.u64(ticks);
            bw.str(" ticks)");
            self.canvas.draw_str(x + 14, y + 114, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), C_OK, None, 1, 1);
        }

        // Mini sparkline
        self.canvas.draw_panel(x + 14, y + 140, w - 28, 86, 0x090E1A, C_BORDER);
        self.canvas.draw_str(x + 22, y + 148, "Kernel / I/O Activity", C_MUTED, None, 1, 1);
        for i in 0..self.activity.len() {
            let idx = (self.activity_idx + i) % self.activity.len();
            let bh = (self.activity[idx] as usize * 3).clamp(4, 54);
            self.canvas.fill_rect(x + 26 + i * 12, y + 220 - bh, 8, bh, accent);
        }
    }

    fn draw_app_settings(&mut self, x: usize, y: usize, _w: usize, accent: u32) {
        self.canvas.draw_str(x + 18, y + 18, "Accent Theme (updates live!):", C_TEXT, None, 1, 1);
        for (i, t) in AccentTheme::ALL.iter().enumerate() {
            let sx = x + 18 + i * 98;
            let sel = self.cfg.theme == *t;
            self.canvas.draw_panel(sx, y + 50, 90, 40, t.rgb(), if sel { 0xFFFFFF } else { C_BORDER });
            self.canvas.draw_str(sx + 8, y + 66, t.name(), C_BG, None, 1, 1);
        }

        self.canvas.draw_panel(x + 18, y + 130, 202, 34, accent, 0xFFFFFF);
        self.canvas.draw_str(x + 36, y + 143, "Save Settings (OS.CFG)", C_BG, None, 1, 1);
        self.canvas.draw_str(x + 18, y + 178, self.settings_status, C_OK, None, 1, 1);

        self.canvas.draw_panel(x + 18, y + 210, 160, 36, C_WIN_ALT, C_WARN);
        self.canvas.draw_str(x + 62, y + 224, "Reboot VM", C_WARN, None, 1, 1);

        self.canvas.draw_panel(x + 194, y + 210, 160, 36, C_WIN_ALT, C_ERR);
        self.canvas.draw_str(x + 236, y + 224, "Power Off", C_ERR, None, 1, 1);
    }

    fn draw_app_snake(&mut self, x: usize, y: usize, accent: u32) {
        let cell = 16usize;
        let ox = x + 14;
        let oy = y + 14;
        self.canvas.draw_panel(ox, oy, 21 * cell, 13 * cell, 0x050914, accent);
        self.canvas.fill_rect(ox + self.snake_food.0 * cell + 2, oy + self.snake_food.1 * cell + 2, cell - 4, cell - 4, C_ERR);
        for i in 0..self.snake_len {
            let (sx, sy) = self.snake_body[i];
            self.canvas.fill_rect(ox + sx * cell + 1, oy + sy * cell + 1, cell - 2, cell - 2, if i == 0 { accent } else { C_OK });
        }
        let mut sb = [0u8; 32];
        let mut sw = BufWriter::new(&mut sb);
        sw.str(if self.snake_alive { "Score: " } else { "Game Over! Score: " });
        sw.u32(self.snake_score);
        self.canvas.draw_str(ox, y + 238, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), accent, None, 1, 1);
        self.canvas.draw_panel(x + 240, y + 230, 100, 26, C_WIN_ALT, accent);
        self.canvas.draw_str(x + 260, y + 239, "Restart", C_TEXT, None, 1, 1);
    }
}
