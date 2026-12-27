#![no_std]
#![no_main]

use core::ffi::c_void;
use core::panic::PanicInfo;

use common::config::{AccentTheme, BufWriter, Language, OsConfig};
use common::disk::{install_krabos, BlockDevice, InstallPayload, InstallPlan, InstallStats, SECTOR_SIZE};
use common::gfx::{aurora_pixel, Canvas};
use common::vmmouse;
use common::uefi::{
    init_gop, serial_init, serial_write_str, BlockIoProtocol, BootServices, Handle, InputKey,
    SystemTable, BLOCK_IO_PROTOCOL_GUID, BY_PROTOCOL, EFI_SUCCESS, RESET_COLD, RESET_SHUTDOWN,
    SCAN_DOWN, SCAN_ESC, SCAN_LEFT, SCAN_RIGHT, SCAN_UP,
};

static BOOTLOADER_EFI: &[u8] = include_bytes!(env!("KRABOS_BOOTLOADER_EFI"));
static KERNEL_BIN: &[u8] = include_bytes!(env!("KRABOS_KERNEL_BIN"));
static README_TXT: &[u8] = b"KrabOS 0.3 Aurora - Installed by KrabOS UEFI Installer\r\n\
\r\n\
Files:\r\n\
  \\EFI\\BOOT\\BOOTX64.EFI  - Custom KrabOS UEFI Bootloader\r\n\
  \\OS\\KERNEL.BIN          - Pure-Rust x86_64 Aurora GUI Kernel\r\n\
  \\OS\\OS.CFG              - Language, timezone, theme, disk config\r\n";

const MAX_W: usize = 1280;
const MAX_H: usize = 800;

#[repr(C, align(4096))]
struct FbBuf([u32; MAX_W * MAX_H]);

static mut BACKBUF: FbBuf = FbBuf([0; MAX_W * MAX_H]);
static mut WALLBUF: FbBuf = FbBuf([0; MAX_W * MAX_H]);

#[repr(C, align(4096))]
struct AlignedSector([u8; SECTOR_SIZE]);

struct UefiDisk {
    bio: *mut BlockIoProtocol,
    media_id: u32,
    total_sectors: u64,
    scratch: AlignedSector,
}

impl BlockDevice for UefiDisk {
    fn total_sectors(&self) -> u64 {
        self.total_sectors
    }

    fn read_sector(&mut self, lba: u64, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str> {
        let bio = unsafe { &mut *self.bio };
        let st = (bio.read_blocks)(
            self.bio,
            self.media_id,
            lba,
            SECTOR_SIZE,
            self.scratch.0.as_mut_ptr() as *mut c_void,
        );
        if st != EFI_SUCCESS {
            return Err("UEFI BlockIo read_blocks failed");
        }
        buf.copy_from_slice(&self.scratch.0);
        Ok(())
    }

    fn write_sector(&mut self, lba: u64, buf: &[u8; SECTOR_SIZE]) -> Result<(), &'static str> {
        self.scratch.0.copy_from_slice(buf);
        let bio = unsafe { &mut *self.bio };
        let st = (bio.write_blocks)(
            self.bio,
            self.media_id,
            lba,
            SECTOR_SIZE,
            self.scratch.0.as_ptr() as *const c_void,
        );
        if st != EFI_SUCCESS {
            return Err("UEFI BlockIo write_blocks failed");
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        let bio = unsafe { &mut *self.bio };
        let _ = (bio.flush_blocks)(self.bio);
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct DiskInfo {
    bio: *mut BlockIoProtocol,
    media_id: u32,
    total_sectors: u64,
    size_mb: u32,
    has_gpt: bool,
}

unsafe fn find_target_disks(bs: &BootServices, out: &mut [DiskInfo; 8]) -> usize {
    let mut handle_count = 0usize;
    let mut handles: *mut Handle = core::ptr::null_mut();
    let st = (bs.locate_handle_buffer)(
        BY_PROTOCOL,
        &BLOCK_IO_PROTOCOL_GUID,
        core::ptr::null(),
        &mut handle_count,
        &mut handles,
    );
    if st != EFI_SUCCESS || handles.is_null() {
        return 0;
    }

    let mut probe = AlignedSector([0; SECTOR_SIZE]);
    let mut found = 0usize;
    for i in 0..handle_count {
        if found >= out.len() {
            break;
        }
        let h = *handles.add(i);
        let mut bio_ptr: *mut c_void = core::ptr::null_mut();
        if (bs.handle_protocol)(h, &BLOCK_IO_PROTOCOL_GUID, &mut bio_ptr) != EFI_SUCCESS
            || bio_ptr.is_null()
        {
            continue;
        }
        let bio = bio_ptr as *mut BlockIoProtocol;
        let media = &*(*bio).media;
        if !media.media_present || media.logical_partition || media.read_only || media.block_size != 512 {
            continue;
        }
        let total_sectors = media.last_block.saturating_add(1);
        let size_mb = ((total_sectors * 512) / (1024 * 1024)) as u32;
        if size_mb < 44 {
            continue;
        }
        let mut has_gpt = false;
        if ((*bio).read_blocks)(bio, media.media_id, 1, SECTOR_SIZE, probe.0.as_mut_ptr() as *mut c_void) == EFI_SUCCESS {
            has_gpt = &probe.0[0..8] == b"EFI PART";
        }
        out[found] = DiskInfo {
            bio,
            media_id: media.media_id,
            total_sectors,
            size_mb,
            has_gpt,
        };
        found += 1;
    }
    let _ = (bs.free_pool)(handles as *mut c_void);
    found
}

fn cache_wallpaper(canvas: &Canvas, theme: AccentTheme) {
    let w = canvas.width().min(MAX_W);
    let h = canvas.height().min(MAX_H);
    let wp = unsafe { core::ptr::addr_of_mut!(WALLBUF.0) as *mut u32 };
    let bgr = canvas.fb.is_bgr != 0;
    for y in 0..h {
        for x in 0..w {
            let rgb = aurora_pixel(x, y, w, h, theme);
            let enc = if bgr {
                rgb & 0x00FF_FFFF
            } else {
                ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF)
            };
            unsafe { *wp.add(y * w + x) = enc };
        }
    }
}

fn blit_wallpaper(canvas: &mut Canvas) {
    if let Some(bb) = canvas.backbuf {
        let wp = unsafe { core::ptr::addr_of!(WALLBUF.0) as *const u32 };
        let count = canvas.width().min(MAX_W) * canvas.height().min(MAX_H);
        unsafe { core::ptr::copy_nonoverlapping(wp, bb, count) };
    } else {
        canvas.clear(0x0B1026);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Region,
    Account,
    Disks,
    Review,
    Done,
    Error,
}

struct Wizard {
    step: Step,
    field: usize,
    cfg: OsConfig,
    disk_idx: usize,
    split_mode: bool,
    esp_mb: u32,
    data_mb: u32,
    full_verify: bool,
    done_btn: usize,
    error_msg: &'static str,
    mouse_ok: bool,
    mouse_x: i32,
    mouse_y: i32,
    prev_left: bool,
}

impl Wizard {
    fn t<'a>(&self, en: &'a str, ru: &'a str) -> &'a str {
        if self.cfg.lang == Language::Ru { ru } else { en }
    }

    fn max_data_mb(&self, disk_mb: u32) -> u32 {
        disk_mb.saturating_sub(self.esp_mb + 6).min(128)
    }

    fn draw_shell(&self, canvas: &mut Canvas, active_step: usize, title: &str, subtitle: &str) -> (usize, usize, usize) {
        let accent = self.cfg.theme.rgb();
        let w = canvas.width();
        let h = canvas.height();
        blit_wallpaper(canvas);

        let cw = 820usize;
        let ch = 560usize;
        let px = w.saturating_sub(cw) / 2;
        let py = h.saturating_sub(ch) / 2;

        canvas.draw_glass_panel(px, py, cw, ch, 18, 0x0B1122, 188, 0xFFFFFF, 58, true);
        canvas.draw_crab_logo(px + 30, py + 24, 4, accent);
        canvas.draw_str_bold(px + 96, py + 26, title, 0xFFFFFF, 2, 2);
        canvas.draw_str(px + 96, py + 50, subtitle, 0xCBD5E1, None, 1, 1);

        // Top step indicator pills
        let steps: [&str; 4] = if self.cfg.lang == Language::Ru {
            ["1. Язык", "2. Профиль", "3. Диски", "4. Обзор"]
        } else {
            ["1. Region", "2. Profile", "3. Disks", "4. Review"]
        };
        let mut sx = px + cw - 392;
        for (i, lbl) in steps.iter().enumerate() {
            let active = i == active_step;
            let done = i < active_step;
            let fill = if active { accent } else if done { 0x10B981 } else { 0xFFFFFF };
            let alpha = if active { 75 } else if done { 50 } else { 18 };
            let fg = if active || done { 0xFFFFFF } else { 0x94A3B8 };
            canvas.fill_rounded_rect_alpha(sx, py + 32, 88, 26, 13, fill, alpha);
            canvas.stroke_rounded_rect_alpha(sx, py + 32, 88, 26, 13, fill, if active { 210 } else { 45 });
            canvas.draw_str(sx + 8, py + 41, lbl, fg, None, 1, 1);
            sx += 94;
        }
        canvas.fill_rect_alpha(px + 28, py + 78, cw - 56, 1, 0xFFFFFF, 35);
        (px, py, cw)
    }

    fn draw_row(
        &self,
        canvas: &mut Canvas,
        x: usize,
        y: usize,
        w: usize,
        active: bool,
        label: &str,
        value: &str,
        swatch: Option<u32>,
    ) {
        let accent = self.cfg.theme.rgb();
        let bg_a = if active { 54 } else { 14 };
        let bg_c = if active { accent } else { 0xFFFFFF };
        let br_a = if active { 220 } else { 32 };
        canvas.fill_rounded_rect_alpha(x, y, w, 46, 12, bg_c, bg_a);
        canvas.stroke_rounded_rect_alpha(x, y, w, 46, 12, if active { accent } else { 0xFFFFFF }, br_a);
        if active {
            canvas.fill_rounded_rect(x + 8, y + 12, 4, 22, 2, accent);
        }
        canvas.draw_str(x + 24, y + 19, label, if active { 0xFFFFFF } else { 0xCBD5E1 }, None, 1, 1);
        canvas.draw_str_bold(x + 270, y + 19, value, 0xFFFFFF, 1, 1);
        if let Some(c) = swatch {
            canvas.fill_rounded_rect(x + w - 64, y + 13, 46, 20, 10, c);
            canvas.stroke_rounded_rect_alpha(x + w - 64, y + 13, 46, 20, 10, 0xFFFFFF, 160);
        }
    }

    fn draw_button(&self, canvas: &mut Canvas, x: usize, y: usize, w: usize, label: &str, primary: bool, active: bool) {
        let accent = self.cfg.theme.rgb();
        if primary {
            canvas.fill_rounded_rect_alpha(x, y, w, 40, 12, accent, if active { 235 } else { 165 });
            canvas.stroke_rounded_rect_alpha(x, y, w, 40, 12, 0xFFFFFF, if active { 220 } else { 60 });
            let tx = x + w.saturating_sub(Canvas::text_width(label, 1)) / 2;
            canvas.draw_str_bold(tx, y + 16, label, 0x090D16, 1, 1);
        } else {
            canvas.fill_rounded_rect_alpha(x, y, w, 40, 12, 0xFFFFFF, if active { 42 } else { 18 });
            canvas.stroke_rounded_rect_alpha(x, y, w, 40, 12, 0xFFFFFF, if active { 180 } else { 50 });
            let tx = x + w.saturating_sub(Canvas::text_width(label, 1)) / 2;
            canvas.draw_str(tx, y + 16, label, 0xFFFFFF, None, 1, 1);
        }
    }

    fn draw_region(&self, canvas: &mut Canvas) {
        let (px, py, cw) = self.draw_shell(
            canvas,
            0,
            self.t("KrabOS 0.4 Setup", "Установка KrabOS 0.4"),
            self.t("Language, timezone & mouse-ready wizard", "Язык, пояс и управление мышью"),
        );

        let mut tz_buf = [0u8; 24];
        let mut tw = BufWriter::new(&mut tz_buf);
        tw.str("< UTC");
        if self.cfg.tz_offset_hours >= 0 {
            tw.byte(b'+');
            tw.u32(self.cfg.tz_offset_hours as u32);
        } else {
            tw.byte(b'-');
            tw.u32((-self.cfg.tz_offset_hours) as u32);
        }
        tw.str(" >");
        let tz_s = core::str::from_utf8(&tw.buf[..tw.pos]).unwrap_or("UTC+3");

        let lang_val = if self.cfg.lang == Language::Ru { "< Русский >" } else { "< English >" };
        let preset_val = if self.cfg.minimal_preset {
            self.t("< Minimal (low RAM) >", "< Минимум (мало ОЗУ) >")
        } else {
            self.t("< Desktop (full GUI) >", "< Рабочий стол (GUI) >")
        };

        self.draw_row(canvas, px + 36, py + 114, cw - 72, self.field == 0, self.t("System Language", "Язык системы"), lang_val, None);
        self.draw_row(canvas, px + 36, py + 174, cw - 72, self.field == 1, self.t("Timezone (RTC)", "Часовой пояс (RTC)"), tz_s, None);
        self.draw_row(canvas, px + 36, py + 234, cw - 72, self.field == 2, self.t("Startup Edition", "Профиль запуска"), preset_val, None);

        canvas.draw_glass_panel(px + 36, py + 310, cw - 72, 118, 14, 0x050814, 140, 0xFFFFFF, 28, false);
        canvas.draw_str_bold(px + 58, py + 332, self.t("What's new in KrabOS 0.3", "Что нового в KrabOS 0.3"), self.cfg.theme.rgb(), 1, 1);
        canvas.draw_str(px + 58, py + 358, self.t("• Fluent Aurora glassmorphism desktop + EN/RU Cyrillic font", "• Стеклянный дизайн Aurora + встроенный шрифт EN/RU"), 0xE2E8F0, None, 1, 1);
        canvas.draw_str(px + 58, py + 380, self.t("• Multi-partition GPT installer (ESP + optional KRAB_DATA)", "• Установка с выбором дисков и разделов (ESP + KRAB_DATA)"), 0xE2E8F0, None, 1, 1);
        canvas.draw_str(px + 58, py + 402, self.t("• Seamless VMware vmmouse, PCI, RTC, AHCI SATA & FAT32 R/W", "• Свои драйверы: vmmouse, PS/2, PCI, RTC, AHCI и FAT32"), 0xCBD5E1, None, 1, 1);

        self.draw_button(canvas, px + cw - 236, py + 480, 200, self.t("Next  →", "Далее  →"), true, self.field == 3);
        canvas.draw_str(
            px + 36,
            py + 494,
            if self.mouse_ok {
                self.t("Mouse active! Click or use ↑/↓/←/→/Enter", "Мышь работает! Кликай или ↑/↓/←/→/Enter")
            } else {
                self.t("↑/↓ select  •  ←/→ change  •  Enter next", "↑/↓ выбор  •  ←/→ изменить  •  Enter далее")
            },
            0x94A3B8,
            None,
            1,
            1,
        );
        if self.mouse_ok {
            canvas.draw_cursor(self.mouse_x.max(0) as usize, self.mouse_y.max(0) as usize, self.cfg.theme.rgb());
        }
        canvas.present();
    }

    fn draw_account(&self, canvas: &mut Canvas) {
        let (px, py, cw) = self.draw_shell(
            canvas,
            1,
            self.t("Profile & Theme", "Профиль и оформление"),
            self.t("Choose your username, PC name and Aurora accent", "Задай имя пользователя, ПК и тему Aurora"),
        );

        let mut hbuf = [0u8; 40];
        let mut hw = BufWriter::new(&mut hbuf);
        hw.str(self.cfg.hostname());
        if self.field == 0 { hw.byte(b'_'); }
        let hs = core::str::from_utf8(&hw.buf[..hw.pos]).unwrap_or("");

        let mut ubuf = [0u8; 40];
        let mut uw = BufWriter::new(&mut ubuf);
        uw.str(self.cfg.username());
        if self.field == 1 { uw.byte(b'_'); }
        let us = core::str::from_utf8(&uw.buf[..uw.pos]).unwrap_or("");

        let mut tbuf = [0u8; 24];
        let mut tw = BufWriter::new(&mut tbuf);
        tw.str("< ");
        tw.u32(self.cfg.boot_timeout_secs as u32);
        tw.str(self.t(" sec >", " сек >"));
        let ts = core::str::from_utf8(&tw.buf[..tw.pos]).unwrap_or("");

        let mut thbuf = [0u8; 32];
        let mut thw = BufWriter::new(&mut thbuf);
        thw.str("< ");
        thw.str(self.cfg.theme.label());
        thw.str(" >");
        let ths = core::str::from_utf8(&thw.buf[..thw.pos]).unwrap_or("");

        self.draw_row(canvas, px + 36, py + 114, cw - 72, self.field == 0, self.t("Computer Name", "Имя компьютера"), hs, None);
        self.draw_row(canvas, px + 36, py + 174, cw - 72, self.field == 1, self.t("Username", "Имя пользователя"), us, None);
        self.draw_row(canvas, px + 36, py + 234, cw - 72, self.field == 2, self.t("Aurora Theme", "Тема оформления"), ths, Some(self.cfg.theme.rgb()));
        self.draw_row(canvas, px + 36, py + 294, cw - 72, self.field == 3, self.t("Boot Menu Timeout", "Таймаут загрузчика"), ts, None);

        // Theme preview swatches strip
        canvas.draw_str(px + 36, py + 368, self.t("Live Aurora palette:", "Палитра темы:"), 0x94A3B8, None, 1, 1);
        for (i, t) in AccentTheme::ALL.iter().enumerate() {
            let sx = px + 36 + i * 190;
            let sel = self.cfg.theme == *t;
            canvas.fill_rounded_rect_alpha(sx, py + 390, 178, 42, 12, t.rgb(), if sel { 220 } else { 90 });
            canvas.stroke_rounded_rect_alpha(sx, py + 390, 178, 42, 12, 0xFFFFFF, if sel { 240 } else { 55 });
            canvas.draw_str_bold(sx + 14, py + 407, t.label(), 0x090D16, 1, 1);
        }

        self.draw_button(canvas, px + 36, py + 480, 160, self.t("←  Back", "←  Назад"), false, false);
        self.draw_button(canvas, px + cw - 236, py + 480, 200, self.t("Next  →", "Далее  →"), true, self.field == 4);
        if self.mouse_ok {
            canvas.draw_cursor(self.mouse_x.max(0) as usize, self.mouse_y.max(0) as usize, self.cfg.theme.rgb());
        }
        canvas.present();
    }

    fn draw_disks(&self, canvas: &mut Canvas, disks: &[DiskInfo]) {
        let (px, py, cw) = self.draw_shell(
            canvas,
            2,
            self.t("Disks & Partitions", "Диски и разделы"),
            self.t("Select target drive and GPT/FAT32 partition layout", "Выбери диск и схему разделов GPT/FAT32"),
        );

        if disks.is_empty() {
            canvas.draw_str_bold(
                px + 40,
                py + 150,
                self.t("No writable disk found (>= 44 MiB)!", "Не найден диск для записи (>= 44 МБ)!"),
                0xF87171,
                1,
                2,
            );
            canvas.draw_str(
                px + 40,
                py + 200,
                self.t("Add a virtual SATA/NVMe disk in VMware and reboot.", "Добавь виртуальный диск SATA/NVMe в VMware и перезагрузись."),
                0xCBD5E1,
                None,
                1,
                1,
            );
            canvas.present();
            return;
        }

        let d = disks[self.disk_idx];
        let mut dbuf = [0u8; 64];
        let mut dw = BufWriter::new(&mut dbuf);
        dw.str("< Disk #");
        dw.u32(self.disk_idx as u32);
        dw.str(": ");
        dw.u32(d.size_mb);
        dw.str(" MiB  ");
        dw.str(if d.has_gpt { "[GPT]" } else { "[EMPTY]" });
        dw.str(" >");
        let ds = core::str::from_utf8(&dw.buf[..dw.pos]).unwrap_or("");

        let mode_s = if self.split_mode {
            self.t("< Split: ESP + DATA >", "< 2 раздела: ESP + DATA >")
        } else {
            self.t("< Single EFI Partition >", "< 1 раздел: только ESP >")
        };

        let mut ebuf = [0u8; 32];
        let mut ew = BufWriter::new(&mut ebuf);
        ew.str("< ");
        ew.u32(self.esp_mb);
        ew.str(" MiB >");
        let es = core::str::from_utf8(&ew.buf[..ew.pos]).unwrap_or("");

        let mut databuf = [0u8; 32];
        let mut daw = BufWriter::new(&mut databuf);
        if self.split_mode && self.max_data_mb(d.size_mb) >= 44 {
            daw.str("< ");
            daw.u32(self.data_mb);
            daw.str(" MiB >");
        } else {
            daw.str(self.t("(disabled)", "(выключен)"));
        }
        let das = core::str::from_utf8(&daw.buf[..daw.pos]).unwrap_or("");

        let ver_s = if self.full_verify {
            self.t("< Full CRC32 + Readback >", "< Полная проверка CRC32 >")
        } else {
            self.t("< Quick GPT + FAT32 >", "< Быстрый формат >")
        };

        self.draw_row(canvas, px + 36, py + 100, cw - 72, self.field == 0, self.t("Target Disk", "Целевой диск"), ds, None);
        self.draw_row(canvas, px + 36, py + 154, cw - 72, self.field == 1, self.t("Partition Scheme", "Схема разделов"), mode_s, None);
        self.draw_row(canvas, px + 36, py + 208, cw - 72, self.field == 2, self.t("ESP Size (KRABOS_ESP)", "Размер ESP (система)"), es, None);
        self.draw_row(canvas, px + 36, py + 262, cw - 72, self.field == 3, self.t("Data Size (KRAB_DATA)", "Раздел данных DATA"), das, None);
        self.draw_row(canvas, px + 36, py + 316, cw - 72, self.field == 4, self.t("Format Verify", "Режим проверки"), ver_s, None);

        // Visual proportional GPT partition map bar
        let bar_x = px + 36;
        let bar_y = py + 390;
        let bar_w = cw - 72;
        canvas.draw_str_bold(bar_x, bar_y - 18, self.t("GPT Partition Map Preview:", "Карта разделов GPT:"), 0xCBD5E1, 1, 1);
        canvas.fill_rounded_rect_alpha(bar_x, bar_y, bar_w, 46, 12, 0x050814, 200);
        canvas.stroke_rounded_rect_alpha(bar_x, bar_y, bar_w, 46, 12, 0xFFFFFF, 40);

        let total = d.size_mb.max(1);
        let esp_w = ((bar_w * self.esp_mb as usize) / total as usize).max(120).min(bar_w - 20);
        canvas.fill_rounded_rect(bar_x + 4, bar_y + 4, esp_w - 6, 38, 10, self.cfg.theme.rgb());
        canvas.draw_str_bold(bar_x + 14, bar_y + 18, "ESP FAT32", 0x090D16, 1, 1);

        let active_data = if self.split_mode && self.max_data_mb(d.size_mb) >= 44 { self.data_mb } else { 0 };
        if active_data > 0 {
            let rem_w = bar_w.saturating_sub(esp_w + 8);
            let dw_px = ((bar_w * active_data as usize) / total as usize).max(110).min(rem_w);
            canvas.fill_rounded_rect(bar_x + esp_w + 2, bar_y + 4, dw_px, 38, 10, 0x34D399);
            canvas.draw_str_bold(bar_x + esp_w + 12, bar_y + 18, "DATA FAT32", 0x090D16, 1, 1);
        }

        self.draw_button(canvas, px + 36, py + 480, 160, self.t("←  Back", "←  Назад"), false, false);
        self.draw_button(canvas, px + cw - 236, py + 480, 200, self.t("Review  →", "Обзор  →"), true, self.field == 5);
        if self.mouse_ok {
            canvas.draw_cursor(self.mouse_x.max(0) as usize, self.mouse_y.max(0) as usize, self.cfg.theme.rgb());
        }
        canvas.present();
    }

    fn draw_review(&self, canvas: &mut Canvas, disk: DiskInfo) {
        let (px, py, cw) = self.draw_shell(
            canvas,
            3,
            self.t("Ready to Install", "Готово к установке"),
            self.t("Confirm settings before partitioning the disk", "Проверь параметры перед разметкой диска"),
        );

        let active_data = if self.split_mode && self.max_data_mb(disk.size_mb) >= 44 { self.data_mb } else { 0 };
        canvas.draw_glass_panel(px + 36, py + 106, cw - 72, 286, 14, 0x050814, 155, 0xFFFFFF, 32, false);

        let mut buf = [0u8; 96];
        let mut y = py + 128;

        let mut w = BufWriter::new(&mut buf);
        w.str(self.t("Language / TZ:   ", "Язык / Пояс:     "));
        w.str(self.cfg.lang.label());
        w.str("  •  UTC");
        if self.cfg.tz_offset_hours >= 0 { w.byte(b'+'); w.u32(self.cfg.tz_offset_hours as u32); }
        else { w.byte(b'-'); w.u32((-self.cfg.tz_offset_hours) as u32); }
        canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None, 1, 1);
        y += 28;

        let mut w = BufWriter::new(&mut buf);
        w.str(self.t("Profile / Theme: ", "Профиль / Тема:  "));
        w.str(self.cfg.username());
        w.str("@");
        w.str(self.cfg.hostname());
        w.str("  •  ");
        w.str(self.cfg.theme.label());
        canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None, 1, 1);
        y += 28;

        let mut w = BufWriter::new(&mut buf);
        w.str(self.t("Target Disk:     ", "Целевой диск:    "));
        w.str("Disk #");
        w.u32(self.disk_idx as u32);
        w.str(" (");
        w.u32(disk.size_mb);
        w.str(" MiB)");
        canvas.draw_str_bold(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xFBBF24, 1, 1);
        y += 34;

        canvas.draw_str(px + 58, y, self.t("1. LBA 0..33     Protective MBR + Primary GPT (CRC32)", "1. LBA 0..33     Protective MBR + Primary GPT (CRC32)"), 0xCBD5E1, None, 1, 1);
        y += 24;
        let mut w = BufWriter::new(&mut buf);
        w.str("2. KRABOS_ESP    FAT32 EFI System  (");
        w.u32(self.esp_mb);
        w.str(" MiB)");
        canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), self.cfg.theme.rgb(), None, 1, 1);
        y += 24;
        if active_data > 0 {
            let mut w = BufWriter::new(&mut buf);
            w.str("3. KRAB_DATA     FAT32 Basic Data  (");
            w.u32(active_data);
            w.str(" MiB)");
            canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0x34D399, None, 1, 1);
            y += 24;
        }
        canvas.draw_str(px + 58, y, self.t("• Writes BOOTX64.EFI + KERNEL.BIN + OS.CFG + Backup GPT", "• Запишет BOOTX64.EFI + KERNEL.BIN + OS.CFG + Backup GPT"), 0xCBD5E1, None, 1, 1);

        canvas.fill_rounded_rect_alpha(px + 36, py + 410, cw - 72, 42, 12, 0xEF4444, 48);
        canvas.stroke_rounded_rect_alpha(px + 36, py + 410, cw - 72, 42, 12, 0xEF4444, 180);
        canvas.draw_str_bold(
            px + 58,
            py + 427,
            self.t("WARNING: All existing data on the selected disk will be erased!", "ВНИМАНИЕ: Все данные на выбранном диске будут удалены!"),
            0xFEE2E2,
            1,
            1,
        );

        self.draw_button(canvas, px + 36, py + 480, 160, self.t("←  Back", "←  Назад"), false, false);
        self.draw_button(canvas, px + cw - 276, py + 480, 240, self.t("Install KrabOS 0.4", "Установить KrabOS 0.4"), true, true);
        if self.mouse_ok {
            canvas.draw_cursor(self.mouse_x.max(0) as usize, self.mouse_y.max(0) as usize, self.cfg.theme.rgb());
        }
        canvas.present();
    }

    fn draw_done(&self, canvas: &mut Canvas, stats: &InstallStats) {
        let (px, py, cw) = self.draw_shell(
            canvas,
            4,
            self.t("Installation Complete!", "Установка завершена!"),
            self.t("KrabOS 0.3 Aurora is ready to boot from disk", "KrabOS 0.3 Aurora готова к запуску с диска"),
        );
        canvas.draw_glass_panel(px + 36, py + 114, cw - 72, 236, 14, 0x050814, 155, 0x34D399, 150, false);

        let mut buf = [0u8; 96];
        let mut y = py + 140;
        let mut w = BufWriter::new(&mut buf);
        w.str(self.t("✓ GPT Partitions: ", "✓ Разделов GPT:   "));
        w.u32(stats.partition_count);
        w.str("  •  ESP: ");
        w.u32(stats.esp_mb);
        w.str(" MiB");
        if stats.data_mb > 0 {
            w.str("  •  DATA: ");
            w.u32(stats.data_mb);
            w.str(" MiB");
        }
        canvas.draw_str_bold(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0x34D399, 1, 1);
        y += 30;

        let mut w = BufWriter::new(&mut buf);
        w.str("✓ Bootloader: ");
        w.u32(stats.bootloader_bytes as u32);
        w.str(" B  •  Kernel: ");
        w.u32(stats.kernel_bytes as u32);
        w.str(" B");
        canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None, 1, 1);
        y += 28;

        let mut w = BufWriter::new(&mut buf);
        w.str("✓ GPT CRC32: 0x");
        w.hex64(stats.gpt_crc32 as u64, 8);
        w.str("  •  OS.CFG: ");
        w.str(self.cfg.username());
        w.str("@");
        w.str(self.cfg.hostname());
        canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), self.cfg.theme.rgb(), None, 1, 1);
        y += 34;

        canvas.draw_str(
            px + 58,
            y,
            self.t("Disconnect the installer ISO in VMware, then reboot!", "Отключи ISO в настройках VMware и перезагрузи ВМ!"),
            0xFBBF24,
            None,
            1,
            1,
        );

        self.draw_button(canvas, px + 36, py + 410, 340, self.t("Restart VM", "Перезагрузить ВМ"), self.done_btn == 0, self.done_btn == 0);
        self.draw_button(canvas, px + cw - 376, py + 410, 340, self.t("Power Off", "Выключить питание"), self.done_btn == 1, self.done_btn == 1);
        if self.mouse_ok {
            canvas.draw_cursor(self.mouse_x.max(0) as usize, self.mouse_y.max(0) as usize, self.cfg.theme.rgb());
        }
        canvas.present();
    }

    fn draw_error(&self, canvas: &mut Canvas) {
        let (px, py, _cw) = self.draw_shell(canvas, 3, self.t("Install Error", "Ошибка установки"), "");
        canvas.draw_str_bold(px + 44, py + 180, self.error_msg, 0xF87171, 1, 2);
        canvas.draw_str(px + 44, py + 240, self.t("Press Enter to go back, Esc to power off.", "Enter — назад, Esc — выключить."), 0xCBD5E1, None, 1, 1);
        canvas.present();
    }

    fn redraw(&self, canvas: &mut Canvas, disks: &[DiskInfo], stats: &InstallStats) {
        match self.step {
            Step::Region => self.draw_region(canvas),
            Step::Account => self.draw_account(canvas),
            Step::Disks => self.draw_disks(canvas, disks),
            Step::Review => self.draw_review(canvas, disks[self.disk_idx]),
            Step::Done => self.draw_done(canvas, stats),
            Step::Error => self.draw_error(canvas),
        }
    }
}

fn edit_char(buf: &mut [u8; 32], len: &mut usize, ch: u8) {
    if *len < 20 && (ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_') {
        buf[*len] = ch;
        *len += 1;
    }
}

#[no_mangle]
pub extern "efiapi" fn efi_main(_image_handle: Handle, system_table: *mut SystemTable) -> usize {
    serial_init();
    serial_write_str("\n[INSTALLER] KrabOS 0.3 Aurora UEFI Installer started\n");

    let st = unsafe { &*system_table };
    let bs = unsafe { &*st.boot_services };
    let rt = unsafe { &*st.runtime_services };
    let _ = (bs.set_watchdog_timer)(0, 0, 0, core::ptr::null());

    let Some((_gop, fb)) = (unsafe { init_gop(bs) }) else {
        serial_write_str("[INSTALLER] FATAL: GOP unavailable\n");
        loop { unsafe { core::arch::asm!("hlt") }; }
    };
    let mut canvas = if (fb.width as usize) <= MAX_W && (fb.height as usize) <= MAX_H {
        Canvas::with_backbuffer(fb, unsafe { core::ptr::addr_of_mut!(BACKBUF.0) as *mut u32 })
    } else {
        Canvas::new(fb)
    };

    let mut disks = [DiskInfo { bio: core::ptr::null_mut(), media_id: 0, total_sectors: 0, size_mb: 0, has_gpt: false }; 8];
    let num_disks = unsafe { find_target_disks(bs, &mut disks) };
    let active_disks = &disks[..num_disks];

    {
        let mut sbuf = [0u8; 64];
        let mut sw = BufWriter::new(&mut sbuf);
        sw.str("[INSTALLER] Writable disks found: ");
        sw.u32(num_disks as u32);
        sw.byte(b'\n');
        serial_write_str(core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""));
    }

    let mouse_ok = unsafe { vmmouse::init() };
    serial_write_str(if mouse_ok {
        "[INSTALLER] Mouse: VMware vmmouse active!\n"
    } else {
        "[INSTALLER] Mouse: keyboard-only fallback\n"
    });

    let mut wiz = Wizard {
        step: Step::Region,
        field: 0,
        cfg: OsConfig::default_config(),
        disk_idx: 0,
        split_mode: num_disks > 0 && active_disks[0].size_mb >= 160,
        esp_mb: 64,
        data_mb: 128,
        full_verify: true,
        done_btn: 0,
        error_msg: "",
        mouse_ok,
        mouse_x: (fb.width / 2) as i32,
        mouse_y: (fb.height / 2) as i32,
        prev_left: false,
    };
    if num_disks > 0 {
        let max_d = wiz.max_data_mb(active_disks[0].size_mb);
        wiz.data_mb = wiz.data_mb.min(max_d);
    }

    let mut stats = InstallStats {
        esp_mb: 0,
        data_mb: 0,
        clusters: 0,
        bootloader_bytes: 0,
        kernel_bytes: 0,
        cfg_bytes: 0,
        gpt_crc32: 0,
        partition_count: 0,
    };

    cache_wallpaper(&canvas, wiz.cfg.theme);
    wiz.redraw(&mut canvas, active_disks, &stats);
    serial_write_str("[INSTALLER] 5-step Aurora wizard UI ready\n");

    let run_install = |wiz: &mut Wizard, canvas: &mut Canvas, stats: &mut InstallStats| {
        let target = active_disks[wiz.disk_idx];
        wiz.cfg.installed_disk_mb = target.size_mb;
        let active_data = if wiz.split_mode && wiz.max_data_mb(target.size_mb) >= 44 {
            wiz.data_mb
        } else {
            0
        };
        let mut uefi_disk = UefiDisk {
            bio: target.bio,
            media_id: target.media_id,
            total_sectors: target.total_sectors,
            scratch: AlignedSector([0; SECTOR_SIZE]),
        };
        let payload = InstallPayload {
            bootloader_efi: BOOTLOADER_EFI,
            kernel_bin: KERNEL_BIN,
            config: &wiz.cfg,
            readme: README_TXT,
            plan: InstallPlan {
                esp_mb: wiz.esp_mb,
                data_mb: active_data,
                full_verify: wiz.full_verify,
            },
        };
        serial_write_str("[INSTALLER] Starting multi-partition GPT/FAT32 install...\n");
        let res = install_krabos(&mut uefi_disk, &payload, |pct, msg| {
            let (px, py, cw) = wiz.draw_shell(
                canvas,
                4,
                wiz.t("Installing KrabOS 0.4...", "Установка KrabOS 0.4..."),
                wiz.t("Do not power off your VM", "Не выключай виртуальную машину"),
            );
            canvas.draw_glass_panel(px + 44, py + 150, cw - 88, 170, 16, 0x050814, 150, 0xFFFFFF, 30, false);
            canvas.draw_str_bold(px + 72, py + 184, msg, 0xFFFFFF, 1, 1);
            canvas.draw_progress(px + 72, py + 224, cw - 144, 22, pct, wiz.cfg.theme.rgb());
            let mut pbuf = [0u8; 16];
            let mut pw = BufWriter::new(&mut pbuf);
            pw.u32(pct as u32);
            pw.byte(b'%');
            canvas.draw_str_bold(px + 72, py + 266, core::str::from_utf8(&pw.buf[..pw.pos]).unwrap_or(""), wiz.cfg.theme.rgb(), 1, 2);
            canvas.present();
        });
        match res {
            Ok(s) => {
                *stats = s;
                serial_write_str("[INSTALLER] Install complete and verified!\n");
                wiz.step = Step::Done;
            }
            Err(e) => {
                serial_write_str("[INSTALLER] FAILED: ");
                serial_write_str(e);
                serial_write_str("\n");
                wiz.error_msg = e;
                wiz.step = Step::Error;
            }
        }
    };

    loop {
        let mut need_redraw = false;

        // Poll VMware vmmouse for click/move control right inside the UEFI Installer
        if wiz.mouse_ok {
            let mx = canvas.width() as i32 - 1;
            let my = canvas.height() as i32 - 1;
            let mut clicked = false;
            for _ in 0..8 {
                match unsafe { vmmouse::poll(mx, my) } {
                    Ok(Some(ev)) => {
                        if ev.x != wiz.mouse_x || ev.y != wiz.mouse_y {
                            wiz.mouse_x = ev.x;
                            wiz.mouse_y = ev.y;
                            need_redraw = true;
                        }
                        if ev.left && !wiz.prev_left {
                            clicked = true;
                        }
                        wiz.prev_left = ev.left;
                    }
                    Ok(None) => break,
                    Err(()) => {
                        wiz.mouse_ok = false;
                        break;
                    }
                }
            }
            if clicked {
                let cw = 820i32;
                let ch = 560i32;
                let px = (canvas.width() as i32 - cw) / 2;
                let py = (canvas.height() as i32 - ch) / 2;
                let rx = wiz.mouse_x - px;
                let ry = wiz.mouse_y - py;
                need_redraw = true;

                // Top step pills click jump
                if ry >= 32 && ry <= 58 && !matches!(wiz.step, Step::Done | Step::Error) {
                    let s0 = cw - 392;
                    if rx >= s0 && rx < s0 + 88 { wiz.step = Step::Region; wiz.field = 0; }
                    else if rx >= s0 + 94 && rx < s0 + 182 { wiz.step = Step::Account; wiz.field = 0; }
                    else if rx >= s0 + 188 && rx < s0 + 276 { wiz.step = Step::Disks; wiz.field = 0; }
                    else if rx >= s0 + 282 && rx < s0 + 370 && !active_disks.is_empty() { wiz.step = Step::Review; }
                } else {
                    match wiz.step {
                        Step::Region => {
                            if ry >= 114 && ry <= 160 {
                                wiz.field = 0;
                                wiz.cfg.lang = wiz.cfg.lang.toggle();
                                wiz.cfg.tz_offset_hours = if wiz.cfg.lang == Language::Ru { 3 } else { 0 };
                            } else if ry >= 174 && ry <= 220 {
                                wiz.field = 1;
                                if rx < cw / 2 { wiz.cfg.tz_offset_hours = (wiz.cfg.tz_offset_hours - 1).max(-12); }
                                else { wiz.cfg.tz_offset_hours = (wiz.cfg.tz_offset_hours + 1).min(14); }
                            } else if ry >= 234 && ry <= 280 {
                                wiz.field = 2;
                                wiz.cfg.minimal_preset = !wiz.cfg.minimal_preset;
                            } else if ry >= 480 && ry <= 520 && rx >= cw - 236 && rx <= cw - 36 {
                                wiz.step = Step::Account; wiz.field = 4;
                            }
                        }
                        Step::Account => {
                            if ry >= 114 && ry <= 160 { wiz.field = 0; }
                            else if ry >= 174 && ry <= 220 { wiz.field = 1; }
                            else if ry >= 234 && ry <= 280 {
                                wiz.field = 2;
                                wiz.cfg.theme = wiz.cfg.theme.next();
                                cache_wallpaper(&canvas, wiz.cfg.theme);
                            } else if ry >= 294 && ry <= 340 {
                                wiz.field = 3;
                                if rx < cw / 2 { wiz.cfg.boot_timeout_secs = wiz.cfg.boot_timeout_secs.saturating_sub(1).max(1); }
                                else { wiz.cfg.boot_timeout_secs = (wiz.cfg.boot_timeout_secs + 1).min(30); }
                            } else if ry >= 390 && ry <= 432 {
                                for (i, t) in AccentTheme::ALL.iter().enumerate() {
                                    let sx = 36 + i as i32 * 190;
                                    if rx >= sx && rx <= sx + 178 {
                                        wiz.cfg.theme = *t;
                                        cache_wallpaper(&canvas, wiz.cfg.theme);
                                        break;
                                    }
                                }
                            } else if ry >= 480 && ry <= 520 {
                                if rx >= 36 && rx <= 196 { wiz.step = Step::Region; wiz.field = 0; }
                                else if rx >= cw - 236 && rx <= cw - 36 { wiz.step = Step::Disks; wiz.field = 5; }
                            }
                        }
                        Step::Disks if !active_disks.is_empty() => {
                            let disk_mb = active_disks[wiz.disk_idx].size_mb;
                            if ry >= 100 && ry <= 146 {
                                wiz.field = 0;
                                wiz.disk_idx = (wiz.disk_idx + 1) % num_disks;
                            } else if ry >= 154 && ry <= 200 {
                                wiz.field = 1;
                                wiz.split_mode = !wiz.split_mode;
                            } else if ry >= 208 && ry <= 254 {
                                wiz.field = 2;
                                if rx < cw / 2 { wiz.esp_mb = wiz.esp_mb.saturating_sub(16).max(48); }
                                else { wiz.esp_mb = (wiz.esp_mb + 16).min(128).min(disk_mb.saturating_sub(4)); }
                            } else if ry >= 262 && ry <= 308 && wiz.split_mode {
                                wiz.field = 3;
                                let md = wiz.max_data_mb(disk_mb);
                                if rx < cw / 2 { wiz.data_mb = wiz.data_mb.saturating_sub(16).max(48); }
                                else if md >= 48 { wiz.data_mb = (wiz.data_mb + 16).min(md); }
                            } else if ry >= 316 && ry <= 362 {
                                wiz.field = 4;
                                wiz.full_verify = !wiz.full_verify;
                            } else if ry >= 480 && ry <= 520 {
                                if rx >= 36 && rx <= 196 { wiz.step = Step::Account; wiz.field = 4; }
                                else if rx >= cw - 236 && rx <= cw - 36 {
                                    let md = wiz.max_data_mb(active_disks[wiz.disk_idx].size_mb);
                                    if wiz.data_mb > md { wiz.data_mb = md; }
                                    wiz.step = Step::Review;
                                }
                            }
                        }
                        Step::Review => {
                            if ry >= 480 && ry <= 520 {
                                if rx >= 36 && rx <= 196 { wiz.step = Step::Disks; wiz.field = 5; }
                                else if rx >= cw - 276 && rx <= cw - 36 {
                                    run_install(&mut wiz, &mut canvas, &mut stats);
                                }
                            }
                        }
                        Step::Done => {
                            if ry >= 410 && ry <= 450 {
                                if rx >= 36 && rx <= 376 {
                                    (rt.reset_system)(RESET_COLD, EFI_SUCCESS, 0, core::ptr::null());
                                } else if rx >= cw - 376 && rx <= cw - 36 {
                                    (rt.reset_system)(RESET_SHUTDOWN, EFI_SUCCESS, 0, core::ptr::null());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        let mut key = InputKey { scan_code: 0, unicode_char: 0 };
        let con_in = unsafe { &mut *st.con_in };
        if (con_in.read_key_stroke)(con_in, &mut key) != EFI_SUCCESS {
            if need_redraw {
                wiz.redraw(&mut canvas, active_disks, &stats);
            }
            let _ = (bs.stall)(16_000);
            continue;
        }
        need_redraw = true;

        match wiz.step {
            Step::Region => match (key.scan_code, key.unicode_char) {
                (SCAN_UP, _) => wiz.field = if wiz.field == 0 { 3 } else { wiz.field - 1 },
                (SCAN_DOWN, _) | (_, 0x09) => wiz.field = (wiz.field + 1) % 4,
                (SCAN_LEFT, _) => match wiz.field {
                    0 => {
                        wiz.cfg.lang = wiz.cfg.lang.toggle();
                        wiz.cfg.tz_offset_hours = if wiz.cfg.lang == Language::Ru { 3 } else { 0 };
                    }
                    1 => wiz.cfg.tz_offset_hours = (wiz.cfg.tz_offset_hours - 1).max(-12),
                    2 => wiz.cfg.minimal_preset = !wiz.cfg.minimal_preset,
                    _ => {}
                },
                (SCAN_RIGHT, _) => match wiz.field {
                    0 => {
                        wiz.cfg.lang = wiz.cfg.lang.toggle();
                        wiz.cfg.tz_offset_hours = if wiz.cfg.lang == Language::Ru { 3 } else { 0 };
                    }
                    1 => wiz.cfg.tz_offset_hours = (wiz.cfg.tz_offset_hours + 1).min(14),
                    2 => wiz.cfg.minimal_preset = !wiz.cfg.minimal_preset,
                    _ => {}
                },
                (_, 0x0D) | (_, 0x0A) => {
                    wiz.step = Step::Account;
                    wiz.field = 4;
                }
                _ => {}
            },
            Step::Account => match (key.scan_code, key.unicode_char) {
                (SCAN_ESC, _) => { wiz.step = Step::Region; wiz.field = 0; }
                (SCAN_UP, _) => wiz.field = if wiz.field == 0 { 4 } else { wiz.field - 1 },
                (SCAN_DOWN, _) | (_, 0x09) => wiz.field = (wiz.field + 1) % 5,
                (SCAN_LEFT, _) => match wiz.field {
                    2 => {
                        let i = AccentTheme::ALL.iter().position(|&t| t == wiz.cfg.theme).unwrap_or(0);
                        wiz.cfg.theme = AccentTheme::ALL[(i + 3) % 4];
                        cache_wallpaper(&canvas, wiz.cfg.theme);
                    }
                    3 => wiz.cfg.boot_timeout_secs = wiz.cfg.boot_timeout_secs.saturating_sub(1).max(1),
                    _ => {}
                },
                (SCAN_RIGHT, _) => match wiz.field {
                    2 => {
                        wiz.cfg.theme = wiz.cfg.theme.next();
                        cache_wallpaper(&canvas, wiz.cfg.theme);
                    }
                    3 => wiz.cfg.boot_timeout_secs = (wiz.cfg.boot_timeout_secs + 1).min(30),
                    _ => {}
                },
                (_, 0x08) => match wiz.field {
                    0 if wiz.cfg.hostname_len > 1 => wiz.cfg.hostname_len -= 1,
                    1 if wiz.cfg.username_len > 1 => wiz.cfg.username_len -= 1,
                    _ => {}
                },
                (_, 0x0D) | (_, 0x0A) => {
                    wiz.step = Step::Disks;
                    wiz.field = 5;
                }
                (_, ch) if ch >= 0x20 && ch <= 0x7E => match wiz.field {
                    0 => edit_char(&mut wiz.cfg.hostname, &mut wiz.cfg.hostname_len, ch as u8),
                    1 => edit_char(&mut wiz.cfg.username, &mut wiz.cfg.username_len, ch as u8),
                    _ => {}
                },
                _ => {}
            },
            Step::Disks => {
                if active_disks.is_empty() {
                    if key.scan_code == SCAN_ESC {
                        (rt.reset_system)(RESET_SHUTDOWN, EFI_SUCCESS, 0, core::ptr::null());
                    }
                    continue;
                }
                let disk_mb = active_disks[wiz.disk_idx].size_mb;
                match (key.scan_code, key.unicode_char) {
                    (SCAN_ESC, _) => { wiz.step = Step::Account; wiz.field = 4; }
                    (SCAN_UP, _) => wiz.field = if wiz.field == 0 { 5 } else { wiz.field - 1 },
                    (SCAN_DOWN, _) | (_, 0x09) => wiz.field = (wiz.field + 1) % 6,
                    (SCAN_LEFT, _) => match wiz.field {
                        0 => wiz.disk_idx = if wiz.disk_idx == 0 { num_disks - 1 } else { wiz.disk_idx - 1 },
                        1 => wiz.split_mode = !wiz.split_mode,
                        2 => wiz.esp_mb = wiz.esp_mb.saturating_sub(16).max(48),
                        3 if wiz.split_mode => wiz.data_mb = wiz.data_mb.saturating_sub(16).max(48),
                        4 => wiz.full_verify = !wiz.full_verify,
                        _ => {}
                    },
                    (SCAN_RIGHT, _) => match wiz.field {
                        0 => wiz.disk_idx = (wiz.disk_idx + 1) % num_disks,
                        1 => wiz.split_mode = !wiz.split_mode,
                        2 => wiz.esp_mb = (wiz.esp_mb + 16).min(128).min(disk_mb.saturating_sub(4)),
                        3 if wiz.split_mode => {
                            let md = wiz.max_data_mb(disk_mb);
                            if md >= 48 {
                                wiz.data_mb = (wiz.data_mb + 16).min(md);
                            }
                        }
                        4 => wiz.full_verify = !wiz.full_verify,
                        _ => {}
                    },
                    (_, 0x0D) | (_, 0x0A) => {
                        let md = wiz.max_data_mb(active_disks[wiz.disk_idx].size_mb);
                        if wiz.data_mb > md {
                            wiz.data_mb = md;
                        }
                        wiz.step = Step::Review;
                    }
                    _ => {}
                }
            }
            Step::Review => match (key.scan_code, key.unicode_char) {
                (SCAN_ESC, _) => { wiz.step = Step::Disks; wiz.field = 5; }
                (_, 0x0D) | (_, 0x0A) => run_install(&mut wiz, &mut canvas, &mut stats),
                _ => {}
            },
            Step::Done => match (key.scan_code, key.unicode_char) {
                (SCAN_LEFT, _) | (SCAN_RIGHT, _) | (_, 0x09) => wiz.done_btn = 1 - wiz.done_btn,
                (_, 0x0D) | (_, 0x0A) => {
                    if wiz.done_btn == 0 {
                        (rt.reset_system)(RESET_COLD, EFI_SUCCESS, 0, core::ptr::null());
                    } else {
                        (rt.reset_system)(RESET_SHUTDOWN, EFI_SUCCESS, 0, core::ptr::null());
                    }
                }
                _ => {}
            },
            Step::Error => match (key.scan_code, key.unicode_char) {
                (SCAN_ESC, _) => (rt.reset_system)(RESET_SHUTDOWN, EFI_SUCCESS, 0, core::ptr::null()),
                (_, 0x0D) | (_, 0x0A) => wiz.step = Step::Disks,
                _ => {}
            },
        }
        if need_redraw {
            wiz.redraw(&mut canvas, active_disks, &stats);
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    serial_write_str("[INSTALLER] PANIC!\n");
    loop { unsafe { core::arch::asm!("hlt") }; }
}
