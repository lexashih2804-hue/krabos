//! KrabOS 0.6 Aurora — Fluent glassmorphism desktop, right-click context menu,
//! floating centered dock, 3x3 Start Menu, RU/EN Cyrillic typing, and 9 native apps:
//! Files (ESP/DATA FAT32), Notepad, Devices, Monitor, Settings, Snake, Calc, Paint, KrabPlay (.KBG).

use core::sync::atomic::Ordering;

use common::bootinfo::BootInfo;
use common::config::{AccentTheme, BufWriter, Language, OsConfig};
use common::fat32::{DirEntry, Fat32Fs};
use common::font::GLYPH_W;
use common::gfx::{aurora_pixel, Canvas};
use common::kbg::{
    KbgGame, ARENA_H, ARENA_W, KIND_COIN, KIND_DECOR, KIND_GOAL, KIND_HAZARD, KIND_PLAYER,
    KIND_SOLID, MAX_ENTITIES,
};
use common::toolkit;
use common::voltgrid::VoltGridPuzzle;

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

const PAINT_W: usize = 152;
const PAINT_H: usize = 96;
static mut PAINT_BUF: [u32; PAINT_W * PAINT_H] = [0x090E1C; PAINT_W * PAINT_H];

const NUM_APPS: usize = 12;
const TOOLS_COUNT: usize = 9;
const TERM_PROMPT: &str = "krab> ";
const APP_FILES: usize = 0;
const APP_NOTES: usize = 1;
const APP_DEVICES: usize = 2;
const APP_MONITOR: usize = 3;
const APP_SETTINGS: usize = 4;
const APP_SNAKE: usize = 5;
const APP_CALC: usize = 6;
const APP_PAINT: usize = 7;
const APP_PLAY: usize = 8;
const APP_VOLT: usize = 9;
const APP_TOOLS: usize = 10;
const APP_TERM: usize = 11;

const C_OK: u32 = 0x34D399;
const C_ERR: u32 = 0xF87171;
const C_WARN: u32 = 0xFBBF24;
const C_TEXT: u32 = 0xF1F5F9;
const C_MUTED: u32 = 0xCBD5E1;

const PAINT_PALETTE: [u32; 8] = [
    0xFFFFFF, 0xFF7B47, 0xFBBF24, 0x34D399, 0x38BDF8, 0x818CF8, 0xF472B6, 0x090E1C,
];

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
    fat32_esp: Option<Fat32Fs>,
    fat32_data: Option<Fat32Fs>,
    active_part: u8, // 0=ESP, 1=DATA
    cpu_vendor: [u8; 12],
    cpu_brand: [u8; 48],
    cpu_brand_len: usize,
    wins: [Window; NUM_APPS],
    z_order: [usize; NUM_APPS],
    dragging: Option<(usize, i32, i32)>,
    prev_left: bool,
    prev_right: bool,
    start_open: bool,
    ctx_open: bool,
    ctx_x: i32,
    ctx_y: i32,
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

    // Notepad
    note_name: [u8; 16],
    note_name_len: usize,
    note_dir_cluster: u32,
    note_buf: [u8; 768],
    note_len: usize,
    note_status: &'static str,

    settings_status: &'static str,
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

    // Calculator
    calc_acc: i64,
    calc_cur: i64,
    calc_op: u8, // 0=none, b'+', b'-', b'*', b'/'
    calc_fresh: bool,

    // Paint
    paint_color_idx: usize,
    paint_brush: usize,

    // KrabPlay (.KBG Unity game runner)
    kbg_game: KbgGame,
    kbg_px: i32,
    kbg_py: i32,
    kbg_pw: i32,
    kbg_ph: i32,
    kbg_vy: i32,
    kbg_grounded: bool,
    kbg_collected: [bool; MAX_ENTITIES],
    kbg_score: u32,
    kbg_state: u8, // 0=playing, 1=won, 2=dead
    kbg_tick: u64,

    // Native VoltGrid wire puzzle (ported from D:\voltgrid\код\...\MiniGame.cs)
    vg_puzzle: VoltGridPuzzle,

    // KrabTools utilities (11th app)
    tools_tab: usize,
    tools_input: [u8; 64],
    tools_input_len: usize,
    tools_output: [u8; 128],
    tools_output_len: usize,
    tools_status: &'static str,
    tools_cal_y: i32,
    tools_cal_m: u8,
    sw_running: bool,
    sw_start: u64,
    sw_elapsed: u64,
    tools_sw_tick: u64,
    tools_rng: u64,

    // KrabShell terminal (12th app)
    term_buf: [u8; 2048],
    term_len: usize,
    term_in: [u8; 64],
    term_in_len: usize,
    term_hist: [[u8; 64]; 8],
    term_hist_len: [u8; 8],
    term_hist_count: usize,
    term_hist_sel: usize,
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

        let (fat32_esp, fat32_data) = if let Some(ref mut d) = ahci {
            (Fat32Fs::mount(d).ok(), Fat32Fs::mount_data(d).ok())
        } else {
            (None, None)
        };

        let w = fb.width as i32;
        let open_def = !cfg.minimal_preset;
        let wins = [
            Window { open: open_def, minimized: false, maximized: false, x: (w - 434).max(120), y: 44,  w: 404, h: 350, rx: 0, ry: 0, rw: 404, rh: 350 }, // Files
            Window { open: false,    minimized: false, maximized: false, x: 210, y: 86,  w: 500, h: 390, rx: 0, ry: 0, rw: 500, rh: 390 }, // Notes
            Window { open: open_def, minimized: false, maximized: false, x: 108, y: 44,  w: 468, h: 454, rx: 0, ry: 0, rw: 468, rh: 454 }, // Devices
            Window { open: false,    minimized: false, maximized: false, x: 270, y: 120, w: 456, h: 300, rx: 0, ry: 0, rw: 456, rh: 300 }, // Monitor
            Window { open: false,    minimized: false, maximized: false, x: 220, y: 108, w: 466, h: 368, rx: 0, ry: 0, rw: 466, rh: 368 }, // Settings
            Window { open: false,    minimized: false, maximized: false, x: 300, y: 112, w: 372, h: 306, rx: 0, ry: 0, rw: 372, rh: 306 }, // Snake
            Window { open: false,    minimized: false, maximized: false, x: 340, y: 124, w: 268, h: 320, rx: 0, ry: 0, rw: 268, rh: 320 }, // Calc
            Window { open: false,    minimized: false, maximized: false, x: 260, y: 104, w: 348, h: 304, rx: 0, ry: 0, rw: 348, rh: 304 }, // Paint
            Window { open: false,    minimized: false, maximized: false, x: 250, y: 100, w: 424, h: 344, rx: 0, ry: 0, rw: 424, rh: 344 }, // KrabPlay
            Window { open: open_def, minimized: false, maximized: false, x: 318, y: 120, w: 364, h: 368, rx: 0, ry: 0, rw: 364, rh: 368 }, // VoltGrid
            Window { open: false,    minimized: false, maximized: false, x: 240, y: 60,  w: 500, h: 456, rx: 0, ry: 0, rw: 500, rh: 456 }, // KrabTools
            Window { open: false,    minimized: false, maximized: false, x: 170, y: 64,  w: 560, h: 430, rx: 0, ry: 0, rw: 560, rh: 430 }, // KrabShell
        ];

        unsafe {
            let p = core::ptr::addr_of_mut!(PAINT_BUF) as *mut u32;
            for i in 0..(PAINT_W * PAINT_H) {
                *p.add(i) = 0x090E1C;
            }
        }

        let mut d = Self {
            canvas,
            info,
            cfg,
            pci_devs,
            ahci,
            fat32_esp,
            fat32_data,
            active_part: 0,
            cpu_vendor,
            cpu_brand,
            cpu_brand_len,
            wins,
            z_order: [APP_TERM, APP_TOOLS, APP_NOTES, APP_MONITOR, APP_SETTINGS, APP_SNAKE, APP_CALC, APP_PAINT, APP_PLAY, APP_FILES, APP_DEVICES, APP_VOLT],
            dragging: None,
            prev_left: false,
            prev_right: false,
            start_open: false,
            ctx_open: false,
            ctx_x: 0,
            ctx_y: 0,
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
            note_buf: [0; 768],
            note_len: 0,
            note_status: "OK",
            settings_status: "",
            activity: [3; 32],
            activity_idx: 0,
            snake_body: [(0, 0); 128],
            snake_len: 4,
            snake_dir: (1, 0),
            snake_food: (15, 7),
            snake_score: 0,
            snake_alive: true,
            snake_seed: arch::read_tsc() | 1,
            snake_tick: 0,
            calc_acc: 0,
            calc_cur: 0,
            calc_op: 0,
            calc_fresh: true,
            paint_color_idx: 1,
            paint_brush: 2,
            kbg_game: KbgGame::voltgrid_level(),
            kbg_px: 16,
            kbg_py: 196,
            kbg_pw: 16,
            kbg_ph: 18,
            kbg_vy: 0,
            kbg_grounded: false,
            kbg_collected: [false; MAX_ENTITIES],
            kbg_score: 0,
            kbg_state: 0,
            kbg_tick: 0,
            vg_puzzle: VoltGridPuzzle::new(0, arch::read_tsc() | 1),
            tools_tab: 0,
            tools_input: [0; 64],
            tools_input_len: 0,
            tools_output: [0; 128],
            tools_output_len: 0,
            tools_status: "",
            tools_cal_y: {
                let dt = rtc::read_datetime();
                dt.year as i32
            },
            tools_cal_m: rtc::read_datetime().month,
            sw_running: false,
            sw_start: 0,
            sw_elapsed: 0,
            tools_sw_tick: 0,
            tools_rng: arch::read_tsc() | 1,
            term_buf: [0; 2048],
            term_len: 0,
            term_in: [0; 64],
            term_in_len: 0,
            term_hist: [[0; 64]; 8],
            term_hist_len: [0; 8],
            term_hist_count: 0,
            term_hist_sel: 0,
        };
        d.rebuild_wallpaper();
        d.reset_kbg();
        d.set_note_target(2, "NOTES.TXT");
        d.set_note_text(if d.cfg.lang == Language::Ru {
            "Привет, KrabOS 0.6!\nПечатай на RU/EN и жми Сохранить."
        } else {
            "Welcome to KrabOS 0.6!\nType RU/EN and click Save."
        });
        d.reload_dir(2, "/");
        d.reset_snake();
        if let (Some(fs), Some(ref mut disk)) = (d.fat32_esp, &mut d.ahci) {
            // Home folder C:\User (fallback: legacy \OS)
            let home = match fs.find_entry(disk, fs.root_cluster, "USER") {
                Ok(Some(dir)) => Some(dir.first_cluster),
                _ => match fs.find_entry(disk, fs.root_cluster, "OS") {
                    Ok(Some(dir)) => Some(dir.first_cluster),
                    _ => None,
                },
            };
            if let Some(hc) = home {
                d.note_dir_cluster = hc;
                if let Ok(Some(notes)) = fs.find_entry(disk, hc, "NOTES.TXT") {
                    if let Ok(n) = fs.read_file(disk, &notes, &mut d.note_buf) {
                        d.note_len = n;
                    }
                }
            }
        }
        if d.cfg.lang == Language::Ru {
            d.term_print_line("KrabOS 0.6 Aurora — KrabShell");
            d.term_print_line("Введи 'help' — список команд.");
        } else {
            d.term_print_line("KrabOS 0.6 Aurora — KrabShell");
            d.term_print_line("Type 'help' for commands.");
        }
        d
    }

    pub fn has_ahci(&self) -> bool { self.ahci.is_some() }
    pub fn has_fat32(&self) -> bool { self.fat32_esp.is_some() }

    fn active_fs(&self) -> Option<Fat32Fs> {
        if self.active_part == 1 { self.fat32_data } else { self.fat32_esp }
    }

    fn t<'b>(&self, en: &'b str, ru: &'b str) -> &'b str {
        if self.cfg.lang == Language::Ru { ru } else { en }
    }

    fn app_title(&self, id: usize) -> &'static str {
        match (self.cfg.lang, id) {
            (Language::Ru, APP_FILES) => "Файлы (GPT/FAT32)",
            (Language::Ru, APP_NOTES) => "Блокнот (RU/EN)",
            (Language::Ru, APP_DEVICES) => "Устройства и драйверы",
            (Language::Ru, APP_MONITOR) => "Монитор системы",
            (Language::Ru, APP_SETTINGS) => "Настройки",
            (Language::Ru, APP_SNAKE) => "Змейка",
            (Language::Ru, APP_CALC) => "Калькулятор",
            (Language::Ru, APP_PAINT) => "Рисовалка",
            (Language::Ru, APP_PLAY) => "KrabPlay (.KBG)",
            (Language::Ru, APP_TOOLS) => "KrabTools: утилиты",
            (Language::Ru, APP_TERM) => "KrabShell: терминал",
            (Language::Ru, _) => "VoltGrid: Провода",
            (Language::En, APP_FILES) => "Files (GPT/FAT32)",
            (Language::En, APP_NOTES) => "Notepad (RU/EN)",
            (Language::En, APP_DEVICES) => "Devices & Drivers",
            (Language::En, APP_MONITOR) => "System Monitor",
            (Language::En, APP_SETTINGS) => "Settings",
            (Language::En, APP_SNAKE) => "Snake",
            (Language::En, APP_CALC) => "Calculator",
            (Language::En, APP_PAINT) => "Paint",
            (Language::En, APP_PLAY) => "KrabPlay (.KBG)",
            (Language::En, APP_TOOLS) => "KrabTools: Utilities",
            (Language::En, APP_TERM) => "KrabShell: Terminal",
            (Language::En, _) => "VoltGrid: Wires",
        }
    }

    fn app_short(&self, id: usize) -> &'static str {
        match (self.cfg.lang, id) {
            (Language::Ru, APP_FILES) => "Файлы",
            (Language::Ru, APP_NOTES) => "Блокнот",
            (Language::Ru, APP_DEVICES) => "Драйверы",
            (Language::Ru, APP_MONITOR) => "Монитор",
            (Language::Ru, APP_SETTINGS) => "Настр.",
            (Language::Ru, APP_SNAKE) => "Змейка",
            (Language::Ru, APP_CALC) => "Кальк.",
            (Language::Ru, APP_PAINT) => "Paint",
            (Language::Ru, APP_PLAY) => "Игры",
            (Language::Ru, APP_TOOLS) => "Тулки",
            (Language::Ru, APP_TERM) => "Терминал",
            (Language::Ru, _) => "VoltGrid",
            (Language::En, APP_FILES) => "Files",
            (Language::En, APP_NOTES) => "Notes",
            (Language::En, APP_DEVICES) => "Devices",
            (Language::En, APP_MONITOR) => "Monitor",
            (Language::En, APP_SETTINGS) => "Settings",
            (Language::En, APP_SNAKE) => "Snake",
            (Language::En, APP_CALC) => "Calc",
            (Language::En, APP_PAINT) => "Paint",
            (Language::En, APP_PLAY) => "KrabPlay",
            (Language::En, APP_TOOLS) => "Tools",
            (Language::En, APP_TERM) => "Terminal",
            (Language::En, _) => "VoltGrid",
        }
    }

    fn app_color(&self, id: usize) -> u32 {
        match id {
            APP_FILES => 0x38BDF8,
            APP_NOTES => 0xFBBF24,
            APP_DEVICES => self.cfg.theme.rgb(),
            APP_MONITOR => 0x34D399,
            APP_SETTINGS => 0xC084FC,
            APP_SNAKE => 0xFB7185,
            APP_CALC => 0x60A5FA,
            APP_PAINT => 0xF472B6,
            APP_PLAY => 0x2DD4BF,
            APP_TOOLS => 0xF97316,
            APP_TERM => 0x22C55E,
            _ => 0x5EE0FF,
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

    fn push_note_char(&mut self, ch: char) {
        let mut tmp = [0u8; 4];
        let enc = ch.encode_utf8(&mut tmp).as_bytes();
        if self.note_len + enc.len() <= self.note_buf.len() {
            self.note_buf[self.note_len..self.note_len + enc.len()].copy_from_slice(enc);
            self.note_len += enc.len();
            self.dirty = true;
        }
    }

    fn pop_note_char(&mut self) {
        while self.note_len > 0 {
            self.note_len -= 1;
            if (self.note_buf[self.note_len] & 0xC0) != 0x80 {
                break;
            }
        }
        self.dirty = true;
    }

    fn reload_dir(&mut self, cluster: u32, label: &str) {
        let Some(fs) = self.active_fs() else { return };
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

    fn reset_kbg(&mut self) {
        self.kbg_px = 22;
        self.kbg_py = 180;
        self.kbg_pw = 16;
        self.kbg_ph = 18;
        self.kbg_vy = 0;
        self.kbg_grounded = false;
        self.kbg_collected = [false; MAX_ENTITIES];
        self.kbg_score = 0;
        self.kbg_state = 0;
        self.kbg_tick = TICKS.load(Ordering::Relaxed);
        for i in 0..self.kbg_game.count {
            let e = self.kbg_game.entities[i];
            if e.kind == KIND_PLAYER {
                self.kbg_px = e.x as i32;
                self.kbg_py = e.y as i32;
                self.kbg_pw = e.w.max(8) as i32;
                self.kbg_ph = e.h.max(8) as i32;
                break;
            }
        }
    }

    fn step_kbg(&mut self) {
        if self.kbg_state != 0 {
            return;
        }
        // Platformer gravity
        if self.kbg_game.mode == 1 {
            self.kbg_vy = (self.kbg_vy + 1).min(8);
            self.kbg_py += self.kbg_vy;
            self.kbg_grounded = false;
            for i in 0..self.kbg_game.count {
                let e = self.kbg_game.entities[i];
                if e.kind != KIND_SOLID {
                    continue;
                }
                if rects_overlap(self.kbg_px, self.kbg_py, self.kbg_pw, self.kbg_ph, e.x as i32, e.y as i32, e.w as i32, e.h as i32) {
                    if self.kbg_vy >= 0 && self.kbg_py + self.kbg_ph - self.kbg_vy <= e.y as i32 + 4 {
                        self.kbg_py = e.y as i32 - self.kbg_ph;
                        self.kbg_vy = 0;
                        self.kbg_grounded = true;
                    }
                }
            }
            if self.kbg_py > ARENA_H {
                self.kbg_state = 2;
            }
        }
        self.kbg_px = self.kbg_px.clamp(0, ARENA_W - self.kbg_pw);
        self.kbg_py = self.kbg_py.clamp(0, ARENA_H - self.kbg_ph);

        // Coins, hazards, goal
        for i in 0..self.kbg_game.count {
            let e = self.kbg_game.entities[i];
            if !rects_overlap(self.kbg_px, self.kbg_py, self.kbg_pw, self.kbg_ph, e.x as i32, e.y as i32, e.w as i32, e.h as i32) {
                continue;
            }
            match e.kind {
                KIND_COIN if !self.kbg_collected[i] => {
                    self.kbg_collected[i] = true;
                    self.kbg_score += 100;
                }
                KIND_HAZARD => self.kbg_state = 2,
                KIND_GOAL => self.kbg_state = 1,
                _ => {}
            }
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
        self.ctx_open = false;
        self.dirty = true;
    }

    fn toggle_maximize(&mut self, id: usize) {
        let w = self.canvas.width();
        let h = self.canvas.height();
        let win = &mut self.wins[id];
        if win.maximized {
            win.x = win.rx; win.y = win.ry; win.w = win.rw; win.h = win.rh; win.maximized = false;
        } else {
            win.rx = win.x; win.ry = win.y; win.rw = win.w; win.rh = win.h;
            win.x = 18; win.y = 18; win.w = w.saturating_sub(36); win.h = h.saturating_sub(92);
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
        let dw = 784usize.min(w.saturating_sub(16));
        let dh = 52usize;
        (w.saturating_sub(dw) / 2, h.saturating_sub(dh + 12), dw, dh)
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
            if self.top_window() == Some(APP_NOTES) || self.top_window() == Some(APP_TOOLS) || self.top_window() == Some(APP_TERM) {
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
        if self.wins[APP_PLAY].open && !self.wins[APP_PLAY].minimized && self.top_window() == Some(APP_PLAY) {
            if now.wrapping_sub(self.kbg_tick) >= 4 {
                self.kbg_tick = now;
                self.step_kbg();
                self.dirty = true;
            }
        }
        // KrabTools stopwatch redraw (~50 Hz)
        if self.wins[APP_TOOLS].open && !self.wins[APP_TOOLS].minimized && self.top_window() == Some(APP_TOOLS) && self.tools_tab == 1 && self.sw_running {
            if now.wrapping_sub(self.tools_sw_tick) >= 2 {
                self.tools_sw_tick = now;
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
            self.ctx_open = false;
            self.dirty = true;
            return;
        }
        let top = self.top_window();
        if let KeyEvent::Char(c) = ev {
            if top == Some(APP_TERM) && (0x20..=0x7E).contains(&c) {
                if self.term_in_len < self.term_in.len() {
                    self.term_in[self.term_in_len] = c;
                    self.term_in_len += 1;
                    self.term_hist_sel = 0;
                    self.dirty = true;
                }
                return;
            }
            if top == Some(APP_TOOLS) && (2..=6).contains(&self.tools_tab) && (0x20..=0x7E).contains(&c) {
                if self.tools_input_len < self.tools_input.len() {
                    self.tools_input[self.tools_input_len] = c;
                    self.tools_input_len += 1;
                    self.dirty = true;
                }
                return;
            }
            if top == Some(APP_NOTES) && (0x20..=0x7E).contains(&c) {
                let ch = if self.cfg.lang == Language::Ru { map_ru(c) } else { c as char };
                self.push_note_char(ch);
                return;
            }
            if top == Some(APP_SNAKE) {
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
            if top == Some(APP_PLAY) {
                match c {
                    b'a' | b'A' => self.kbg_px -= 8,
                    b'd' | b'D' => self.kbg_px += 8,
                    b'w' | b'W' | b' ' => {
                        if self.kbg_game.mode == 1 {
                            if self.kbg_grounded { self.kbg_vy = -10; self.kbg_grounded = false; }
                        } else {
                            self.kbg_py -= 8;
                        }
                    }
                    b's' | b'S' if self.kbg_game.mode == 0 => self.kbg_py += 8,
                    b'r' | b'R' => self.reset_kbg(),
                    _ => {}
                }
                self.dirty = true;
                return;
            }
            if (b'1'..=b'9').contains(&c) {
                self.focus_window((c - b'1') as usize);
            }
            return;
        }
        match ev {
            KeyEvent::Backspace if top == Some(APP_NOTES) => self.pop_note_char(),
            KeyEvent::Enter if top == Some(APP_NOTES) => self.push_note_char('\n'),
            KeyEvent::Up if top == Some(APP_SNAKE) && self.snake_dir.1 == 0 => self.snake_dir = (0, -1),
            KeyEvent::Down if top == Some(APP_SNAKE) && self.snake_dir.1 == 0 => self.snake_dir = (0, 1),
            KeyEvent::Left if top == Some(APP_SNAKE) && self.snake_dir.0 == 0 => self.snake_dir = (-1, 0),
            KeyEvent::Right if top == Some(APP_SNAKE) && self.snake_dir.0 == 0 => self.snake_dir = (1, 0),
            KeyEvent::Left if top == Some(APP_PLAY) => { self.kbg_px -= 8; self.dirty = true; }
            KeyEvent::Right if top == Some(APP_PLAY) => { self.kbg_px += 8; self.dirty = true; }
            KeyEvent::Up if top == Some(APP_PLAY) => {
                if self.kbg_game.mode == 1 {
                    if self.kbg_grounded { self.kbg_vy = -10; self.kbg_grounded = false; }
                } else { self.kbg_py -= 8; }
                self.dirty = true;
            }
            KeyEvent::Down if top == Some(APP_PLAY) && self.kbg_game.mode == 0 => { self.kbg_py += 8; self.dirty = true; }
            KeyEvent::Backspace if top == Some(APP_TOOLS) => {
                if self.tools_input_len > 0 && (2..=6).contains(&self.tools_tab) {
                    self.tools_input_len -= 1;
                    self.dirty = true;
                }
            }
            KeyEvent::Enter if top == Some(APP_TOOLS) => {
                match self.tools_tab {
                    2 => self.tools_text_action(4),
                    3 => self.tools_b64(true),
                    _ => {}
                }
            }
            KeyEvent::Backspace if top == Some(APP_TERM) => {
                if self.term_in_len > 0 {
                    self.term_in_len -= 1;
                    self.term_hist_sel = 0;
                    self.dirty = true;
                }
            }
            KeyEvent::Enter if top == Some(APP_TERM) => self.term_exec(),
            KeyEvent::Up if top == Some(APP_TERM) => self.term_hist_nav(true),
            KeyEvent::Down if top == Some(APP_TERM) => self.term_hist_nav(false),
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

    fn paint_at(&mut self, rx: i32, ry: i32) {
        let cx = rx - 20;
        let cy = ry - 48;
        if cx < 0 || cy < 0 { return; }
        let px = cx as usize / 2;
        let py = cy as usize / 2;
        let col = PAINT_PALETTE[self.paint_color_idx];
        let b = self.paint_brush;
        unsafe {
            let buf = core::ptr::addr_of_mut!(PAINT_BUF) as *mut u32;
            for dy in 0..b {
                for dx in 0..b {
                    let nx = px + dx;
                    let ny = py + dy;
                    if nx < PAINT_W && ny < PAINT_H {
                        *buf.add(ny * PAINT_W + nx) = col;
                    }
                }
            }
        }
        self.dirty = true;
    }

    fn handle_mouse(&mut self) {
        let ms = mouse::state();
        let down = ms.left && !self.prev_left;
        let rdown = ms.right && !self.prev_right;
        let up = !ms.left && self.prev_left;
        self.prev_left = ms.left;
        self.prev_right = ms.right;

        if up {
            self.dragging = None;
        }
        // Dragging window title bar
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
        // Continuous painting while holding LMB inside Paint canvas
        if ms.left && !self.start_open && !self.ctx_open && self.top_window() == Some(APP_PAINT) {
            let win = self.wins[APP_PAINT];
            let rx = ms.x - win.x;
            let ry = ms.y - (win.y + 34);
            if rx >= 20 && rx < 20 + (PAINT_W * 2) as i32 && ry >= 48 && ry < 48 + (PAINT_H * 2) as i32 {
                self.paint_at(rx, ry);
            }
        }

        // Right-click (ПКМ) opens desktop context menu
        if rdown {
            let w = self.canvas.width() as i32;
            let h = self.canvas.height() as i32;
            self.ctx_x = ms.x.clamp(8, (w - 208).max(8));
            self.ctx_y = ms.y.clamp(8, (h - 292).max(8));
            self.ctx_open = true;
            self.start_open = false;
            self.dirty = true;
            return;
        }

        if !down {
            return;
        }

        let x = ms.x;
        let y = ms.y;

        // 0. Context menu click
        if self.ctx_open {
            let mw = 200i32;
            let mh = 10 * 26 + 16;
            if x >= self.ctx_x && x < self.ctx_x + mw && y >= self.ctx_y && y < self.ctx_y + mh {
                let idx = ((y - self.ctx_y - 8) / 26).clamp(0, 9) as usize;
                self.ctx_open = false;
                match idx {
                    0 => { self.set_note_target(self.note_dir_cluster, "NEW.TXT"); self.set_note_text(""); self.focus_window(APP_NOTES); }
                    1 => self.focus_window(APP_FILES),
                    2 => self.focus_window(APP_TERM),
                    3 => self.focus_window(APP_CALC),
                    4 => self.focus_window(APP_PAINT),
                    5 => self.focus_window(APP_VOLT),
                    6 => self.focus_window(APP_TOOLS),
                    7 => { self.cfg.theme = self.cfg.theme.next(); self.rebuild_wallpaper(); }
                    8 => self.cfg.lang = self.cfg.lang.toggle(),
                    _ => self.focus_window(APP_SETTINGS),
                }
                self.dirty = true;
                return;
            }
            self.ctx_open = false;
            self.dirty = true;
        }

        let (dx, dy, dw, dh) = self.dock_rect();

        // 1. Floating Dock clicks
        if x >= dx as i32 && x <= (dx + dw) as i32 && y >= dy as i32 && y <= (dy + dh) as i32 {
            if x <= (dx + 56) as i32 {
                self.start_open = !self.start_open;
                self.dirty = true;
                return;
            }
            let mut ix = dx as i32 + 64;
            for id in 0..NUM_APPS {
                if x >= ix && x <= ix + 38 {
                    if self.top_window() == Some(id) {
                        self.wins[id].minimized = true;
                    } else {
                        self.focus_window(id);
                    }
                    self.start_open = false;
                    self.dirty = true;
                    return;
                }
                ix += 42;
            }
            let lang_x = (dx + dw - 182) as i32;
            if x >= lang_x && x <= lang_x + 38 {
                self.cfg.lang = self.cfg.lang.toggle();
                self.dirty = true;
                return;
            }
            self.start_open = false;
            self.dirty = true;
            return;
        }

        // 2. Start Menu (3x4 grid)
        if self.start_open {
            let mw = 420usize;
            let mh = 440usize;
            let mx = self.canvas.width().saturating_sub(mw) / 2;
            let my = dy.saturating_sub(mh + 12);
            if x >= mx as i32 && x < (mx + mw) as i32 && y >= my as i32 && y < (my + mh) as i32 {
                let rx = x - mx as i32;
                let ry = y - my as i32;
                if ry >= 58 && ry <= 370 {
                    let col = ((rx - 22) / 128).clamp(0, 2) as usize;
                    let row = ((ry - 58) / 80).clamp(0, 3) as usize;
                    let id = row * 3 + col;
                    if id < NUM_APPS {
                        self.focus_window(id);
                    }
                    self.start_open = false;
                    return;
                }
                if ry >= 390 && ry <= 420 {
                    if rx >= 236 && rx <= 316 { arch::reboot(); }
                    if rx >= 324 && rx <= 400 { arch::halt_forever(); }
                }
                return;
            }
            self.start_open = false;
            self.dirty = true;
        }

        // 3. Windows hit-test
        for &id in self.z_order.iter().rev() {
            let win = self.wins[id];
            if !win.open || win.minimized { continue; }
            if x >= win.x && x < win.x + win.w as i32 && y >= win.y && y < win.y + win.h as i32 {
                self.focus_window(id);
                let right = win.x + win.w as i32;
                if y <= win.y + 30 {
                    if x >= right - 30 { self.wins[id].open = false; self.dirty = true; return; }
                    if x >= right - 54 { self.toggle_maximize(id); return; }
                    if x >= right - 78 { self.wins[id].minimized = true; self.dirty = true; return; }
                    if !self.wins[id].maximized { self.dragging = Some((id, x - win.x, y - win.y)); }
                    return;
                }
                self.handle_window_click(id, x - win.x, y - (win.y + 34));
                return;
            }
        }

        // 4. Desktop icons (left column; 8th slot is KrabTools)
        if x >= 16 && x <= 96 {
            for slot in 0..8usize {
                let id = if slot == 7 { APP_TOOLS } else { slot };
                let iy = 20 + slot as i32 * 82;
                if y >= iy && y <= iy + 68 {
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
                    if rx >= 12 && rx <= 64 { self.active_part = 0; self.reload_dir(2, "ESP:/"); return; }
                    if rx >= 70 && rx <= 128 && self.fat32_data.is_some() { self.active_part = 1; self.reload_dir(2, "DATA:/"); return; }
                    if rx >= 136 && rx <= 204 { self.reload_dir(self.cur_dir_cluster, "CUR"); return; }
                    if rx >= 212 && rx <= 306 {
                        self.set_note_target(self.cur_dir_cluster, "NEW.TXT");
                        self.set_note_text("");
                        self.focus_window(APP_NOTES);
                        return;
                    }
                }
                if ry >= 48 && self.active_fs().is_some() {
                    let idx = ((ry - 48) / 24) as usize;
                    if idx < self.dir_count {
                        let e = self.dir_entries[idx];
                        let mut nbuf = [0u8; 16];
                        let nl = e.name_len.min(16);
                        nbuf[..nl].copy_from_slice(&e.name[..nl]);
                        let ns = core::str::from_utf8(&nbuf[..nl]).unwrap_or("/");
                        if e.is_dir {
                            self.reload_dir(e.first_cluster, ns);
                        } else if ns.ends_with(".KBG") {
                            let mut kbuf = [0u8; 1024];
                            if let (Some(fs), Some(ref mut disk)) = (self.active_fs(), &mut self.ahci) {
                                if let Ok(n) = fs.read_file(disk, &e, &mut kbuf) {
                                    if let Ok(g) = KbgGame::parse(&kbuf[..n]) {
                                        self.kbg_game = g;
                                        self.reset_kbg();
                                        self.focus_window(APP_PLAY);
                                    }
                                }
                            }
                        } else if ns.ends_with(".ELF") {
                            let ebuf = crate::linux::file_buf_mut();
                            let read_n = if let (Some(fs), Some(ref mut disk)) = (self.active_fs(), &mut self.ahci) {
                                fs.read_file(disk, &e, ebuf).ok()
                            } else {
                                None
                            };
                            if let Some(n) = read_n {
                                let slice = &crate::linux::file_buf_mut()[..n];
                                self.exec_linux_bytes(slice, ns);
                                self.focus_window(APP_TERM);
                            }
                        } else if let (Some(fs), Some(ref mut disk)) = (self.active_fs(), &mut self.ahci) {
                            if let Ok(n) = fs.read_file(disk, &e, &mut self.note_buf) {
                                self.note_len = n;
                                self.set_note_target(self.cur_dir_cluster, ns);
                                self.note_status = "Opened";
                                self.focus_window(APP_NOTES);
                            }
                        }
                    }
                }
            }
            APP_NOTES => {
                let w = self.wins[APP_NOTES].w as i32;
                if ry >= 8 && ry <= 36 {
                    if rx >= w - 130 && rx <= w - 16 { self.save_note_to_disk(); return; }
                    if rx >= w - 216 && rx <= w - 138 { self.note_len = 0; self.dirty = true; return; }
                    if rx >= 14 && rx <= 96 { self.set_note_target(self.note_dir_cluster, "NOTES.TXT"); self.dirty = true; return; }
                    if rx >= 102 && rx <= 176 { self.set_note_target(self.note_dir_cluster, "NEW.TXT"); self.dirty = true; return; }
                }
            }
            APP_SETTINGS => {
                if ry >= 34 && ry <= 68 {
                    if rx >= 20 && rx <= 140 { self.cfg.lang = Language::En; self.dirty = true; return; }
                    if rx >= 152 && rx <= 272 { self.cfg.lang = Language::Ru; self.dirty = true; return; }
                }
                if ry >= 104 && ry <= 148 {
                    for (i, t) in AccentTheme::ALL.iter().enumerate() {
                        let sx = 20 + i as i32 * 106;
                        if rx >= sx && rx <= sx + 98 {
                            self.cfg.theme = *t;
                            self.rebuild_wallpaper();
                            self.dirty = true;
                            return;
                        }
                    }
                }
                if ry >= 174 && ry <= 210 && rx >= 20 && rx <= 240 { self.save_config_to_disk(); return; }
                if ry >= 262 && ry <= 298 {
                    if rx >= 20 && rx <= 190 { arch::reboot(); }
                    if rx >= 206 && rx <= 376 { arch::halt_forever(); }
                }
            }
            APP_SNAKE => {
                if ry >= 228 && ry <= 258 && rx >= 244 && rx <= 346 { self.reset_snake(); self.dirty = true; }
            }
            APP_CALC => {
                if ry >= 68 && ry <= 264 && rx >= 18 && rx <= 246 {
                    let col = ((rx - 18) / 57).clamp(0, 3) as usize;
                    let row = ((ry - 68) / 49).clamp(0, 3) as usize;
                    const KEYS: [&[u8; 4]; 4] = [b"789/", b"456*", b"123-", b"C0=+"];
                    let k = KEYS[row][col];
                    self.calc_press(k);
                }
            }
            APP_PAINT => {
                if ry >= 8 && ry <= 36 {
                    for i in 0..PAINT_PALETTE.len() {
                        let sx = 16 + i as i32 * 26;
                        if rx >= sx && rx <= sx + 22 { self.paint_color_idx = i; self.dirty = true; return; }
                    }
                    if rx >= 230 && rx <= 262 { self.paint_brush = if self.paint_brush == 2 { 4 } else if self.paint_brush == 4 { 1 } else { 2 }; self.dirty = true; return; }
                    if rx >= 268 && rx <= 332 {
                        unsafe {
                            let p = core::ptr::addr_of_mut!(PAINT_BUF) as *mut u32;
                            for i in 0..(PAINT_W * PAINT_H) { *p.add(i) = 0x090E1C; }
                        }
                        self.dirty = true;
                        return;
                    }
                }
                if rx >= 20 && rx < 20 + (PAINT_W * 2) as i32 && ry >= 48 && ry < 48 + (PAINT_H * 2) as i32 {
                    self.paint_at(rx, ry);
                }
            }
            APP_PLAY => {
                if ry >= 264 && ry <= 294 {
                    if rx >= 292 && rx <= 404 {
                        self.reset_kbg();
                        self.dirty = true;
                    } else if rx >= 196 && rx <= 284 {
                        self.kbg_game = if self.kbg_game.title_str().starts_with("Volt") {
                            KbgGame::demo_platformer()
                        } else {
                            KbgGame::voltgrid_level()
                        };
                        self.reset_kbg();
                        self.dirty = true;
                    }
                }
            }
            APP_VOLT => {
                if rx >= 62 && rx < 62 + 3 * 80 && ry >= 26 && ry < 26 + 3 * 80 {
                    let col = ((rx - 62) / 80).clamp(0, 2) as usize;
                    let row = ((ry - 26) / 80).clamp(0, 2) as usize;
                    self.vg_puzzle.rotate(row * 3 + col);
                    self.dirty = true;
                    return;
                }
                if ry >= 286 && ry <= 316 {
                    if rx >= 20 && rx <= 146 {
                        self.vg_puzzle.load_level(self.vg_puzzle.level + 1, arch::read_tsc() | 1);
                        self.dirty = true;
                    } else if rx >= 158 && rx <= 336 {
                        self.kbg_game = KbgGame::voltgrid_level();
                        self.reset_kbg();
                        self.focus_window(APP_PLAY);
                    }
                }
            }
            APP_TOOLS => {
                let lx = rx - 4;
                // 3x3 tool tabs
                if ry >= 4 && ry < 4 + 3 * 26 && lx >= 8 && lx < 8 + 3 * 160 {
                    let col = ((lx - 8) / 160).clamp(0, 2) as usize;
                    let row = ((ry - 4) / 26).clamp(0, 2) as usize;
                    let idx = row * 3 + col;
                    if idx < TOOLS_COUNT {
                        self.tools_tab = idx;
                        self.tools_output_len = 0;
                        self.tools_status = "";
                        self.dirty = true;
                    }
                    return;
                }
                // Calendar prev / next month
                if self.tools_tab == 0 && ry >= 88 && ry < 114 {
                    if lx >= 8 && lx < 44 { self.tools_cal_shift(-1); return; }
                    if lx >= 448 && lx < 484 { self.tools_cal_shift(1); return; }
                }
                // Stopwatch Start/Stop + Reset
                if self.tools_tab == 1 && ry >= 200 && ry < 232 {
                    if lx >= 8 && lx < 128 {
                        let now = TICKS.load(Ordering::Relaxed);
                        if self.sw_running {
                            self.sw_elapsed = self.sw_elapsed.wrapping_add(now.wrapping_sub(self.sw_start));
                            self.sw_running = false;
                        } else {
                            self.sw_start = now;
                            self.sw_running = true;
                            self.tools_sw_tick = now;
                        }
                        self.dirty = true;
                        return;
                    }
                    if lx >= 136 && lx < 240 {
                        self.sw_running = false;
                        self.sw_elapsed = 0;
                        self.dirty = true;
                        return;
                    }
                }
                // Per-tab action buttons (row at y=124..152)
                let n_buttons = match self.tools_tab { 2 => 5, 3 => 2, 7 => 4, 8 => 3, _ => 0 };
                if n_buttons > 0 && ry >= 124 && ry < 152 && lx >= 8 && lx < 488 {
                    let stride = (480 / n_buttons) as i32;
                    let i = ((lx - 8) / stride) as usize;
                    if i < n_buttons && (lx - 8) % stride < stride - 4 {
                        match self.tools_tab {
                            2 => self.tools_text_action(i),
                            3 => self.tools_b64(i == 0),
                            7 => self.tools_roll(i),
                            _ => self.tools_password(i),
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn calc_press(&mut self, k: u8) {
        match k {
            b'0'..=b'9' => {
                let d = (k - b'0') as i64;
                if self.calc_fresh { self.calc_cur = d; self.calc_fresh = false; }
                else { self.calc_cur = self.calc_cur.saturating_mul(10).saturating_add(d); }
            }
            b'C' => { self.calc_acc = 0; self.calc_cur = 0; self.calc_op = 0; self.calc_fresh = true; }
            b'+' | b'-' | b'*' | b'/' => { self.calc_eval(); self.calc_op = k; self.calc_acc = self.calc_cur; self.calc_fresh = true; }
            b'=' => { self.calc_eval(); self.calc_op = 0; self.calc_fresh = true; }
            _ => {}
        }
        self.dirty = true;
    }

    fn calc_eval(&mut self) {
        self.calc_cur = match self.calc_op {
            b'+' => self.calc_acc.saturating_add(self.calc_cur),
            b'-' => self.calc_acc.saturating_sub(self.calc_cur),
            b'*' => self.calc_acc.saturating_mul(self.calc_cur),
            b'/' if self.calc_cur != 0 => self.calc_acc / self.calc_cur,
            _ => self.calc_cur,
        };
    }

    fn save_note_to_disk(&mut self) {
        let Some(fs) = self.fat32_esp else { self.note_status = "No FAT32"; return; };
        let Some(ref mut disk) = self.ahci else { self.note_status = "No AHCI"; return; };
        let mut nbuf = [0u8; 16];
        let nl = self.note_name_len.min(16);
        nbuf[..nl].copy_from_slice(&self.note_name[..nl]);
        let name = core::str::from_utf8(&nbuf[..nl]).unwrap_or("NOTES.TXT");
        match fs.write_file(disk, self.note_dir_cluster, name, &self.note_buf[..self.note_len]) {
            Ok(()) => {
                self.note_status = if self.cfg.lang == Language::Ru { "✓ Сохранено (AHCI)!" } else { "✓ Saved via AHCI!" };
                if self.active_part == 0 && self.cur_dir_cluster == self.note_dir_cluster {
                    let _ = fs.list_dir(disk, self.cur_dir_cluster, &mut self.dir_entries).map(|n| self.dir_count = n);
                }
            }
            Err(e) => self.note_status = e,
        }
        self.dirty = true;
    }

    fn save_config_to_disk(&mut self) {
        let Some(fs) = self.fat32_esp else { self.settings_status = "No FAT32"; return; };
        let Some(ref mut disk) = self.ahci else { self.settings_status = "No AHCI"; return; };
        let mut buf = [0u8; 512];
        let len = self.cfg.serialize(&mut buf);
        // Config lives in C:\System\OS.CFG (fallback: legacy \OS)
        let sys_dir = match fs.find_entry(disk, fs.root_cluster, "SYSTEM") {
            Ok(Some(dir)) => Some(dir.first_cluster),
            _ => match fs.find_entry(disk, fs.root_cluster, "OS") {
                Ok(Some(dir)) => Some(dir.first_cluster),
                _ => None,
            },
        };
        match sys_dir {
            Some(c) => match fs.write_file(disk, c, "OS.CFG", &buf[..len]) {
                Ok(()) => self.settings_status = if self.cfg.lang == Language::Ru { "✓ Сохранено в System/OS.CFG" } else { "✓ Saved System/OS.CFG" },
                Err(e) => self.settings_status = e,
            },
            None => self.settings_status = "\\SYSTEM missing",
        }
        self.dirty = true;
    }

    fn render(&mut self) {
        let w = self.canvas.width();
        let h = self.canvas.height();
        let accent = self.cfg.theme.rgb();
        let ms = mouse::state();

        if self.wall_cached {
            if let Some(bb) = self.canvas.backbuf {
                let wp = unsafe { core::ptr::addr_of!(WALLBUF.0) as *const u32 };
                unsafe { core::ptr::copy_nonoverlapping(wp, bb, w.min(MAX_BB_W) * h.min(MAX_BB_H)) };
            } else {
                self.canvas.draw_aurora_wallpaper(self.cfg.theme);
            }
        }

        self.canvas.draw_crab_logo(w.saturating_sub(112), 26, 5, 0xFFFFFF);
        self.canvas.draw_str(w.saturating_sub(124), 76, "KrabOS 0.6", 0xCBD5E1, None, 1, 1);

        // Left column desktop icons (8 slots; all apps in Dock & Start Menu)
        for slot in 0..8usize {
            let id = if slot == 7 { APP_TOOLS } else { slot };
            let iy = 20 + slot * 82;
            let hover = ms.x >= 16 && ms.x <= 96 && ms.y >= iy as i32 && ms.y <= (iy + 68) as i32;
            self.draw_desktop_icon(20, iy, id, hover);
        }

        let top = self.top_window();
        let order = self.z_order;
        for id in order {
            if self.wins[id].open && !self.wins[id].minimized {
                self.draw_window(id, top == Some(id), accent);
            }
        }

        let (dx, dy, dw, dh) = self.dock_rect();
        if self.start_open {
            self.draw_start_menu(dy, accent);
        }

        // Floating Centered Glass Dock
        self.canvas.draw_glass_panel(dx, dy, dw, dh, 18, 0x0B1224, 180, 0xFFFFFF, 58, true);
        self.canvas.fill_rounded_rect_alpha(dx + 8, dy + 8, 42, 36, 12, accent, if self.start_open { 220 } else { 42 });
        self.canvas.draw_crab_logo(dx + 16, dy + 17, 2, if self.start_open { 0x090D16 } else { accent });

        let mut ix = dx + 64;
        for id in 0..NUM_APPS {
            let is_open = self.wins[id].open;
            let is_top = top == Some(id);
            let hover = ms.x >= ix as i32 && ms.x <= (ix + 38) as i32 && ms.y >= dy as i32 && ms.y <= (dy + dh) as i32;
            if is_top || hover {
                self.canvas.fill_rounded_rect_alpha(ix, dy + 7, 38, 36, 11, 0xFFFFFF, if is_top { 40 } else { 22 });
            }
            self.draw_mini_icon(ix + 9, dy + 15, id, self.app_color(id));
            if is_open {
                let ind_w = if is_top { 16 } else { 6 };
                self.canvas.fill_rounded_rect(ix + (38 - ind_w) / 2, dy + dh - 7, ind_w, 3, 2, if is_top { accent } else { 0x94A3B8 });
            }
            ix += 42;
        }

        self.canvas.fill_rect_alpha(dx + dw - 214, dy + 12, 1, dh - 24, 0xFFFFFF, 40);
        self.canvas.fill_circle(dx + dw - 198, dy + 20, 4, if self.fat32_esp.is_some() { C_OK } else { C_ERR });
        self.canvas.fill_circle(dx + dw - 198, dy + 33, 4, if ms.present { accent } else { C_WARN });

        let lang_x = dx + dw - 182;
        self.canvas.fill_rounded_rect_alpha(lang_x, dy + 14, 38, 24, 8, 0xFFFFFF, 26);
        self.canvas.draw_str_bold(lang_x + 11, dy + 22, if self.cfg.lang == Language::Ru { "RU" } else { "EN" }, 0xFFFFFF, 1, 1);

        let dt = rtc::read_datetime();
        let mut tbuf = [0u8; 16];
        let mut tw = BufWriter::new(&mut tbuf);
        if dt.hour < 10 { tw.byte(b'0'); } tw.u32(dt.hour as u32); tw.byte(b':');
        if dt.min < 10 { tw.byte(b'0'); } tw.u32(dt.min as u32); tw.byte(b':');
        if dt.sec < 10 { tw.byte(b'0'); } tw.u32(dt.sec as u32);
        let time_s = core::str::from_utf8(&tw.buf[..tw.pos]).unwrap_or("00:00");

        let mut dbuf = [0u8; 24];
        let mut dwb = BufWriter::new(&mut dbuf);
        if dt.day < 10 { dwb.byte(b'0'); } dwb.u32(dt.day as u32); dwb.byte(b'.');
        if dt.month < 10 { dwb.byte(b'0'); } dwb.u32(dt.month as u32); dwb.byte(b'.');
        dwb.u32(dt.year as u32);
        let wd = common::toolkit::weekday(dt.year as i32, dt.month, dt.day);
        dwb.byte(b' ');
        dwb.str(if self.cfg.lang == Language::Ru {
            common::toolkit::weekday_name_ru(wd)
        } else {
            common::toolkit::weekday_name_en(wd)
        });
        let date_s = core::str::from_utf8(&dwb.buf[..dwb.pos]).unwrap_or("01.01.2026");

        self.canvas.draw_str_bold(dx + dw - 128, dy + 13, time_s, 0xFFFFFF, 1, 1);
        self.canvas.draw_str(dx + dw - 128, dy + 29, date_s, C_MUTED, None, 1, 1);

        // Right-click desktop context menu
        if self.ctx_open {
            self.draw_context_menu(accent, ms.x, ms.y);
        }

        self.canvas.draw_cursor(ms.x as usize, ms.y as usize, accent);
        self.canvas.present();
    }

    fn draw_context_menu(&mut self, accent: u32, mx: i32, my: i32) {
        let x = self.ctx_x as usize;
        let y = self.ctx_y as usize;
        let items: [&str; 10] = if self.cfg.lang == Language::Ru {
            ["Новая заметка", "Открыть Файлы", "Терминал KrabShell", "Калькулятор", "Рисовалка", "VoltGrid (Игра)", "KrabTools", "Сменить тему", "Язык: RU ↔ EN", "Настройки"]
        } else {
            ["New Note", "Open Files", "KrabShell Terminal", "Calculator", "Paint", "VoltGrid (Game)", "KrabTools", "Next Theme", "Language: EN ↔ RU", "Settings"]
        };
        self.canvas.draw_glass_panel(x, y, 200, 10 * 26 + 16, 12, 0x0B1224, 224, 0xFFFFFF, 64, true);
        for (i, lbl) in items.iter().enumerate() {
            let iy = y + 8 + i * 26;
            if mx >= x as i32 && mx < (x + 200) as i32 && my >= iy as i32 && my < (iy + 24) as i32 {
                self.canvas.fill_rounded_rect_alpha(x + 6, iy, 188, 24, 6, accent, 85);
            }
            self.canvas.draw_str(x + 16, iy + 8, lbl, 0xFFFFFF, None, 1, 1);
        }
    }

    fn draw_start_menu(&mut self, dock_y: usize, accent: u32) {
        let mw = 420usize;
        let mh = 440usize;
        let mx = self.canvas.width().saturating_sub(mw) / 2;
        let my = dock_y.saturating_sub(mh + 12);

        self.canvas.draw_glass_panel(mx, my, mw, mh, 18, 0x0B1224, 214, 0xFFFFFF, 64, true);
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
            let ty = my + 58 + row * 80;
            let c = self.app_color(id);
            self.canvas.fill_rounded_rect_alpha(tx, ty, 118, 70, 12, 0xFFFFFF, 18);
            self.canvas.stroke_rounded_rect_alpha(tx, ty, 118, 70, 12, 0xFFFFFF, 32);
            self.canvas.fill_rounded_rect_alpha(tx + 41, ty + 9, 36, 32, 10, c, 55);
            self.draw_mini_icon(tx + 49, ty + 16, id, c);
            let lbl = self.app_short(id);
            let lx = tx + 118usize.saturating_sub(Canvas::text_width(lbl, 1)) / 2;
            self.canvas.draw_str(lx, ty + 50, lbl, C_TEXT, None, 1, 1);
        }

        self.canvas.fill_rect_alpha(mx + 22, my + 378, mw - 44, 1, 0xFFFFFF, 32);
        self.canvas.fill_circle(mx + 38, my + 408, 12, accent);
        self.canvas.draw_str_bold(mx + 58, my + 404, self.cfg.username(), 0xFFFFFF, 1, 1);
        self.canvas.fill_rounded_rect_alpha(mx + 236, my + 392, 80, 30, 10, C_WARN, 42);
        self.canvas.draw_str(mx + 250, my + 403, self.t("Reboot", "Рестарт"), C_WARN, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(mx + 324, my + 392, 76, 30, 10, C_ERR, 42);
        self.canvas.draw_str(mx + 344, my + 403, self.t("Off", "Выкл"), C_ERR, None, 1, 1);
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
            APP_SNAKE => {
                self.canvas.fill_rounded_rect(x, y + 10, 14, 5, 2, C_OK);
                self.canvas.fill_rounded_rect(x + 10, y + 4, 5, 11, 2, C_OK);
                self.canvas.fill_circle(x + 17, y + 5, 3, color);
            }
            APP_CALC => {
                self.canvas.fill_rounded_rect(x + 2, y, 16, 18, 4, color);
                self.canvas.fill_rect(x + 5, y + 3, 10, 4, 0x090D16);
                self.canvas.fill_rect(x + 5, y + 10, 3, 3, 0xFFFFFF);
                self.canvas.fill_rect(x + 11, y + 10, 3, 3, 0xFFFFFF);
            }
            APP_PAINT => {
                self.canvas.fill_circle(x + 10, y + 9, 8, color);
                self.canvas.fill_circle(x + 7, y + 7, 2, C_WARN);
                self.canvas.fill_circle(x + 13, y + 8, 2, 0x38BDF8);
                self.canvas.fill_circle(x + 10, y + 13, 2, C_OK);
            }
            APP_PLAY => {
                self.canvas.fill_rounded_rect(x, y + 4, 20, 12, 5, color);
                self.canvas.fill_rect(x + 4, y + 9, 6, 2, 0x090D16);
                self.canvas.fill_rect(x + 6, y + 7, 2, 6, 0x090D16);
                self.canvas.fill_circle(x + 15, y + 10, 2, 0xFFFFFF);
            }
            APP_TOOLS => {
                self.canvas.fill_rounded_rect(x + 5, y + 1, 10, 5, 2, color);
                self.canvas.fill_rounded_rect(x + 1, y + 5, 18, 13, 4, color);
                self.canvas.fill_rect(x + 4, y + 10, 12, 2, 0x0B1224);
                self.canvas.fill_rect(x + 9, y + 8, 2, 6, 0x0B1224);
            }
            APP_TERM => {
                self.canvas.fill_rounded_rect(x, y + 1, 20, 17, 4, 0x0A0F1F);
                self.canvas.stroke_rounded_rect_alpha(x, y + 1, 20, 17, 4, color, 220);
                self.canvas.draw_str(x + 3, y + 5, ">_", color, None, 1, 1);
            }
            _ => {
                self.canvas.fill_rounded_rect(x + 1, y + 1, 18, 16, 4, 0x10141E);
                self.canvas.fill_rect(x + 10, y + 3, 4, 6, 0xFACE54);
                self.canvas.fill_rect(x + 6, y + 8, 9, 3, 0x5EE0FF);
                self.canvas.fill_rect(x + 7, y + 10, 4, 6, 0xFACE54);
            }
        }
    }

    fn draw_desktop_icon(&mut self, x: usize, y: usize, id: usize, hover: bool) {
        let color = self.app_color(id);
        if hover {
            self.canvas.fill_rounded_rect_alpha(x - 6, y - 4, 80, 72, 14, 0xFFFFFF, 28);
            self.canvas.stroke_rounded_rect_alpha(x - 6, y - 4, 80, 72, 14, 0xFFFFFF, 55);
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
        self.canvas.draw_glass_panel(x, y, win.w, win.h, 14, 0x0C1324, if focused { 212 } else { 182 }, if focused { accent } else { 0xFFFFFF }, if focused { 175 } else { 42 }, true);
        self.canvas.fill_rect_alpha(x + 14, y + 32, win.w.saturating_sub(28), 1, 0xFFFFFF, 26);

        self.draw_mini_icon(x + 14, y + 8, id, self.app_color(id));
        self.canvas.draw_str_bold(x + 42, y + 13, self.app_title(id), if focused { 0xFFFFFF } else { C_MUTED }, 1, 1);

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
            APP_CALC => self.draw_app_calc(cx, cy, accent),
            APP_PAINT => self.draw_app_paint(cx, cy, accent),
            APP_PLAY => self.draw_app_play(cx, cy, accent),
            APP_VOLT => self.draw_app_voltgrid(cx, cy),
            APP_TOOLS => self.draw_app_tools(cx, cy, cw, accent),
            APP_TERM => self.draw_app_term(cx, cy, cw, accent),
            _ => {}
        }
    }

    fn draw_app_files(&mut self, x: usize, y: usize, w: usize, accent: u32) {
        let esp_sel = self.active_part == 0;
        self.canvas.fill_rounded_rect_alpha(x + 12, y + 8, 52, 26, 8, if esp_sel { accent } else { 0xFFFFFF }, if esp_sel { 180 } else { 22 });
        self.canvas.draw_str_bold(x + 24, y + 17, "ESP", if esp_sel { 0x090D16 } else { 0xFFFFFF }, 1, 1);
        let data_ok = self.fat32_data.is_some();
        self.canvas.fill_rounded_rect_alpha(x + 70, y + 8, 58, 26, 8, if !esp_sel { C_OK } else { 0xFFFFFF }, if data_ok { if !esp_sel { 180 } else { 22 } } else { 10 });
        self.canvas.draw_str_bold(x + 82, y + 17, "DATA", if data_ok { if !esp_sel { 0x090D16 } else { 0xFFFFFF } } else { 0x64748B }, 1, 1);

        self.canvas.fill_rounded_rect_alpha(x + 136, y + 8, 68, 26, 8, 0xFFFFFF, 22);
        self.canvas.draw_str(x + 146, y + 17, self.t("Sync", "Обнов."), 0xFFFFFF, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 212, y + 8, 94, 26, 8, accent, 180);
        self.canvas.draw_str_bold(x + 222, y + 17, self.t("+ Note", "+ Зам."), 0x090D16, 1, 1);

        let dir_lbl = core::str::from_utf8(&self.cur_dir_label[..self.cur_dir_label_len]).unwrap_or("/");
        self.canvas.draw_str_bold(x + 314, y + 17, dir_lbl, C_WARN, 1, 1);

        if self.active_fs().is_none() {
            self.canvas.draw_str(x + 16, y + 66, self.t("No FAT32 disk.", "Нет диска FAT32."), C_ERR, None, 1, 1);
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
            let is_kbg = e.name_str().ends_with(".KBG");
            let is_elf = e.name_str().ends_with(".ELF");
            let mut rw = BufWriter::new(&mut rbuf);
            rw.str(if e.is_dir { "▸ " } else if is_kbg { "* " } else if is_elf { "> " } else { "• " });
            rw.str(e.name_str());
            self.canvas.draw_str(x + 20, ry + 7, core::str::from_utf8(&rw.buf[..rw.pos]).unwrap_or(""), if e.is_dir { 0x38BDF8 } else if is_kbg { 0x2DD4BF } else if is_elf { 0xA78BFA } else { C_TEXT }, None, 1, 1);
            if !e.is_dir {
                let mut sb = [0u8; 16];
                let mut sw = BufWriter::new(&mut sb);
                sw.u32(e.size); sw.str(" B");
                self.canvas.draw_str(x + w - 92, ry + 7, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);
            }
        }
        self.canvas.draw_str(x + 14, y + 292, self.files_status, C_OK, None, 1, 1);
    }

    fn draw_app_notes(&mut self, x: usize, y: usize, w: usize, accent: u32) {
        self.canvas.fill_rounded_rect_alpha(x + 14, y + 8, 82, 26, 8, 0xFFFFFF, 22);
        self.canvas.draw_str(x + 20, y + 17, "NOTES.TXT", C_WARN, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 102, y + 8, 74, 26, 8, 0xFFFFFF, 22);
        self.canvas.draw_str(x + 112, y + 17, "NEW.TXT", C_TEXT, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + w - 216, y + 8, 78, 26, 8, C_ERR, 45);
        self.canvas.draw_str(x + w - 204, y + 17, self.t("Clear", "Очист."), C_ERR, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + w - 130, y + 8, 114, 26, 8, accent, 210);
        self.canvas.draw_str_bold(x + w - 116, y + 17, self.t("Save", "Сохранить"), 0x090D16, 1, 1);

        self.canvas.fill_rounded_rect_alpha(x + 12, y + 44, w - 24, 268, 12, 0x050814, 178);
        self.canvas.stroke_rounded_rect_alpha(x + 12, y + 44, w - 24, 268, 12, 0xFFFFFF, 32);

        let text = core::str::from_utf8(&self.note_buf[..self.note_len]).unwrap_or("");
        let mut col = 0usize;
        let mut row = 0usize;
        let max_cols = ((w.saturating_sub(44)) / GLYPH_W).max(20);
        let max_rows = 18usize;
        let mut total_lines = 1usize;
        let mut total_chars = 0usize;
        for ch in text.chars() {
            total_chars += 1;
            if ch == '\n' { total_lines += 1; col = 0; row += 1; continue; }
            if col >= max_cols { col = 0; row += 1; }
            if row < max_rows {
                self.canvas.draw_char_utf8(x + 22 + col * GLYPH_W, y + 56 + row * 14, ch, C_TEXT, None, 1, 1);
            }
            col += 1;
        }
        if self.cursor_on && row < max_rows {
            self.canvas.fill_rounded_rect(x + 22 + col * GLYPH_W, y + 55 + row * 14, 2, 11, 1, accent);
        }

        let name = core::str::from_utf8(&self.note_name[..self.note_name_len]).unwrap_or("NOTES.TXT");
        let mut sb = [0u8; 64];
        let mut sw = BufWriter::new(&mut sb);
        sw.str(name); sw.str("  •  L:"); sw.u32(total_lines as u32); sw.str(" C:"); sw.u32(total_chars as u32);
        sw.str("  •  "); sw.str(self.note_status);
        self.canvas.draw_str(x + 14, y + 324, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), C_OK, None, 1, 1);
    }

    fn draw_app_calc(&mut self, x: usize, y: usize, accent: u32) {
        self.canvas.fill_rounded_rect_alpha(x + 14, y + 10, 232, 46, 12, 0x050814, 195);
        self.canvas.stroke_rounded_rect_alpha(x + 14, y + 10, 232, 46, 12, accent, 120);
        let mut db = [0u8; 32];
        let mut dw = BufWriter::new(&mut db);
        if self.calc_cur < 0 { dw.byte(b'-'); dw.u64((-self.calc_cur) as u64); } else { dw.u64(self.calc_cur as u64); }
        let ds = core::str::from_utf8(&dw.buf[..dw.pos]).unwrap_or("0");
        let tx = x + 234usize.saturating_sub(Canvas::text_width(ds, 1));
        self.canvas.draw_str_bold(tx, y + 26, ds, 0xFFFFFF, 1, 2);

        const LABELS: [&[&str; 4]; 4] = [
            &["7", "8", "9", "/"],
            &["4", "5", "6", "*"],
            &["1", "2", "3", "-"],
            &["C", "0", "=", "+"],
        ];
        for r in 0..4 {
            for c in 0..4 {
                let bx = x + 14 + c * 57;
                let by = y + 68 + r * 49;
                let lbl = LABELS[r][c];
                let is_eq = lbl == "=";
                let is_op = matches!(lbl, "/" | "*" | "-" | "+");
                let is_c = lbl == "C";
                let bg = if is_eq { accent } else if is_c { C_ERR } else if is_op { 0x38BDF8 } else { 0xFFFFFF };
                let a = if is_eq { 210 } else if is_c || is_op { 65 } else { 22 };
                self.canvas.fill_rounded_rect_alpha(bx, by, 52, 42, 10, bg, a);
                self.canvas.draw_str_bold(bx + 22, by + 17, lbl, if is_eq { 0x090D16 } else { 0xFFFFFF }, 1, 1);
            }
        }
    }

    fn draw_app_paint(&mut self, x: usize, y: usize, accent: u32) {
        for (i, &c) in PAINT_PALETTE.iter().enumerate() {
            let sx = x + 16 + i * 26;
            self.canvas.fill_rounded_rect(sx, y + 10, 22, 22, 6, c);
            if i == self.paint_color_idx {
                self.canvas.stroke_rounded_rect_alpha(sx, y + 10, 22, 22, 6, accent, 255);
            }
        }
        let mut bb = [0u8; 8];
        let mut bw = BufWriter::new(&mut bb);
        bw.u32(self.paint_brush as u32); bw.str("px");
        self.canvas.fill_rounded_rect_alpha(x + 230, y + 8, 34, 26, 8, 0xFFFFFF, 28);
        self.canvas.draw_str(x + 235, y + 17, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or("2px"), 0xFFFFFF, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 268, y + 8, 62, 26, 8, C_ERR, 55);
        self.canvas.draw_str(x + 279, y + 17, self.t("Clear", "Сброс"), C_ERR, None, 1, 1);

        self.canvas.stroke_rounded_rect_alpha(x + 18, y + 46, PAINT_W * 2 + 4, PAINT_H * 2 + 4, 6, accent, 140);
        unsafe {
            let buf = core::ptr::addr_of!(PAINT_BUF) as *const u32;
            for py in 0..PAINT_H {
                for px in 0..PAINT_W {
                    let col = *buf.add(py * PAINT_W + px);
                    self.canvas.fill_rect(x + 20 + px * 2, y + 48 + py * 2, 2, 2, col);
                }
            }
        }
    }

    fn draw_app_play(&mut self, x: usize, y: usize, accent: u32) {
        let ox = x + 16;
        let oy = y + 12;
        self.canvas.fill_rounded_rect(ox, oy, ARENA_W as usize, ARENA_H as usize, 8, self.kbg_game.bg_rgb);
        self.canvas.stroke_rounded_rect_alpha(ox, oy, ARENA_W as usize, ARENA_H as usize, 8, accent, 160);

        for i in 0..self.kbg_game.count {
            let e = self.kbg_game.entities[i];
            match e.kind {
                KIND_PLAYER => {}
                KIND_COIN if self.kbg_collected[i] => {}
                KIND_COIN => self.canvas.fill_circle(ox + e.x as usize + e.w as usize / 2, oy + e.y as usize + e.h as usize / 2, (e.w / 2).max(4) as usize, e.rgb),
                KIND_SOLID | KIND_GOAL | KIND_HAZARD | KIND_DECOR => {
                    self.canvas.fill_rounded_rect(ox + e.x as usize, oy + e.y as usize, e.w as usize, e.h as usize, 3, e.rgb);
                }
                _ => {}
            }
        }
        // Player
        self.canvas.fill_rounded_rect(ox + self.kbg_px.max(0) as usize, oy + self.kbg_py.max(0) as usize, self.kbg_pw as usize, self.kbg_ph as usize, 4, 0xFF7B47);
        self.canvas.fill_rect(ox + self.kbg_px.max(0) as usize + 3, oy + self.kbg_py.max(0) as usize + 4, 3, 3, 0x090D16);
        self.canvas.fill_rect(ox + self.kbg_px.max(0) as usize + 10, oy + self.kbg_py.max(0) as usize + 4, 3, 3, 0x090D16);

        let mut sb = [0u8; 64];
        let mut sw = BufWriter::new(&mut sb);
        match self.kbg_state {
            1 => sw.str(self.t("YOU WIN! Score: ", "ПОБЕДА! Счёт: ")),
            2 => sw.str(self.t("GAME OVER! Score: ", "ПОРАЖЕНИЕ! Счёт: ")),
            _ => sw.str(self.t("Score: ", "Счёт: ")),
        }
        sw.u32(self.kbg_score);
        sw.str("  •  WASD/Space");
        self.canvas.draw_str_bold(ox, y + 266, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), if self.kbg_state == 1 { C_OK } else if self.kbg_state == 2 { C_ERR } else { accent }, 1, 1);

        self.canvas.draw_str(ox, y + 286, self.kbg_game.title_str(), C_MUTED, None, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 196, y + 264, 88, 28, 9, 0x5EE0FF, 55);
        self.canvas.draw_str_bold(x + 206, y + 274, "Switch", 0x5EE0FF, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 292, y + 264, 112, 28, 9, accent, 195);
        self.canvas.draw_str_bold(x + 318, y + 274, self.t("Restart", "Заново"), 0x090D16, 1, 1);
    }

    fn draw_app_voltgrid(&mut self, x: usize, y: usize) {
        const VG_PANEL: u32 = 0x10141E;
        const VG_CELL: u32 = 0x1E2636;
        const VG_CYAN: u32 = 0x5EE0FF;
        const VG_GOLD: u32 = 0xFACE54;
        const VG_GOOD: u32 = 0x78F0AA;
        const VG_OFF: u32 = 0x465C78;

        let ox = x + 62;
        let oy = y + 26;

        self.canvas.fill_rounded_rect(x + 16, oy + 96, 38, 42, 8, VG_GOLD);
        self.canvas.draw_str_bold(x + 27, oy + 113, "IN", VG_PANEL, 1, 1);
        self.canvas.fill_rect(x + 54, oy + 113, 10, 8, VG_GOLD);

        let lamp_c = if self.vg_puzzle.solved { VG_GOOD } else { VG_CELL };
        self.canvas.fill_rect(ox + 234, oy + 113, 10, 8, if self.vg_puzzle.solved { VG_GOOD } else { VG_OFF });
        self.canvas.fill_rounded_rect(ox + 242, oy + 96, 38, 42, 8, lamp_c);
        self.canvas.stroke_rounded_rect_alpha(ox + 242, oy + 96, 38, 42, 8, if self.vg_puzzle.solved { VG_GOOD } else { VG_OFF }, 220);
        self.canvas.draw_str_bold(ox + 249, oy + 113, "OK", if self.vg_puzzle.solved { VG_PANEL } else { 0x94A3B8 }, 1, 1);

        for row in 0..3usize {
            for col in 0..3usize {
                let idx = row * 3 + col;
                let tx = ox + col * 80;
                let ty = oy + row * 80;
                let pwr = self.vg_puzzle.powered[idx];
                let m = self.vg_puzzle.mask[idx];
                let wire_c = if pwr { VG_CYAN } else { VG_OFF };

                self.canvas.fill_rounded_rect(tx, ty, 74, 74, 10, VG_CELL);
                self.canvas.stroke_rounded_rect_alpha(tx, ty, 74, 74, 10, if pwr { VG_CYAN } else { 0x334155 }, if pwr { 200 } else { 120 });
                self.canvas.fill_rounded_rect(tx + 31, ty + 31, 12, 12, 4, wire_c);
                if (m & 1) != 0 { self.canvas.fill_rect(tx + 32, ty + 4, 10, 32, wire_c); }
                if (m & 2) != 0 { self.canvas.fill_rect(tx + 38, ty + 32, 32, 10, wire_c); }
                if (m & 4) != 0 { self.canvas.fill_rect(tx + 32, ty + 38, 10, 32, wire_c); }
                if (m & 8) != 0 { self.canvas.fill_rect(tx + 4, ty + 32, 32, 10, wire_c); }
            }
        }

        let mut sb = [0u8; 64];
        let mut sw = BufWriter::new(&mut sb);
        if self.vg_puzzle.solved {
            sw.str(self.t("POWER ON!  ", "СВЕТ ВКЛ!  "));
        } else {
            sw.str(self.t("Click tiles  •  ", "Кликни плитку  •  "));
        }
        sw.str("Lvl "); sw.u32((self.vg_puzzle.level + 1) as u32);
        sw.str("  M:"); sw.u32(self.vg_puzzle.moves);
        sw.str("  W:"); sw.u32(self.vg_puzzle.wins);
        self.canvas.draw_str_bold(x + 20, y + 6, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), if self.vg_puzzle.solved { VG_GOOD } else { VG_GOLD }, 1, 1);

        self.canvas.fill_rounded_rect_alpha(x + 20, y + 286, 126, 30, 9, VG_CYAN, 200);
        self.canvas.draw_str_bold(x + 36, y + 297, self.t("Next Level", "След. схема"), VG_PANEL, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 158, y + 286, 178, 30, 9, VG_GOLD, 200);
        self.canvas.draw_str_bold(x + 174, y + 297, self.t("Mines & Lift (.KBG)", "Шахта и Лифт (.KBG)"), VG_PANEL, 1, 1);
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
        bw.str("  x="); bw.u32(ms.x.max(0) as u32); bw.str(" y="); bw.u32(ms.y.max(0) as u32); bw.str("  ev="); bw.u32(ms.irq_count);
        self.canvas.draw_str(x + 52, ry - 2, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);
        ry += 16;

        if let Some(ref a) = self.ahci {
            self.canvas.fill_rounded_rect_alpha(x + 14, ry - 2, 34, 15, 7, C_OK, 55);
            self.canvas.draw_str_bold(x + 22, ry + 2, "OK", C_OK, 1, 1);
            let mut ab = BufWriter::new(&mut buf);
            ab.str("AHCI p"); ab.u32(a.port as u32); ab.str(": "); ab.u64((a.total_sectors * 512) / (1024 * 1024));
            ab.str(" MiB  R:"); ab.u32(a.reads); ab.str(" W:"); ab.u32(a.writes);
            self.canvas.draw_str(x + 56, ry + 2, core::str::from_utf8(&ab.buf[..ab.pos]).unwrap_or(""), C_TEXT, None, 1, 1);
            ry += 16;
            self.canvas.draw_str(x + 56, ry, a.model_str(), C_MUTED, None, 1, 1);
        }
        ry += 20;

        self.canvas.fill_rect_alpha(x + 14, ry - 4, w - 28, 1, 0xFFFFFF, 28);
        let mut hdr = BufWriter::new(&mut buf);
        hdr.str("PCI BUS ("); hdr.u32(self.pci_devs.len() as u32); hdr.str(")");
        self.canvas.draw_str_bold(x + 16, ry + 2, core::str::from_utf8(&hdr.buf[..hdr.pos]).unwrap_or(""), accent, 1, 1);
        ry += 18;
        for d in &self.pci_devs[..self.pci_devs.len().min(16)] {
            let mut lw = BufWriter::new(&mut buf);
            lw.hex64(d.bus as u64, 2); lw.byte(b':'); lw.hex64(d.dev as u64, 2); lw.byte(b'.'); lw.u32(d.func as u32);
            lw.str("  "); lw.hex64(d.vendor_id as u64, 4); lw.byte(b':'); lw.hex64(d.device_id as u64, 4); lw.str("  "); lw.str(d.class_name());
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
        bw.str(vendor); bw.str("  •  "); bw.str(self.cfg.username()); bw.str("@"); bw.str(self.cfg.hostname());
        self.canvas.draw_str(x + 16, y + 32, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), C_MUTED, None, 1, 1);

        let total_mb = (self.info.total_ram_bytes / (1024 * 1024)).max(1);
        let used_mb = 9u64;
        let pct = ((used_mb * 100) / total_mb).clamp(1, 100) as usize;
        let mut mbw = BufWriter::new(&mut buf);
        mbw.str(self.t("RAM footprint: ~", "Память ОЗУ: ~")); mbw.u64(used_mb); mbw.str(" / "); mbw.u64(total_mb); mbw.str(" MiB");
        self.canvas.draw_str(x + 16, y + 60, core::str::from_utf8(&mbw.buf[..mbw.pos]).unwrap_or(""), C_TEXT, None, 1, 1);
        self.canvas.draw_progress(x + 16, y + 78, w - 32, 16, pct, accent);

        let ticks = TICKS.load(Ordering::Relaxed);
        let mut uw = BufWriter::new(&mut buf);
        uw.u32(self.info.fb.width); uw.str("x"); uw.u32(self.info.fb.height);
        uw.str(self.t("  •  Uptime: ", "  •  Аптайм: ")); uw.u64(ticks / 100); uw.str("s");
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
        self.canvas.draw_str_bold(x + 44, y + 188, self.t("Save (System/OS.CFG)", "Сохранить (System/OS.CFG)"), 0x090D16, 1, 1);
        self.canvas.draw_str(x + 20, y + 220, self.settings_status, C_OK, None, 1, 1);

        let mut pbuf = [0u8; 64];
        let mut pw = BufWriter::new(&mut pbuf);
        if self.cfg.partition_count > 0 {
            pw.str("GPT "); pw.u32(self.cfg.partition_count); pw.str(" parts: ESP "); pw.u32(self.cfg.esp_mb);
            if self.cfg.recovery_part_mb > 0 { pw.str(" • REC "); pw.u32(self.cfg.recovery_part_mb); }
            if self.cfg.data_part_mb > 0 { pw.str(" • DATA "); pw.u32(self.cfg.data_part_mb); }
            pw.str(" MiB");
        } else {
            pw.str("GPT ESP: "); pw.u32(self.cfg.esp_mb); pw.str(" MiB");
            if self.cfg.data_part_mb > 0 { pw.str("  •  DATA: "); pw.u32(self.cfg.data_part_mb); pw.str(" MiB"); }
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

    // ===================== KrabTools (utility suite) =====================

    fn tools_in_copy(&self, buf: &mut [u8; 64]) -> usize {
        let n = self.tools_input_len.min(64);
        buf[..n].copy_from_slice(&self.tools_input[..n]);
        n
    }

    fn tools_out_set(&mut self, s: &str) {
        let n = s.len().min(self.tools_output.len());
        self.tools_output[..n].copy_from_slice(&s.as_bytes()[..n]);
        self.tools_output_len = n;
    }

    fn tools_cal_shift(&mut self, delta: i32) {
        let mut m = self.tools_cal_m as i32 + delta;
        let mut yy = self.tools_cal_y;
        while m < 1 { m += 12; yy -= 1; }
        while m > 12 { m -= 12; yy += 1; }
        self.tools_cal_m = m as u8;
        self.tools_cal_y = yy;
        self.dirty = true;
    }

    fn tools_text_action(&mut self, action: usize) {
        let n = self.tools_input_len.min(64);
        self.tools_status = "";
        self.tools_output_len = 0;
        if action < 4 {
            self.tools_output[..n].copy_from_slice(&self.tools_input[..n]);
            let slice = &mut self.tools_output[..n];
            match action {
                0 => { toolkit::to_upper_ascii(slice); }
                1 => { toolkit::to_lower_ascii(slice); }
                2 => { toolkit::rot13(slice); }
                _ => { toolkit::reverse_ascii(slice); }
            }
            self.tools_output_len = n;
        } else {
            let mut ib = [0u8; 64];
            let ln = self.tools_in_copy(&mut ib);
            let s = core::str::from_utf8(&ib[..ln]).unwrap_or("");
            let mut buf = [0u8; 80];
            let bl = {
                let mut w = BufWriter::new(&mut buf);
                w.str(if self.cfg.lang == Language::Ru { "символов " } else { "chars " });
                w.u32(toolkit::utf8_char_count(s) as u32);
                w.str(if self.cfg.lang == Language::Ru { "  слов " } else { "  words " });
                w.u32(toolkit::word_count(s) as u32);
                w.str(if self.cfg.lang == Language::Ru { "  строк " } else { "  lines " });
                w.u32(toolkit::line_count(s) as u32);
                w.pos
            };
            let s = core::str::from_utf8(&buf[..bl]).unwrap_or("");
            self.tools_out_set(s);
        }
        self.dirty = true;
    }

    fn tools_b64(&mut self, encode: bool) {
        let n = self.tools_input_len.min(64);
        self.tools_status = "";
        self.tools_output_len = 0;
        if encode {
            let w = toolkit::base64_encode(&self.tools_input[..n], &mut self.tools_output);
            if w == 0 && n > 0 {
                self.tools_status = "Buffer too small";
            } else {
                self.tools_output_len = w;
            }
        } else {
            match toolkit::base64_decode(&self.tools_input[..n], &mut self.tools_output) {
                Some(w) => self.tools_output_len = w,
                None => self.tools_status = self.t("Invalid Base64", "Неверный Base64"),
            }
        }
        self.dirty = true;
    }

    fn tools_roll(&mut self, kind: usize) {
        let r = toolkit::xorshift64(&mut self.tools_rng);
        let mut buf = [0u8; 80];
        let bl = {
            let mut w = BufWriter::new(&mut buf);
            match kind {
                0 => { w.str("d6: "); w.u32((r % 6 + 1) as u32); }
                1 => { w.str("d20: "); w.u32((r % 20 + 1) as u32); }
                2 => {
                    w.str(if r & 1 == 0 {
                        self.t("Coin: Heads", "Монета: Орёл")
                    } else {
                        self.t("Coin: Tails", "Монета: Решка")
                    });
                }
                _ => { w.str("d100: "); w.u32((r % 100 + 1) as u32); }
            }
            w.pos
        };
        let s = core::str::from_utf8(&buf[..bl]).unwrap_or("");
        self.tools_status = "";
        self.tools_out_set(s);
        self.dirty = true;
    }

    fn tools_password(&mut self, kind: usize) {
        const SET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!@#%&*";
        let (len, digits_only) = match kind { 0 => (8usize, false), 1 => (12usize, false), _ => (6usize, true) };
        let mut tmp = [0u8; 16];
        for slot in tmp.iter_mut().take(len) {
            let r = toolkit::xorshift64(&mut self.tools_rng);
            *slot = if digits_only { b'0' + (r % 10) as u8 } else { SET[(r as usize) % SET.len()] };
        }
        let s = core::str::from_utf8(&tmp[..len]).unwrap_or("");
        self.tools_status = "";
        self.tools_out_set(s);
        self.dirty = true;
    }

    fn draw_app_tools(&mut self, x: usize, y: usize, _w: usize, accent: u32) {
        const TABS_RU: [&str; TOOLS_COUNT] = [
            "Календарь", "Секундомер", "Текст", "Base64", "Хеши", "Числа", "Цвет", "Кубики", "Пароли",
        ];
        const TABS_EN: [&str; TOOLS_COUNT] = [
            "Calendar", "Stopwatch", "Text", "Base64", "Hashes", "Numbers", "Color", "Dice", "Passwords",
        ];
        let ru = self.cfg.lang == Language::Ru;
        let tabs = if ru { TABS_RU } else { TABS_EN };
        for i in 0..TOOLS_COUNT {
            let col = i % 3;
            let row = i / 3;
            let tx = x + 8 + col * 160;
            let ty = y + 4 + row * 26;
            let active = i == self.tools_tab;
            self.canvas.fill_rounded_rect_alpha(tx, ty, 156, 22, 7, if active { accent } else { 0xFFFFFF }, if active { 210 } else { 20 });
            self.canvas.draw_str(tx + 10, ty + 7, tabs[i], if active { 0x090D16 } else { C_MUTED }, None, 1, 1);
        }
        match self.tools_tab {
            0 => self.draw_tools_calendar(x, y, accent),
            1 => self.draw_tools_stopwatch(x, y, accent),
            2 => {
                self.draw_tools_input(x, y, if ru { "текст..." } else { "text..." }, accent);
                let b: [&str; 5] = if ru { ["ВЕРХ", "низ", "ROT13", "Реверс", "Статистика"] } else { ["UPPER", "lower", "ROT13", "Reverse", "Stats"] };
                self.draw_tools_buttons(x, y, accent, &b);
                self.draw_tools_output(x, y);
            }
            3 => {
                self.draw_tools_input(x, y, if ru { "текст или Base64" } else { "text or Base64" }, accent);
                let b: [&str; 2] = if ru { ["Кодировать", "Декодировать"] } else { ["Encode", "Decode"] };
                self.draw_tools_buttons(x, y, accent, &b);
                self.draw_tools_output(x, y);
            }
            4 => {
                self.draw_tools_input(x, y, if ru { "текст для хеша" } else { "text to hash" }, accent);
                self.draw_tools_hashes(x, y);
            }
            5 => {
                self.draw_tools_input(x, y, if ru { "десятичное число" } else { "decimal number" }, accent);
                self.draw_tools_numbers(x, y);
            }
            6 => {
                self.draw_tools_input(x, y, if ru { "цвет RRGGBB" } else { "color RRGGBB" }, accent);
                self.draw_tools_color(x, y, accent);
            }
            7 => {
                let b: [&str; 4] = if ru { ["d6", "d20", "Монета", "d100"] } else { ["d6", "d20", "Coin", "d100"] };
                self.draw_tools_buttons(x, y, accent, &b);
                self.draw_tools_output(x, y);
            }
            _ => {
                let b: [&str; 3] = if ru { ["8 символов", "12 символов", "PIN 6"] } else { ["8 chars", "12 chars", "PIN 6"] };
                self.draw_tools_buttons(x, y, accent, &b);
                self.draw_tools_output(x, y);
            }
        }
    }

    fn draw_tools_input(&mut self, x: usize, y: usize, hint: &str, accent: u32) {
        self.canvas.fill_rounded_rect_alpha(x + 8, y + 88, 480, 26, 8, 0xFFFFFF, 18);
        self.canvas.stroke_rounded_rect_alpha(x + 8, y + 88, 480, 26, 8, accent, 120);
        let mut ib = [0u8; 64];
        let n = self.tools_in_copy(&mut ib);
        let s = core::str::from_utf8(&ib[..n]).unwrap_or("");
        if n == 0 {
            self.canvas.draw_str(x + 18, y + 97, hint, 0x64748B, None, 1, 1);
        } else {
            self.canvas.draw_str(x + 18, y + 97, s, 0xF1F5F9, None, 1, 1);
        }
        if self.cursor_on {
            let cx = x + 19 + Canvas::text_width(s, 1);
            self.canvas.fill_rect(cx, y + 94, 2, 14, accent);
        }
    }

    fn draw_tools_buttons(&mut self, x: usize, y: usize, accent: u32, labels: &[&str]) {
        let n = labels.len().max(1);
        let stride = 480 / n;
        for (i, lbl) in labels.iter().enumerate() {
            let bx = x + 8 + i * stride;
            self.canvas.fill_rounded_rect_alpha(bx, y + 124, stride - 4, 28, 9, accent, 190);
            let tw = Canvas::text_width(lbl, 1);
            self.canvas.draw_str_bold(bx + (stride - 4).saturating_sub(tw) / 2, y + 134, lbl, 0x090D16, 1, 1);
        }
    }

    fn draw_tools_output(&mut self, x: usize, y: usize) {
        let mut ob = [0u8; 128];
        let n = self.tools_output_len.min(128);
        ob[..n].copy_from_slice(&self.tools_output[..n]);
        let mut oy = y + 162;
        if !self.tools_status.is_empty() {
            self.canvas.draw_str(x + 16, oy, self.tools_status, C_ERR, None, 1, 1);
            oy += 20;
        }
        if n == 0 {
            self.canvas.draw_str(x + 16, oy, self.t("Result appears here", "Здесь появится результат"), 0x64748B, None, 1, 1);
            return;
        }
        let mut lines = 0;
        for chunk in ob[..n].chunks(78) {
            let line = core::str::from_utf8(chunk).unwrap_or("");
            self.canvas.fill_rounded_rect_alpha(x + 8, oy - 5, 480, 20, 6, 0x050814, 150);
            self.canvas.draw_str(x + 16, oy, line, 0x7DD3FC, None, 1, 1);
            oy += 22;
            lines += 1;
            if lines >= 6 { break; }
        }
    }

    fn draw_tools_hashes(&mut self, x: usize, y: usize) {
        let mut ib = [0u8; 64];
        let n = self.tools_in_copy(&mut ib);
        let data = &ib[..n];
        let values: [(&str, u64); 8] = [
            ("FNV1a-64", toolkit::fnv1a_64(data)),
            ("FNV1a-32", toolkit::fnv1a_32(data) as u64),
            ("DJB2", toolkit::djb2_hash(data) as u64),
            ("Murmur3", toolkit::murmur3_32(data, 0) as u64),
            ("CRC16", toolkit::crc16_ccitt(data) as u64),
            ("CRC8", toolkit::crc8(data) as u64),
            ("Adler32", toolkit::adler32(data) as u64),
            ("LRC", toolkit::lrc_checksum(data) as u64),
        ];
        let mut ly = y + 128;
        for (name, val) in values {
            let mut lb = [0u8; 40];
            let ln = {
                let mut w = BufWriter::new(&mut lb);
                w.str(name);
                w.str("  0x");
                w.hex64(val, 0);
                w.pos
            };
            self.canvas.fill_rounded_rect_alpha(x + 8, ly - 4, 480, 19, 5, 0x050814, 140);
            self.canvas.draw_str(x + 14, ly + 1, core::str::from_utf8(&lb[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
            ly += 21;
        }
        let mut eb = [0u8; 64];
        let s = core::str::from_utf8(data).unwrap_or("");
        let el = {
            let mut w = BufWriter::new(&mut eb);
            w.str(if self.cfg.lang == Language::Ru { "байт " } else { "bytes " });
            w.u32(n as u32);
            w.str("  •  Luhn: ");
            w.str(if toolkit::luhn_valid(s) { "OK" } else { "-" });
            w.pos
        };
        self.canvas.draw_str(x + 14, ly + 2, core::str::from_utf8(&eb[..el]).unwrap_or(""), C_MUTED, None, 1, 1);
    }

    fn draw_tools_numbers(&mut self, x: usize, y: usize) {
        let mut ib = [0u8; 64];
        let n = self.tools_in_copy(&mut ib);
        let s = core::str::from_utf8(&ib[..n]).unwrap_or("");
        let Some(v) = toolkit::parse_u64(toolkit::trim_ascii(s)) else {
            self.canvas.draw_str(x + 16, y + 130, self.t("Enter a decimal number 0..18446744073709551615", "Введи число 0..18446744073709551615"), C_WARN, None, 1, 1);
            return;
        };
        let mut buf = [0u8; 96];
        let mut ly = y + 128;
        // HEX
        let ln = { let mut w = BufWriter::new(&mut buf); w.str("HEX   0x"); w.hex64(v, 16); w.pos };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
        ly += 19;
        // BIN
        let ln = {
            let mut w = BufWriter::new(&mut buf);
            w.str("BIN   ");
            let mut started = false;
            for shift in (0..64).rev() {
                let bit = ((v >> shift) & 1) as u8;
                if bit != 0 || started || shift == 0 { started = true; w.byte(b'0' + bit); }
            }
            w.pos
        };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), 0x7DD3FC, None, 1, 1);
        ly += 19;
        // SQRT
        let ln = { let mut w = BufWriter::new(&mut buf); w.str("SQRT  "); w.u64(toolkit::isqrt_u64(v)); w.pos };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
        ly += 19;
        // DIGSUM
        let ln = { let mut w = BufWriter::new(&mut buf); w.str("DIGSUM  "); w.u32(toolkit::digit_sum(v)); w.pos };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
        ly += 19;
        // PRIME
        let ln = { let mut w = BufWriter::new(&mut buf); w.str("PRIME  "); w.str(if toolkit::is_prime(v) { "yes" } else { "no" }); w.pos };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
        ly += 19;
        // PALINDROME
        let ln = { let mut w = BufWriter::new(&mut buf); w.str("PALINDROME  "); w.str(if toolkit::is_palindrome_number(v) { "yes" } else { "no" }); w.pos };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
        ly += 19;
        // FACTORIAL
        let ln = {
            let mut w = BufWriter::new(&mut buf);
            w.str("n!  ");
            if v <= 20 {
                match toolkit::factorial(v as u32) { Some(r) => w.u64(r), None => w.str("too big") }
            } else { w.str("too big"); }
            w.pos
        };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
        ly += 19;
        // FIBONACCI
        let ln = {
            let mut w = BufWriter::new(&mut buf);
            w.str("F(n)  ");
            if v <= 93 {
                match toolkit::fibonacci(v as u32) { Some(r) => w.u64(r), None => w.str("too big") }
            } else { w.str("too big"); }
            w.pos
        };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
    }

    fn draw_tools_color(&mut self, x: usize, y: usize, accent: u32) {
        let mut ib = [0u8; 64];
        let n = self.tools_in_copy(&mut ib);
        let s = core::str::from_utf8(&ib[..n]).unwrap_or("");
        let s = toolkit::trim_ascii(s);
        let s = match s.strip_prefix('#') { Some(rest) => rest, None => s };
        if s.len() != 6 {
            self.canvas.draw_str(x + 16, y + 130, self.t("Enter HEX color, e.g. FF7B47", "Введи HEX-цвет, напр. FF7B47"), C_WARN, None, 1, 1);
            return;
        }
        let mut rgb = [0u8; 3];
        if toolkit::hex_to_bytes(s, &mut rgb).is_none() {
            self.canvas.draw_str(x + 16, y + 130, self.t("Invalid HEX color", "Неверный HEX-цвет"), C_ERR, None, 1, 1);
            return;
        }
        let c = toolkit::pack_rgb(rgb[0], rgb[1], rgb[2]);
        let swatches: [(u32, &str, &str); 3] = [
            (c, "Source", "Исходный"),
            (toolkit::invert_color(c), "Inverted", "Инверсия"),
            (toolkit::grayscale(c), "Gray", "Серый"),
        ];
        for (i, (col, en, ru)) in swatches.iter().enumerate() {
            let sx = x + 16 + i * 160;
            self.canvas.fill_rounded_rect_alpha(sx, y + 126, 144, 64, 10, *col, 255);
            self.canvas.stroke_rounded_rect_alpha(sx, y + 126, 144, 64, 10, 0xFFFFFF, 70);
            if i == 0 {
                let tc = toolkit::choose_text_color(*col, 0x0B1224, 0xFFFFFF);
                self.canvas.draw_str_bold(sx + 48, y + 146, "Aa", tc, 2, 2);
            }
            let lbl = self.t(en, ru);
            let lw = Canvas::text_width(lbl, 1);
            self.canvas.draw_str(sx + 144usize.saturating_sub(lw) / 2, y + 196, lbl, C_MUTED, None, 1, 1);
        }
        let mut buf = [0u8; 80];
        let mut ly = y + 226;
        // HEX
        let mut hx = [0u8; 6];
        toolkit::bytes_to_hex(&rgb, &mut hx);
        let ln = { let mut w = BufWriter::new(&mut buf); w.str("HEX  #"); w.str(core::str::from_utf8(&hx).unwrap_or("000000")); w.pos };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
        ly += 20;
        // RGB
        let ln = { let mut w = BufWriter::new(&mut buf); w.str("RGB  "); w.u32(rgb[0] as u32); w.str(", "); w.u32(rgb[1] as u32); w.str(", "); w.u32(rgb[2] as u32); w.pos };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
        ly += 20;
        // Luminance
        let lum = toolkit::luminance(c);
        let ln = { let mut w = BufWriter::new(&mut buf); w.str("LUMINANCE  "); w.u32(lum as u32); w.str(if lum > 128 { "  -> dark text" } else { "  -> light text" }); w.pos };
        self.canvas.draw_str(x + 16, ly, core::str::from_utf8(&buf[..ln]).unwrap_or(""), C_TEXT, None, 1, 1);
        ly += 20;
        // Darken / Lighten previews
        let dk = toolkit::darken(c, 30);
        let lt = toolkit::lighten(c, 30);
        self.canvas.fill_rounded_rect_alpha(x + 16, ly, 120, 30, 8, dk, 255);
        self.canvas.fill_rounded_rect_alpha(x + 144, ly, 120, 30, 8, lt, 255);
        self.canvas.draw_str(x + 274, ly + 9, self.t("darken 30%  /  lighten 30%", "темнее 30%  /  светлее 30%"), C_MUTED, None, 1, 1);
        let _ = accent;
    }

    fn draw_tools_stopwatch(&mut self, x: usize, y: usize, accent: u32) {
        let now = TICKS.load(Ordering::Relaxed);
        let ticks = if self.sw_running { self.sw_elapsed.wrapping_add(now.wrapping_sub(self.sw_start)) } else { self.sw_elapsed };
        let cs = ticks % 100;
        let total_s = (ticks / 100) as u32;
        let mins = total_s / 60;
        let secs = total_s % 60;
        let mut buf = [0u8; 20];
        let ln = {
            let mut w = BufWriter::new(&mut buf);
            w.u32(mins);
            w.byte(b':');
            if secs < 10 { w.byte(b'0'); }
            w.u32(secs);
            w.byte(b'.');
            if cs < 10 { w.byte(b'0'); }
            w.u32(cs as u32);
            w.pos
        };
        let s = core::str::from_utf8(&buf[..ln]).unwrap_or("0:00.00");
        self.canvas.fill_rounded_rect_alpha(x + 40, y + 104, 404, 76, 14, 0x050814, 190);
        self.canvas.stroke_rounded_rect_alpha(x + 40, y + 104, 404, 76, 14, accent, 140);
        let tw = Canvas::text_width(s, 4);
        self.canvas.draw_str_bold(x + 40 + 404usize.saturating_sub(tw) / 2, y + 120, s, 0xFFFFFF, 4, 4);

        // Buttons at local y 200..232
        let start_lbl = if self.sw_running {
            self.t("Stop", "Стоп")
        } else if self.sw_elapsed > 0 {
            self.t("Resume", "Продолжить")
        } else {
            self.t("Start", "Старт")
        };
        self.canvas.fill_rounded_rect_alpha(x + 8, y + 200, 120, 32, 9, if self.sw_running { C_ERR } else { C_OK }, 200);
        let sw = Canvas::text_width(start_lbl, 1);
        self.canvas.draw_str_bold(x + 8 + 120usize.saturating_sub(sw) / 2, y + 211, start_lbl, 0x090D16, 1, 1);
        let reset_lbl = self.t("Reset", "Сброс");
        self.canvas.fill_rounded_rect_alpha(x + 136, y + 200, 104, 32, 9, 0xFFFFFF, 30);
        let rw = Canvas::text_width(reset_lbl, 1);
        self.canvas.draw_str_bold(x + 136 + 104usize.saturating_sub(rw) / 2, y + 211, reset_lbl, 0xFFFFFF, 1, 1);

        let state = if self.sw_running { self.t("Running", "Идёт отсчёт") } else { self.t("Paused", "Пауза") };
        self.canvas.draw_str(x + 8, y + 250, self.t("Precision: 1/100 s (PIT 100 Hz)", "Точность: 1/100 с (PIT 100 Гц)"), C_MUTED, None, 1, 1);
        self.canvas.draw_str(x + 8, y + 270, state, if self.sw_running { C_OK } else { C_WARN }, None, 1, 1);
    }

    fn draw_tools_calendar(&mut self, x: usize, y: usize, accent: u32) {
        let ru = self.cfg.lang == Language::Ru;
        let (yy, mm) = (self.tools_cal_y, self.tools_cal_m);
        // Prev / Next buttons
        self.canvas.fill_rounded_rect_alpha(x + 8, y + 88, 36, 26, 8, 0xFFFFFF, 24);
        self.canvas.draw_str_bold(x + 21, y + 97, "<", 0xFFFFFF, 1, 1);
        self.canvas.fill_rounded_rect_alpha(x + 448, y + 88, 36, 26, 8, 0xFFFFFF, 24);
        self.canvas.draw_str_bold(x + 461, y + 97, ">", 0xFFFFFF, 1, 1);
        // Title: Month YYYY
        let mut tb = [0u8; 48];
        let tl = {
            let mut w = BufWriter::new(&mut tb);
            w.str(if ru { toolkit::month_name_ru(mm) } else { toolkit::month_name_en(mm) });
            w.byte(b' ');
            w.u32(yy.max(0) as u32);
            w.pos
        };
        let title = core::str::from_utf8(&tb[..tl]).unwrap_or("");
        let tw = Canvas::text_width(title, 1);
        self.canvas.draw_str_bold(x + 48 + 400usize.saturating_sub(tw) / 2, y + 97, title, 0xFFFFFF, 1, 1);
        // Weekday header
        for col in 0..7usize {
            let lbl = if ru { toolkit::weekday_name_ru(col as u8) } else { toolkit::weekday_name_en(col as u8) };
            let lw = Canvas::text_width(lbl, 1);
            let cx = x + 8 + col * 68 + 64usize.saturating_sub(lw) / 2;
            self.canvas.draw_str(cx, y + 126, lbl, if col >= 5 { C_WARN } else { C_MUTED }, None, 1, 1);
        }
        // Day grid
        let first = toolkit::weekday(yy, mm, 1) as usize;
        let days = toolkit::days_in_month(yy, mm) as usize;
        let dt = rtc::read_datetime();
        let (ty, tm, td) = (dt.year as i32, dt.month, dt.day as usize);
        for row in 0..6usize {
            for col in 0..7usize {
                let idx = row * 7 + col;
                if idx < first { continue; }
                let day = idx - first + 1;
                if day > days { continue; }
                let cx = x + 8 + col * 68;
                let cy = y + 142 + row * 30;
                let is_today = yy == ty && mm == tm && day == td;
                let mut db = [0u8; 2];
                let _ = toolkit::format_u64_padded(day as u64, 2, &mut db);
                let ds = core::str::from_utf8(&db).unwrap_or("  ");
                if is_today {
                    self.canvas.fill_rounded_rect_alpha(cx, cy, 64, 26, 7, accent, 215);
                    self.canvas.draw_str_bold(cx + 26, cy + 7, ds, 0x090D16, 1, 1);
                } else {
                    self.canvas.draw_str(cx + 26, cy + 7, ds, if col >= 5 { C_WARN } else { C_TEXT }, None, 1, 1);
                }
            }
        }
        // Footer: today's stats
        let doy = toolkit::day_of_year(dt.year as i32, dt.month, dt.day);
        let diy = toolkit::days_in_year(dt.year as i32);
        let wk = toolkit::week_of_year_iso(dt.year as i32, dt.month, dt.day);
        let mut fb = [0u8; 96];
        let fl = {
            let mut w = BufWriter::new(&mut fb);
            w.str(if ru { "Сегодня: день " } else { "Today: day " });
            w.u32(doy as u32);
            w.byte(b'/');
            w.u32(diy as u32);
            w.str(if ru { "  •  неделя " } else { "  •  week " });
            w.u32(wk as u32);
            w.str("  •  ");
            w.str(if ru { toolkit::weekday_name_ru(toolkit::weekday(dt.year as i32, dt.month, dt.day)) } else { toolkit::weekday_name_en(toolkit::weekday(dt.year as i32, dt.month, dt.day)) });
            w.pos
        };
        self.canvas.draw_str(x + 16, y + 340, core::str::from_utf8(&fb[..fl]).unwrap_or(""), C_MUTED, None, 1, 1);
    }

    // ===================== KrabShell terminal =====================

    fn term_in_copy(&self, buf: &mut [u8; 64]) -> usize {
        let n = self.term_in_len.min(64);
        buf[..n].copy_from_slice(&self.term_in[..n]);
        n
    }

    fn term_print(&mut self, s: &str) {
        let b = s.as_bytes();
        if b.len() >= self.term_buf.len() { return; }
        if self.term_len + b.len() > self.term_buf.len() {
            let need = self.term_len + b.len() - self.term_buf.len();
            let mut d = need.min(self.term_len);
            while d < self.term_len && self.term_buf[d] != b'\n' { d += 1; }
            if d < self.term_len { d += 1; }
            let remain = self.term_len - d;
            self.term_buf.copy_within(d..self.term_len, 0);
            self.term_len = remain;
            if self.term_len + b.len() > self.term_buf.len() {
                let drop = self.term_len + b.len() - self.term_buf.len();
                self.term_buf.copy_within(drop..self.term_len, 0);
                self.term_len -= drop;
            }
        }
        self.term_buf[self.term_len..self.term_len + b.len()].copy_from_slice(b);
        self.term_len += b.len();
        self.dirty = true;
    }

    fn term_print_line(&mut self, s: &str) {
        self.term_print(s);
        self.term_print("\n");
    }

    fn term_hist_push(&mut self, cmd: &str) {
        let n = cmd.len().min(64);
        if self.term_hist_count < 8 {
            let idx = self.term_hist_count;
            self.term_hist[idx][..n].copy_from_slice(&cmd.as_bytes()[..n]);
            self.term_hist_len[idx] = n as u8;
            self.term_hist_count += 1;
        } else {
            for i in 0..7 {
                self.term_hist[i] = self.term_hist[i + 1];
                self.term_hist_len[i] = self.term_hist_len[i + 1];
            }
            self.term_hist[7][..n].copy_from_slice(&cmd.as_bytes()[..n]);
            self.term_hist_len[7] = n as u8;
        }
        self.term_hist_sel = 0;
    }

    fn term_hist_nav(&mut self, up: bool) {
        if self.term_hist_count == 0 { return; }
        if up {
            if self.term_hist_sel < self.term_hist_count { self.term_hist_sel += 1; }
        } else if self.term_hist_sel > 0 {
            self.term_hist_sel -= 1;
        }
        if self.term_hist_sel == 0 {
            self.term_in_len = 0;
        } else {
            let idx = self.term_hist_count - self.term_hist_sel;
            let l = (self.term_hist_len[idx] as usize).min(64);
            self.term_in[..l].copy_from_slice(&self.term_hist[idx][..l]);
            self.term_in_len = l;
        }
        self.dirty = true;
    }

    fn term_exec(&mut self) {
        let mut ib = [0u8; 64];
        let n = self.term_in_copy(&mut ib);
        let cmd_bytes = {
            let s = core::str::from_utf8(&ib[..n]).unwrap_or("");
            toolkit::trim_ascii(s)
        };
        let cl = cmd_bytes.len().min(64);
        let mut cb = [0u8; 64];
        cb[..cl].copy_from_slice(&cmd_bytes.as_bytes()[..cl]);
        let cmd = core::str::from_utf8(&cb[..cl]).unwrap_or("");
        self.term_print(TERM_PROMPT);
        self.term_print_line(cmd);
        if !cmd.is_empty() {
            self.term_hist_push(cmd);
        }
        self.term_in_len = 0;
        self.term_hist_sel = 0;
        self.term_exec_line(cmd);
        self.dirty = true;
    }

    fn term_exec_line(&mut self, line: &str) {
        if line.is_empty() { return; }
        let (name, rest) = match line.find(' ') {
            Some(p) => (&line[..p], toolkit::trim_ascii(&line[p + 1..])),
            None => (line, ""),
        };
        let ru = self.cfg.lang == Language::Ru;
        let mut nb = [0u8; 96];
        match name {
            "help" | "?" => {
                if ru {
                    self.term_print_line("Команды: help clear ver whoami hostname date time uptime mem cpu pci");
                    self.term_print_line("  ls [DIR] cat write echo calc hex bin sqrt prime fib fact");
                    self.term_print_line("  rot13 reverse hash b64 unb64 dice rand theme lang neofetch");
                    self.term_print_line("  open <app> note <text> reboot poweroff");
                    self.term_print_line("Папки C: SYSTEM, PROGRAMFILES, USER. Пример: cat USER/NOTES.TXT");
                } else {
                    self.term_print_line("Commands: help clear ver whoami hostname date time uptime mem cpu pci");
                    self.term_print_line("  ls [DIR] cat write echo calc hex bin sqrt prime fib fact");
                    self.term_print_line("  rot13 reverse hash b64 unb64 dice rand theme lang neofetch");
                    self.term_print_line("  open <app> note <text> reboot poweroff");
                    self.term_print_line("Folders on C: SYSTEM, PROGRAMFILES, USER. Example: cat USER/NOTES.TXT");
                }
            }
            "clear" | "cls" => { self.term_len = 0; }
            "ver" | "version" | "about" => {
                self.term_print_line("KrabOS 0.6 Aurora • Rust no_std x86_64 UEFI • KrabShell");
            }
            "whoami" => {
                let u = self.cfg.username();
                let l = u.len().min(95);
                nb[..l].copy_from_slice(&u.as_bytes()[..l]);
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "hostname" => {
                let u = self.cfg.hostname();
                let l = u.len().min(95);
                nb[..l].copy_from_slice(&u.as_bytes()[..l]);
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "date" => {
                let dt = rtc::read_datetime();
                let l = {
                    let mut w = BufWriter::new(&mut nb);
                    if dt.day < 10 { w.byte(b'0'); } w.u32(dt.day as u32); w.byte(b'.');
                    if dt.month < 10 { w.byte(b'0'); } w.u32(dt.month as u32); w.byte(b'.');
                    w.u32(dt.year as u32); w.byte(b' ');
                    let wd = toolkit::weekday(dt.year as i32, dt.month, dt.day);
                    w.str(if ru { toolkit::weekday_name_ru(wd) } else { toolkit::weekday_name_en(wd) });
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "time" => {
                let dt = rtc::read_datetime();
                let l = {
                    let mut w = BufWriter::new(&mut nb);
                    if dt.hour < 10 { w.byte(b'0'); } w.u32(dt.hour as u32); w.byte(b':');
                    if dt.min < 10 { w.byte(b'0'); } w.u32(dt.min as u32); w.byte(b':');
                    if dt.sec < 10 { w.byte(b'0'); } w.u32(dt.sec as u32);
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "uptime" => {
                let t = TICKS.load(Ordering::Relaxed) / 100;
                let l = {
                    let mut w = BufWriter::new(&mut nb);
                    w.str(if ru { "Аптайм: " } else { "Uptime: " });
                    w.u64(t); w.str("s ("); w.u64(t / 60); w.str("m "); w.u64(t % 60); w.str("s)");
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "mem" => {
                let tot = self.info.total_ram_bytes / (1024 * 1024);
                let useb = self.info.usable_ram_bytes / (1024 * 1024);
                let l = {
                    let mut w = BufWriter::new(&mut nb);
                    w.str("RAM: "); w.u64(tot); w.str(" MiB total, "); w.u64(useb); w.str(" MiB usable");
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "cpu" => {
                let mut l = 0usize;
                for &b in self.cpu_vendor.iter() {
                    if b != 0 && l < 40 { nb[l] = b; l += 1; }
                }
                if l < 94 { nb[l] = b' '; l += 1; }
                let brand = core::str::from_utf8(&self.cpu_brand[..self.cpu_brand_len.min(48)]).unwrap_or("");
                let bl = brand.len().min(nb.len() - l);
                nb[l..l + bl].copy_from_slice(&brand.as_bytes()[..bl]);
                l += bl;
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "pci" => {
                let devs = self.pci_devs;
                if devs.is_empty() { self.term_print_line("No PCI devices"); }
                for d in devs {
                    let l = {
                        let mut w = BufWriter::new(&mut nb);
                        w.str("PCI "); w.hex64(d.bus as u64, 2); w.byte(b':'); w.hex64(d.dev as u64, 2); w.byte(b'.'); w.u32(d.func as u32);
                        w.str("  "); w.hex64(d.vendor_id as u64, 4); w.byte(b':'); w.hex64(d.device_id as u64, 4);
                        w.str("  class "); w.hex64(d.class_code as u64, 2); w.byte(b'.'); w.hex64(d.subclass as u64, 2);
                        w.pos
                    };
                    self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
                }
            }
            "ls" | "dir" => {
                let Some(fs) = self.fat32_esp else { self.term_print_line("No FAT32 disk"); return; };
                let Some(ref mut disk) = self.ahci else { self.term_print_line("No AHCI disk"); return; };
                let target_c = if rest.is_empty() {
                    Some(fs.root_cluster)
                } else {
                    match fs.find_entry(disk, fs.root_cluster, rest) {
                        Ok(Some(d)) if d.is_dir => Some(d.first_cluster),
                        _ => None,
                    }
                };
                let Some(tc) = target_c else {
                    self.term_print_line("ls: no such directory (try: system, programfiles, user, efi)");
                    return;
                };
                let mut entries = [DirEntry::empty(); 32];
                match fs.list_dir(disk, tc, &mut entries) {
                    Ok(cnt) => {
                        if cnt == 0 { self.term_print_line("(empty)"); }
                        for i in 0..cnt {
                            let e = entries[i];
                            let l = {
                                let mut w = BufWriter::new(&mut nb);
                                w.str(if e.is_dir { "/ " } else { "  " });
                                w.str(e.name_str());
                                if !e.is_dir { w.str("  "); w.u32(e.size); w.str(" B"); }
                                w.pos
                            };
                            self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
                        }
                    }
                    Err(e) => self.term_print_line(e),
                }
            }
            "cat" | "type" => {
                if rest.is_empty() { self.term_print_line("usage: cat [DIR/]FILE"); return; }
                let Some(fs) = self.fat32_esp else { self.term_print_line("No FAT32 disk"); return; };
                let Some(ref mut disk) = self.ahci else { self.term_print_line("No AHCI disk"); return; };
                let found = match rest.find('/') {
                    Some(p) => match fs.find_entry(disk, fs.root_cluster, &rest[..p]) {
                        Ok(Some(d)) if d.is_dir => fs.find_entry(disk, d.first_cluster, &rest[p + 1..]),
                        Ok(_) => Ok(None),
                        Err(e) => Err(e),
                    },
                    None => fs.find_entry(disk, fs.root_cluster, rest),
                };
                match found {
                    Ok(Some(ent)) => {
                        let mut fbuf = [0u8; 512];
                        match fs.read_file(disk, &ent, &mut fbuf) {
                            Ok(n) => {
                                let text = core::str::from_utf8(&fbuf[..n]).unwrap_or("(binary file)");
                                self.term_print(text);
                                if n == 0 || fbuf[n - 1] != b'\n' { self.term_print("\n"); }
                            }
                            Err(e) => self.term_print_line(e),
                        }
                    }
                    Ok(None) => self.term_print_line("File not found"),
                    Err(e) => self.term_print_line(e),
                }
            }
            "write" | "touch" => {
                let Some(p) = rest.find(' ') else { self.term_print_line("usage: write [DIR/]FILE TEXT"); return; };
                let path = &rest[..p];
                let text = toolkit::trim_ascii(&rest[p + 1..]);
                let Some(fs) = self.fat32_esp else { self.term_print_line("No FAT32 disk"); return; };
                let Some(ref mut disk) = self.ahci else { self.term_print_line("No AHCI disk"); return; };
                let (dir, fname) = match path.find('/') {
                    Some(s) => (&path[..s], &path[s + 1..]),
                    None => ("", path),
                };
                let target = if dir.is_empty() {
                    Ok(fs.root_cluster)
                } else {
                    match fs.find_entry(disk, fs.root_cluster, dir) {
                        Ok(Some(d)) if d.is_dir => Ok(d.first_cluster),
                        Ok(_) => Err("write: no such directory"),
                        Err(e) => Err(e),
                    }
                };
                match target {
                    Ok(c) => match fs.write_file(disk, c, fname, text.as_bytes()) {
                        Ok(()) => {
                            self.term_print_line(if dir.is_empty() { "OK: written to ESP:/" } else { "OK: written to ESP:/  (subfolder)" });
                        }
                        Err(e) => self.term_print_line(e),
                    },
                    Err(e) => self.term_print_line(e),
                }
            }
            "echo" => self.term_print_line(rest),
            "calc" => {
                let mut it = rest.split_whitespace();
                let (Some(a), Some(op), Some(b)) = (it.next(), it.next(), it.next()) else {
                    self.term_print_line("usage: calc A + B  (ops: + - * / %)");
                    return;
                };
                let (Some(x), Some(y)) = (toolkit::parse_i64(a), toolkit::parse_i64(b)) else {
                    self.term_print_line("calc: bad integer");
                    return;
                };
                let r = match op {
                    "+" => Some(x.saturating_add(y)),
                    "-" => Some(x.saturating_sub(y)),
                    "*" => Some(x.saturating_mul(y)),
                    "/" if y != 0 => Some(x / y),
                    "%" if y != 0 => Some(x % y),
                    _ => None,
                };
                match r {
                    Some(v) => {
                        let mut rb = [0u8; 32];
                        let rl = toolkit::format_i64(v, &mut rb);
                        self.term_print_line(core::str::from_utf8(&rb[..rl]).unwrap_or(""));
                    }
                    None => self.term_print_line("calc: bad operator or division by zero"),
                }
            }
            "hex" | "bin" | "sqrt" | "prime" | "fib" | "fact" => {
                let Some(v) = toolkit::parse_u64(rest) else {
                    self.term_print_line("usage: hex|bin|sqrt|prime|fib|fact NUMBER");
                    return;
                };
                let l = {
                    let mut w = BufWriter::new(&mut nb);
                    match name {
                        "hex" => { w.str("0x"); w.hex64(v, 0); }
                        "bin" => {
                            let mut started = false;
                            for shift in (0..64).rev() {
                                let bit = ((v >> shift) & 1) as u8;
                                if bit != 0 || started || shift == 0 { started = true; w.byte(b'0' + bit); }
                            }
                        }
                        "sqrt" => { w.u64(toolkit::isqrt_u64(v)); }
                        "prime" => { w.str(if toolkit::is_prime(v) { "true" } else { "false" }); }
                        "fib" => {
                            if v <= 93 {
                                match toolkit::fibonacci(v as u32) { Some(r) => w.u64(r), None => w.str("too big") }
                            } else { w.str("too big"); }
                        }
                        _ => {
                            if v <= 20 {
                                match toolkit::factorial(v as u32) { Some(r) => w.u64(r), None => w.str("too big") }
                            } else { w.str("too big"); }
                        }
                    }
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "b64" | "base64" => {
                let mut ob = [0u8; 96];
                let l = toolkit::base64_encode(rest.as_bytes(), &mut ob);
                if l == 0 && !rest.is_empty() {
                    self.term_print_line("b64: buffer too small (max ~70 bytes)");
                } else {
                    self.term_print_line(core::str::from_utf8(&ob[..l]).unwrap_or(""));
                }
            }
            "unb64" => {
                let mut ob = [0u8; 96];
                match toolkit::base64_decode(rest.as_bytes(), &mut ob) {
                    Some(l) => self.term_print_line(core::str::from_utf8(&ob[..l]).unwrap_or("(binary)")),
                    None => self.term_print_line("unb64: invalid base64"),
                }
            }
            "rot13" | "reverse" => {
                let l = rest.len().min(94);
                nb[..l].copy_from_slice(&rest.as_bytes()[..l]);
                if name == "rot13" { toolkit::rot13(&mut nb[..l]); } else { toolkit::reverse_ascii(&mut nb[..l]); }
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "hash" => {
                let l = {
                    let mut w = BufWriter::new(&mut nb);
                    w.str("fnv1a64 0x"); w.hex64(toolkit::fnv1a_64(rest.as_bytes()), 0);
                    w.str("  crc16 0x"); w.hex64(toolkit::crc16_ccitt(rest.as_bytes()) as u64, 0);
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "dice" | "roll" => {
                let r = toolkit::xorshift64(&mut self.tools_rng);
                let l = { let mut w = BufWriter::new(&mut nb); w.str("d6: "); w.u32((r % 6 + 1) as u32); w.pos };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "rand" => {
                let n = toolkit::parse_u64(toolkit::trim_ascii(rest)).unwrap_or(100).max(1);
                let r = toolkit::xorshift64(&mut self.tools_rng);
                let l = { let mut w = BufWriter::new(&mut nb); w.str("0.."); w.u64(n); w.str(" -> "); w.u64(r % n); w.pos };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "theme" => {
                self.cfg.theme = self.cfg.theme.next();
                self.rebuild_wallpaper();
                let tname = self.cfg.theme.name();
                let l = { let mut w = BufWriter::new(&mut nb); w.str("Theme: "); w.str(tname); w.pos };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "lang" => {
                self.cfg.lang = match rest {
                    "ru" | "ru-ru" | "рус" => Language::Ru,
                    "en" => Language::En,
                    _ => self.cfg.lang.toggle(),
                };
                self.term_print_line(if self.cfg.lang == Language::Ru { "Язык: RU" } else { "Language: EN" });
            }
            "open" | "start" => {
                let target = match rest {
                    "files" => APP_FILES,
                    "notes" | "notepad" => APP_NOTES,
                    "devices" => APP_DEVICES,
                    "monitor" => APP_MONITOR,
                    "settings" => APP_SETTINGS,
                    "snake" => APP_SNAKE,
                    "calc" | "calculator" => APP_CALC,
                    "paint" => APP_PAINT,
                    "play" | "kbg" => APP_PLAY,
                    "volt" | "voltgrid" => APP_VOLT,
                    "tools" | "krabtools" => APP_TOOLS,
                    "term" | "terminal" | "shell" => APP_TERM,
                    _ => usize::MAX,
                };
                if target == usize::MAX {
                    self.term_print_line("open: apps: files notes devices monitor settings snake calc paint play volt tools term");
                } else {
                    self.focus_window(target);
                }
            }
            "note" => {
                self.set_note_target(self.note_dir_cluster, "NEW.TXT");
                self.set_note_text(rest);
                self.note_status = "From KrabShell";
                self.focus_window(APP_NOTES);
            }
            "neofetch" | "fetch" => {
                self.term_print_line("    (\\/)  KrabOS 0.6 Aurora");
                self.term_print_line("   (oo)   OS: Rust no_std x86_64 UEFI");
                self.term_print_line("  (____)  Shell: KrabShell");
                let mut l = 0usize;
                for &b in self.cpu_vendor.iter() {
                    if b != 0 && l < 40 { nb[l] = b; l += 1; }
                }
                if l < 94 { nb[l] = b' '; l += 1; }
                let brand = core::str::from_utf8(&self.cpu_brand[..self.cpu_brand_len.min(48)]).unwrap_or("");
                let bl = brand.len().min(nb.len() - l);
                nb[l..l + bl].copy_from_slice(&brand.as_bytes()[..bl]);
                l += bl;
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
                let tot = self.info.total_ram_bytes / (1024 * 1024);
                let useb = self.info.usable_ram_bytes / (1024 * 1024);
                let l = {
                    let mut w = BufWriter::new(&mut nb);
                    w.str("          RAM: "); w.u64(useb); w.str(" / "); w.u64(tot); w.str(" MiB");
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
                let fb = self.info.fb;
                let l = {
                    let mut w = BufWriter::new(&mut nb);
                    w.str("          Display: "); w.u32(fb.width); w.byte(b'x'); w.u32(fb.height);
                    w.str("  Theme: "); w.str(self.cfg.theme.name());
                    w.str(if self.cfg.lang == Language::Ru { "  Lang: RU" } else { "  Lang: EN" });
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
            "linux" | "run" => {
                let target = if rest.is_empty() || rest.eq_ignore_ascii_case("demo") || rest.eq_ignore_ascii_case("hello.elf") {
                    "HELLO.ELF"
                } else {
                    rest
                };
                if target.eq_ignore_ascii_case("HELLO.ELF") {
                    self.exec_linux_bytes(crate::linux::HELLO_ELF, "HELLO.ELF");
                } else {
                    let ebuf = crate::linux::file_buf_mut();
                    let loaded = if let (Some(fs), Some(ref mut disk)) = (self.active_fs(), &mut self.ahci) {
                        match fs.find_entry(disk, self.cur_dir_cluster, target) {
                            Ok(Some(ent)) if !ent.is_dir => fs.read_file(disk, &ent, ebuf).ok(),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(n) = loaded {
                        let slice = &crate::linux::file_buf_mut()[..n];
                        self.exec_linux_bytes(slice, target);
                    } else {
                        self.term_print_line("linux: file not found (try: linux demo)");
                    }
                }
            }
            "elfinfo" => {
                let data = crate::linux::HELLO_ELF;
                match common::elf64::validate_elf64(data, 2 * 1024 * 1024) {
                    Ok(info) => {
                        let l = {
                            let mut w = BufWriter::new(&mut nb);
                            w.str("HELLO.ELF: ");
                            w.str(if info.elf_type == common::elf64::ET_DYN { "ET_DYN(PIE)" } else { "ET_EXEC" });
                            w.str(" x86_64 static, PT_LOAD=");
                            w.u32(info.load_count as u32);
                            w.str(", entry=0x");
                            w.hex64(info.entry, 0);
                            w.str(", span=");
                            w.u64(info.span());
                            w.str(" B");
                            w.pos
                        };
                        self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
                    }
                    Err(e) => self.term_print_line(e.as_str()),
                }
            }
            "reboot" => { self.term_print_line("Rebooting..."); arch::reboot(); }
            "poweroff" | "shutdown" | "off" | "halt" => { self.term_print_line("Power off..."); arch::halt_forever(); }
            _ => {
                let l = {
                    let mut w = BufWriter::new(&mut nb);
                    w.str(if ru { "Неизвестная команда: " } else { "Unknown command: " });
                    w.str(name);
                    w.str(if ru { " (help — список)" } else { " (try: help)" });
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&nb[..l]).unwrap_or(""));
            }
        }
    }

    fn exec_linux_bytes(&mut self, data: &[u8], name: &str) {
        let mut hdr = [0u8; 80];
        let hl = {
            let mut w = BufWriter::new(&mut hdr);
            w.str("[linux] running ");
            w.str(name);
            w.pos
        };
        self.term_print_line(core::str::from_utf8(&hdr[..hl]).unwrap_or(""));
        match crate::linux::run_elf(data, name) {
            Ok(res) => {
                if let Ok(s) = core::str::from_utf8(res.stdout) {
                    for line in s.lines() {
                        self.term_print_line(line);
                    }
                }
                let mut fb = [0u8; 80];
                let fl = {
                    let mut w = BufWriter::new(&mut fb);
                    w.str("[linux] exit=");
                    if res.exit_code < 0 {
                        w.byte(b'-');
                        w.u64((-res.exit_code) as u64);
                    } else {
                        w.u64(res.exit_code as u64);
                    }
                    w.str("  syscalls=");
                    w.u64(res.syscalls);
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&fb[..fl]).unwrap_or(""));
            }
            Err(e) => {
                let mut eb = [0u8; 96];
                let el = {
                    let mut w = BufWriter::new(&mut eb);
                    w.str("[linux] error: ");
                    w.str(e.as_str());
                    w.pos
                };
                self.term_print_line(core::str::from_utf8(&eb[..el]).unwrap_or(""));
            }
        }
    }

    fn draw_app_term(&mut self, x: usize, y: usize, w: usize, _accent: u32) {
        self.canvas.fill_rounded_rect_alpha(x + 8, y + 6, w - 16, 344, 10, 0x050814, 215);
        self.canvas.stroke_rounded_rect_alpha(x + 8, y + 6, w - 16, 344, 10, 0x22C55E, 90);
        let mut tb = [0u8; 2048];
        let n = self.term_len.min(2048);
        tb[..n].copy_from_slice(&self.term_buf[..n]);
        const MAXL: usize = 300;
        let mut starts = [0usize; MAXL];
        let mut lens = [0usize; MAXL];
        let mut count = 0usize;
        let mut i = 0usize;
        while i < n && count < MAXL {
            let line_start = i;
            while i < n && tb[i] != b'\n' { i += 1; }
            let line_len = i - line_start;
            if i < n && tb[i] == b'\n' { i += 1; }
            if line_len == 0 {
                if count < MAXL { starts[count] = line_start; lens[count] = 0; count += 1; }
                continue;
            }
            let mut off = 0usize;
            while off < line_len && count < MAXL {
                let mut take = (line_len - off).min(86);
                while take > 0 && off + take < line_len && (tb[line_start + off + take] & 0xC0) == 0x80 { take -= 1; }
                if take == 0 { break; }
                starts[count] = line_start + off;
                lens[count] = take;
                count += 1;
                off += take;
            }
        }
        let max_lines = 21usize;
        let first = count.saturating_sub(max_lines);
        let mut row = 0usize;
        for idx in first..count {
            let st = starts[idx];
            let len = lens[idx];
            let line = core::str::from_utf8(&tb[st..st + len]).unwrap_or("");
            self.canvas.draw_str(x + 18, y + 14 + row * 16, line, 0xCBD5E1, None, 1, 1);
            row += 1;
        }
        // Input row
        self.canvas.fill_rounded_rect_alpha(x + 8, y + 358, w - 16, 28, 8, 0xFFFFFF, 16);
        self.canvas.stroke_rounded_rect_alpha(x + 8, y + 358, w - 16, 28, 8, 0x22C55E, 120);
        self.canvas.draw_str_bold(x + 16, y + 367, TERM_PROMPT, 0x22C55E, 1, 1);
        let mut ib = [0u8; 64];
        let il = self.term_in_copy(&mut ib);
        let s = core::str::from_utf8(&ib[..il]).unwrap_or("");
        let ix = x + 16 + Canvas::text_width(TERM_PROMPT, 1);
        self.canvas.draw_str(ix, y + 367, s, 0xF1F5F9, None, 1, 1);
        if self.cursor_on {
            self.canvas.fill_rect(ix + Canvas::text_width(s, 1) + 1, y + 364, 2, 14, 0x22C55E);
        }
    }
}

#[inline]
fn rects_overlap(ax: i32, ay: i32, aw: i32, ah: i32, bx: i32, by: i32, bw: i32, bh: i32) -> bool {
    ax < bx + bw && ax + aw > bx && ay < by + bh && ay + ah > by
}

/// Basic US QWERTY -> Russian ЙЦУКЕН mapping when typing in Notepad in RU mode.
fn map_ru(c: u8) -> char {
    match c.to_ascii_lowercase() {
        b'q' => 'й', b'w' => 'ц', b'e' => 'у', b'r' => 'к', b't' => 'е', b'y' => 'н', b'u' => 'г',
        b'i' => 'ш', b'o' => 'щ', b'p' => 'з', b'[' => 'х', b']' => 'ъ',
        b'a' => 'ф', b's' => 'ы', b'd' => 'в', b'f' => 'а', b'g' => 'п', b'h' => 'р', b'j' => 'о',
        b'k' => 'л', b'l' => 'д', b';' => 'ж', b'\'' => 'э',
        b'z' => 'я', b'x' => 'ч', b'c' => 'с', b'v' => 'м', b'b' => 'и', b'n' => 'т', b'm' => 'ь',
        b',' => 'б', b'.' => 'ю',
        _ => c as char,
    }
}
