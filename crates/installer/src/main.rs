#![no_std]
#![no_main]

use core::ffi::c_void;
use core::panic::PanicInfo;

use common::config::{AccentTheme, BufWriter, Language, OsConfig};
use common::disk::{
    install_krabos, read_gpt_info, usable_mb, BlockDevice, DiskLayout, InstallPayload, InstallStats,
    LayoutPreset, PartitionKind, MAX_PARTITIONS, MIN_DISK_MB, MIN_PART_MB, SECTOR_SIZE,
};
use common::gfx::{aurora_pixel, Canvas};
use common::vmmouse;
use common::uefi::{
    init_gop, serial_init, serial_write_str, BlockIoProtocol, BootServices, Handle, InputKey,
    SystemTable, BLOCK_IO_PROTOCOL_GUID, BY_PROTOCOL, EFI_SUCCESS, RESET_COLD, RESET_SHUTDOWN,
    SCAN_DOWN, SCAN_ESC, SCAN_LEFT, SCAN_RIGHT, SCAN_UP,
};

static BOOTLOADER_EFI: &[u8] = include_bytes!(env!("KRABOS_BOOTLOADER_EFI"));
static KERNEL_BIN: &[u8] = include_bytes!(env!("KRABOS_KERNEL_BIN"));
static README_TXT: &[u8] = b"KrabOS 0.6 Aurora - Installed by KrabOS UEFI Installer\r\n\
\r\n\
C: (KRABOS_ESP, FAT32 EFI System Partition):\r\n\
  \\EFI\\BOOT\\BOOTX64.EFI  - Custom KrabOS UEFI Bootloader\r\n\
  \\System\\KERNEL.BIN      - Pure-Rust x86_64 Aurora GUI Kernel\r\n\
  \\System\\OS.CFG          - Language, timezone, theme, disk config\r\n\
  \\ProgramFiles\\*.KBG     - KrabPlay games + README.TXT\r\n\
  \\User\\NOTES.TXT         - Home folder and notes\r\n\
\r\n\
Extra partitions created by the layout editor:\r\n\
  KRAB_DATA (FAT32)        - User data partitions (D: and further)\r\n\
  KRAB_REC  (FAT32)        - Recovery copies: BOOTX64.EFI, KERNEL.BIN, OS.CFG\r\n";

const MAX_W: usize = 1280;
const MAX_H: usize = 800;

const WIN_W: usize = 820;
const WIN_H: usize = 560;
const SIDEBAR_X: usize = 18;
const SIDEBAR_Y: usize = 18;
const SIDEBAR_W: usize = 184;
const SIDEBAR_H: usize = 524;
const SIDEBAR_STEPS_Y: usize = 72;
const SIDEBAR_STEP_H: usize = 46;
const CX: usize = 208;
const CW: usize = 592;
const FOOTER_Y: usize = 492;
const BTN_H: usize = 40;
const FOOTER_BACK_W: usize = 130;
const FOOTER_NEXT_W: usize = 200;
const FOOTER_INSTALL_W: usize = 220;
const FOOTER_HALF_W: usize = 290;

const REGION_INFO_Y: usize = 272;
const REGION_INFO_H: usize = 156;
const ACCOUNT_SWATCH_Y: usize = 332;
const ACCOUNT_SWATCH_W: usize = 139;
const ACCOUNT_SWATCH_H: usize = 38;
const ACCOUNT_SWATCH_STEP: usize = 151;

const DISK_SEL_Y: usize = 86;
const DISK_SEL_H: usize = 32;
const PRESET_Y: usize = 124;
const PRESET_H: usize = 30;
const LIST_LABEL_Y: usize = 160;
const ROWS_Y: usize = 174;
const ROW_H: usize = 34;
const ROW_GAP: usize = 4;
const ROW_MINUS_X: usize = 402;
const ROW_SIZE_X: usize = 434;
const ROW_SIZE_W: usize = 84;
const ROW_PLUS_X: usize = 522;
const ROW_REMOVE_X: usize = 560;
const ADD_Y: usize = 366;
const ADD_H: usize = 28;
const MAP_LABEL_Y: usize = 402;
const MAP_Y: usize = 416;
const MAP_H: usize = 34;
const SUMMARY_Y: usize = 460;

const REVIEW_ROWS_Y: usize = 198;
const REVIEW_ROW_H: usize = 22;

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiskTable {
    Empty,
    Mbr,
    Gpt(u32),
    GptInvalid,
}

#[derive(Clone, Copy)]
struct DiskInfo {
    bio: *mut BlockIoProtocol,
    media_id: u32,
    total_sectors: u64,
    size_mb: u32,
    table: DiskTable,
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
        if size_mb < MIN_DISK_MB {
            continue;
        }
        let media_id = media.media_id;

        let mut table = DiskTable::Empty;
        probe.0.fill(0);
        if ((*bio).read_blocks)(bio, media_id, 1, SECTOR_SIZE, probe.0.as_mut_ptr() as *mut c_void) == EFI_SUCCESS {
            if &probe.0[0..8] == b"EFI PART" {
                let info = read_gpt_info(|lba, sec| {
                    let rc = ((*bio).read_blocks)(
                        bio,
                        media_id,
                        lba,
                        SECTOR_SIZE,
                        sec.as_mut_ptr() as *mut c_void,
                    );
                    if rc == EFI_SUCCESS { Ok(()) } else { Err("BlockIo read failed") }
                });
                table = match info {
                    Some(gi) => DiskTable::Gpt(gi.partition_count),
                    None => DiskTable::GptInvalid,
                };
            } else {
                probe.0.fill(0);
                if ((*bio).read_blocks)(bio, media_id, 0, SECTOR_SIZE, probe.0.as_mut_ptr() as *mut c_void) == EFI_SUCCESS
                    && probe.0[510] == 0x55
                    && probe.0[511] == 0xAA
                    && probe.0[446 + 4] != 0
                {
                    table = DiskTable::Mbr;
                }
            }
        }

        out[found] = DiskInfo {
            bio,
            media_id,
            total_sectors,
            size_mb,
            table,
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

fn in_rect(rx: i32, ry: i32, x: usize, y: usize, w: usize, h: usize) -> bool {
    rx >= x as i32 && rx < (x + w) as i32 && ry >= y as i32 && ry < (y + h) as i32
}

fn kind_color(kind: PartitionKind, accent: u32) -> u32 {
    match kind {
        PartitionKind::Esp => accent,
        PartitionKind::Data => 0x34D399,
        PartitionKind::Recovery => 0xFBBF24,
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
    preset: LayoutPreset,
    layout: DiskLayout,
    sel_part: usize,
    full_verify: bool,
    done_btn: usize,
    done_parts: u32,
    error_msg: &'static str,
    disk_msg: &'static str,
    mouse_ok: bool,
    mouse_x: i32,
    mouse_y: i32,
    prev_left: bool,
}

impl Wizard {
    fn t<'a>(&self, en: &'a str, ru: &'a str) -> &'a str {
        if self.cfg.lang == Language::Ru { ru } else { en }
    }

    fn finish(&self, canvas: &mut Canvas) {
        if self.mouse_ok {
            canvas.draw_cursor(
                self.mouse_x.max(0) as usize,
                self.mouse_y.max(0) as usize,
                self.cfg.theme.rgb(),
            );
        }
        canvas.present();
    }

    fn clamp_sel(&mut self) {
        if self.layout.count == 0 {
            self.sel_part = 0;
        } else if self.sel_part >= self.layout.count {
            self.sel_part = self.layout.count - 1;
        }
    }

    fn disk_mb(&self, disks: &[DiskInfo]) -> Option<u32> {
        disks.get(self.disk_idx).map(|d| d.size_mb)
    }

    fn set_preset(&mut self, preset: LayoutPreset, disks: &[DiskInfo]) {
        self.preset = preset;
        if let Some(mb) = self.disk_mb(disks) {
            self.layout = DiskLayout::preset(preset, mb);
        }
        self.sel_part = 0;
        self.disk_msg = "";
    }

    fn select_disk(&mut self, idx: usize, disks: &[DiskInfo]) {
        if disks.is_empty() {
            return;
        }
        let idx = idx % disks.len();
        if idx != self.disk_idx {
            self.disk_idx = idx;
            self.layout.fit_to_disk(disks[idx].size_mb);
            self.sel_part = 0;
            self.disk_msg = "";
        }
    }

    fn resize_selected(&mut self, delta: i32, disks: &[DiskInfo]) {
        let Some(disk_mb) = self.disk_mb(disks) else { return };
        if self.sel_part >= self.layout.count {
            return;
        }
        let old = self.layout.parts[self.sel_part].size_mb;
        if delta < 0 {
            if old <= MIN_PART_MB {
                self.disk_msg = self.t("Minimum 44 MiB", "Минимум 44 MiB");
                return;
            }
            let new = (old as i32 + delta).max(MIN_PART_MB as i32) as u32;
            if self.layout.resize(self.sel_part, new, disk_mb) {
                self.disk_msg = "";
            }
        } else if delta > 0 {
            let free = self.layout.free_mb(disk_mb);
            if free == 0 {
                self.disk_msg = self.t("No free space", "Нет свободного места");
                return;
            }
            let add = (delta as u32).min(free);
            if self.layout.resize(self.sel_part, old + add, disk_mb) {
                self.disk_msg = "";
            } else {
                self.disk_msg = self.t("No free space", "Нет свободного места");
            }
        }
    }

    fn fill_selected(&mut self, disks: &[DiskInfo]) {
        let Some(disk_mb) = self.disk_mb(disks) else { return };
        if self.sel_part >= self.layout.count {
            return;
        }
        let free = self.layout.free_mb(disk_mb);
        if free == 0 {
            self.disk_msg = self.t("No free space", "Нет свободного места");
            return;
        }
        let old = self.layout.parts[self.sel_part].size_mb;
        if self.layout.resize(self.sel_part, old + free, disk_mb) {
            self.disk_msg = "";
        }
    }

    fn add_part(&mut self, kind: PartitionKind, disks: &[DiskInfo]) {
        let Some(disk_mb) = self.disk_mb(disks) else { return };
        if self.layout.count >= MAX_PARTITIONS {
            self.disk_msg = self.t("Maximum 5 partitions", "Максимум 5 разделов");
            return;
        }
        if kind == PartitionKind::Recovery && self.layout.has_kind(PartitionKind::Recovery) {
            self.disk_msg = self.t("Recovery already exists", "RECOVERY уже есть");
            return;
        }
        match self.layout.add_smart(kind, 64, disk_mb) {
            Some(idx) => {
                self.sel_part = idx;
                self.disk_msg = "";
            }
            None => {
                self.disk_msg = self.t("Not enough space", "Недостаточно места");
            }
        }
    }

    fn remove_selected(&mut self) {
        if self.sel_part == 0 {
            self.disk_msg = self.t("ESP cannot be removed", "ESP нельзя удалить");
            return;
        }
        if self.layout.remove(self.sel_part) {
            self.clamp_sel();
            self.disk_msg = "";
        }
    }

    fn preset_label(&self, p: LayoutPreset) -> &'static str {
        match (p, self.cfg.lang) {
            (LayoutPreset::Single, Language::Ru) => "Один ESP",
            (LayoutPreset::Single, Language::En) => "Single ESP",
            (LayoutPreset::Standard, Language::Ru) => "Стандарт",
            (LayoutPreset::Standard, Language::En) => "Standard",
            (LayoutPreset::Safe, Language::Ru) => "С защитой",
            (LayoutPreset::Safe, Language::En) => "Safe + Recovery",
        }
    }

    fn draw_shell(
        &self,
        canvas: &mut Canvas,
        active_step: usize,
        title: &str,
        subtitle: &str,
        disks: &[DiskInfo],
    ) -> (usize, usize) {
        let accent = self.cfg.theme.rgb();
        let w = canvas.width();
        let h = canvas.height();
        blit_wallpaper(canvas);
        let px = w.saturating_sub(WIN_W) / 2;
        let py = h.saturating_sub(WIN_H) / 2;

        canvas.draw_glass_panel(px, py, WIN_W, WIN_H, 18, 0x0B1122, 192, 0xFFFFFF, 58, true);

        // Sidebar panel
        let sx = px + SIDEBAR_X;
        let sy = py + SIDEBAR_Y;
        canvas.fill_rounded_rect_alpha(sx, sy, SIDEBAR_W, SIDEBAR_H, 16, 0x050814, 155);
        canvas.stroke_rounded_rect_alpha(sx, sy, SIDEBAR_W, SIDEBAR_H, 16, 0xFFFFFF, 30);

        canvas.draw_crab_logo(sx + 14, sy + 16, 2, accent);
        canvas.draw_str_bold(sx + 56, sy + 14, "KrabOS", 0xFFFFFF, 1, 2);
        canvas.draw_str(sx + 56, sy + 36, "0.6 Aurora", 0x94A3B8, None, 1, 1);
        canvas.fill_rect_alpha(sx + 16, sy + 62, SIDEBAR_W - 32, 1, 0xFFFFFF, 30);

        let steps: [&str; 4] = if self.cfg.lang == Language::Ru {
            ["Язык и регион", "Профиль", "Диски", "Проверка"]
        } else {
            ["Language", "Profile", "Disks", "Review"]
        };
        let nums = ["1", "2", "3", "4"];
        let mut y = sy + SIDEBAR_STEPS_Y;
        for (i, lbl) in steps.iter().enumerate() {
            let active = i == active_step;
            let done = i < active_step;
            if active {
                canvas.fill_rounded_rect_alpha(sx + 10, y, SIDEBAR_W - 20, 40, 12, accent, 195);
                canvas.stroke_rounded_rect_alpha(sx + 10, y, SIDEBAR_W - 20, 40, 12, 0xFFFFFF, 170);
            }
            let bx = sx + 32;
            let by = y + 20;
            let badge = if active {
                0x0B1122
            } else if done {
                0x10B981
            } else {
                0x1E293B
            };
            canvas.fill_circle(bx, by, 10, badge);
            if done {
                canvas.draw_str_bold(bx - 4, by - 4, "✓", 0x052E16, 1, 1);
            } else {
                canvas.draw_str_bold(
                    bx - 4,
                    by - 4,
                    nums[i],
                    if active { 0xFFFFFF } else { 0x94A3B8 },
                    1,
                    1,
                );
            }
            canvas.draw_str(
                sx + 52,
                y + 16,
                lbl,
                if active { 0x090D16 } else if done { 0xE2E8F0 } else { 0x94A3B8 },
                None,
                1,
                1,
            );
            y += SIDEBAR_STEP_H;
        }

        // Sidebar footer: live layout summary
        let dy = sy + SIDEBAR_H - 92;
        canvas.fill_rect_alpha(sx + 16, dy, SIDEBAR_W - 32, 1, 0xFFFFFF, 30);
        let tx = sx + 16;
        if let Some(d) = disks.get(self.disk_idx) {
            let mut buf = [0u8; 48];
            let mut bw = BufWriter::new(&mut buf);
            bw.str(self.t("Disk #", "Диск #"));
            bw.u32(self.disk_idx as u32);
            bw.str("  ");
            bw.u32(d.size_mb);
            bw.str(" MiB");
            canvas.draw_str(tx, dy + 12, core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or(""), 0xFFFFFF, None, 1, 1);

            let mut tb = [0u8; 48];
            let mut tw = BufWriter::new(&mut tb);
            let table = if self.done_parts > 0 { DiskTable::Gpt(self.done_parts) } else { d.table };
            match table {
                DiskTable::Gpt(n) => {
                    tw.str("GPT: ");
                    tw.u32(n);
                    tw.str(self.t(" parts", " разд."));
                }
                DiskTable::GptInvalid => tw.str(self.t("GPT invalid", "GPT повреждён")),
                DiskTable::Mbr => tw.str("MBR"),
                DiskTable::Empty => tw.str(self.t("Empty disk", "Пустой диск")),
            }
            canvas.draw_str(tx, dy + 30, core::str::from_utf8(&tw.buf[..tw.pos]).unwrap_or(""), accent, None, 1, 1);

            let used = self.layout.total_mb();
            let free = self.layout.free_mb(d.size_mb);
            let mut ub = [0u8; 48];
            let mut uw = BufWriter::new(&mut ub);
            uw.str(self.t("Used ", "Занято "));
            uw.u32(used);
            uw.str(" MiB");
            canvas.draw_str(tx, dy + 48, core::str::from_utf8(&uw.buf[..uw.pos]).unwrap_or(""), 0x94A3B8, None, 1, 1);

            let mut fb = [0u8; 48];
            let mut fw = BufWriter::new(&mut fb);
            fw.str(self.t("Free ", "Свободно "));
            fw.u32(free);
            fw.str(" MiB");
            canvas.draw_str(
                tx,
                dy + 66,
                core::str::from_utf8(&fw.buf[..fw.pos]).unwrap_or(""),
                if free > 0 { 0x34D399 } else { 0x94A3B8 },
                None,
                1,
                1,
            );
        } else {
            canvas.draw_str(tx, dy + 12, self.t("No disk found", "Диск не найден"), 0xFBBF24, None, 1, 1);
            canvas.draw_str(tx, dy + 30, self.t("Need 46+ MiB disk", "Нужен диск 46+ MiB"), 0x94A3B8, None, 1, 1);
        }

        // Content header
        let cx = px + CX;
        canvas.draw_str_bold(cx, py + 22, title, 0xFFFFFF, 2, 2);
        canvas.draw_str(cx, py + 54, subtitle, 0x94A3B8, None, 1, 1);
        canvas.fill_rect_alpha(cx, py + 76, CW, 1, 0xFFFFFF, 30);
        (px, py)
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
        canvas.draw_str_bold(x + 250, y + 19, value, 0xFFFFFF, 1, 1);
        if let Some(c) = swatch {
            canvas.fill_rounded_rect(x + w - 64, y + 13, 46, 20, 10, c);
            canvas.stroke_rounded_rect_alpha(x + w - 64, y + 13, 46, 20, 10, 0xFFFFFF, 160);
        }
    }

    fn draw_button(&self, canvas: &mut Canvas, x: usize, y: usize, w: usize, label: &str, primary: bool, active: bool) {
        let accent = self.cfg.theme.rgb();
        if primary {
            canvas.fill_rounded_rect_alpha(x, y, w, BTN_H, 12, accent, if active { 235 } else { 90 });
            canvas.stroke_rounded_rect_alpha(x, y, w, BTN_H, 12, 0xFFFFFF, if active { 220 } else { 45 });
            let tx = x + w.saturating_sub(Canvas::text_width(label, 1)) / 2;
            canvas.draw_str_bold(tx, y + 16, label, if active { 0x090D16 } else { 0x94A3B8 }, 1, 1);
        } else {
            canvas.fill_rounded_rect_alpha(x, y, w, BTN_H, 12, 0xFFFFFF, if active { 42 } else { 18 });
            canvas.stroke_rounded_rect_alpha(x, y, w, BTN_H, 12, 0xFFFFFF, if active { 180 } else { 55 });
            let tx = x + w.saturating_sub(Canvas::text_width(label, 1)) / 2;
            canvas.draw_str(tx, y + 16, label, 0xFFFFFF, None, 1, 1);
        }
    }

    fn draw_mini_btn(&self, canvas: &mut Canvas, x: usize, y: usize, label: &str, enabled: bool, danger: bool) {
        let fill = if danger { 0xEF4444 } else { 0xFFFFFF };
        let text = if enabled {
            if danger { 0xFECACA } else { 0xFFFFFF }
        } else {
            0x64748B
        };
        canvas.fill_rounded_rect_alpha(
            x,
            y,
            28,
            24,
            7,
            fill,
            if enabled { if danger { 45 } else { 26 } } else { 10 },
        );
        canvas.stroke_rounded_rect_alpha(
            x,
            y,
            28,
            24,
            7,
            if danger { 0xEF4444 } else { 0xFFFFFF },
            if enabled { 110 } else { 24 },
        );
        canvas.draw_str_bold(x + 10, y + 8, label, text, 1, 1);
    }

    fn draw_pill(
        &self,
        canvas: &mut Canvas,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        text: &str,
        fg: u32,
        tint: Option<u32>,
    ) {
        let (fill, fa) = match tint {
            Some(c) => (c, 62),
            None => (0xFFFFFF, 14),
        };
        canvas.fill_rounded_rect_alpha(x, y, w, h, 9, fill, fa);
        canvas.stroke_rounded_rect_alpha(
            x,
            y,
            w,
            h,
            9,
            tint.unwrap_or(0xFFFFFF),
            if tint.is_some() { 135 } else { 40 },
        );
        let tx = x + w.saturating_sub(Canvas::text_width(text, 1)) / 2;
        let ty = y + h.saturating_sub(8) / 2;
        canvas.draw_str(tx, ty, text, fg, None, 1, 1);
    }

    fn draw_region(&self, canvas: &mut Canvas, disks: &[DiskInfo]) {
        let (px, py) = self.draw_shell(
            canvas,
            0,
            self.t("KrabOS 0.6 Setup", "Установка KrabOS 0.6"),
            self.t("Language, timezone & startup profile", "Язык, часовой пояс и профиль запуска"),
            disks,
        );
        let cx = px + CX;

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

        self.draw_row(canvas, cx, py + 96, CW, self.field == 0, self.t("System Language", "Язык системы"), lang_val, None);
        self.draw_row(canvas, cx, py + 152, CW, self.field == 1, self.t("Timezone (RTC)", "Часовой пояс (RTC)"), tz_s, None);
        self.draw_row(canvas, cx, py + 208, CW, self.field == 2, self.t("Startup Edition", "Профиль запуска"), preset_val, None);

        let accent = self.cfg.theme.rgb();
        let iy = py + REGION_INFO_Y;
        canvas.draw_glass_panel(cx, iy, CW, REGION_INFO_H, 14, 0x050814, 145, 0xFFFFFF, 28, false);
        canvas.draw_str_bold(cx + 20, iy + 16, self.t("What's new in KrabOS 0.6", "Что нового в KrabOS 0.6"), accent, 1, 1);
        canvas.draw_str(cx + 20, iy + 44, self.t("• Redesigned UEFI installer with sidebar workflow", "• Новый установщик с боковой панелью шагов"), 0xE2E8F0, None, 1, 1);
        canvas.draw_str(cx + 20, iy + 68, self.t("• Flexible GPT: ESP + up to 4 data / recovery parts", "• Гибкий GPT: ESP + до 4 разделов данных/резерва"), 0xE2E8F0, None, 1, 1);
        canvas.draw_str(cx + 20, iy + 92, self.t("• Recovery partition with backup BOOTX64.EFI + KERNEL.BIN", "• Раздел восстановления с копиями BOOTX64.EFI и KERNEL.BIN"), 0xE2E8F0, None, 1, 1);
        canvas.draw_str(cx + 20, iy + 116, self.t("• 1 MiB aligned FAT32 partitions, CRC32 GPT and read-back verify", "• FAT32 с выравниванием 1 MiB, CRC32 GPT и проверка чтением"), 0xCBD5E1, None, 1, 1);

        self.draw_button(canvas, cx + CW - FOOTER_NEXT_W, py + FOOTER_Y, FOOTER_NEXT_W, self.t("Next  →", "Далее  →"), true, true);
        canvas.draw_str(
            cx,
            py + 466,
            if self.mouse_ok {
                self.t("Mouse active: click controls or use ↑/↓/←/→/Enter", "Мышь активна: кликай или ↑/↓/←/→/Enter")
            } else {
                self.t("↑/↓ select  •  ←/→ change  •  Enter next", "↑/↓ выбор  •  ←/→ изменить  •  Enter далее")
            },
            0x94A3B8,
            None,
            1,
            1,
        );
        self.finish(canvas);
    }

    fn draw_account(&self, canvas: &mut Canvas, disks: &[DiskInfo]) {
        let (px, py) = self.draw_shell(
            canvas,
            1,
            self.t("Profile & Theme", "Профиль и оформление"),
            self.t("Choose your username, PC name and Aurora accent", "Задай имя пользователя, ПК и тему Aurora"),
            disks,
        );
        let cx = px + CX;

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

        self.draw_row(canvas, cx, py + 92, CW, self.field == 0, self.t("Computer Name", "Имя компьютера"), hs, None);
        self.draw_row(canvas, cx, py + 146, CW, self.field == 1, self.t("Username", "Имя пользователя"), us, None);
        self.draw_row(canvas, cx, py + 200, CW, self.field == 2, self.t("Aurora Theme", "Тема оформления"), ths, Some(self.cfg.theme.rgb()));
        self.draw_row(canvas, cx, py + 254, CW, self.field == 3, self.t("Boot Menu Timeout", "Таймаут загрузчика"), ts, None);

        canvas.draw_str(cx, py + 314, self.t("Live Aurora palette:", "Палитра темы:"), 0x94A3B8, None, 1, 1);
        for (i, t) in AccentTheme::ALL.iter().enumerate() {
            let sx = cx + i * ACCOUNT_SWATCH_STEP;
            let sel = self.cfg.theme == *t;
            canvas.fill_rounded_rect_alpha(sx, py + ACCOUNT_SWATCH_Y, ACCOUNT_SWATCH_W, ACCOUNT_SWATCH_H, 12, t.rgb(), if sel { 220 } else { 90 });
            canvas.stroke_rounded_rect_alpha(sx, py + ACCOUNT_SWATCH_Y, ACCOUNT_SWATCH_W, ACCOUNT_SWATCH_H, 12, 0xFFFFFF, if sel { 240 } else { 55 });
            canvas.draw_str_bold(sx + 14, py + ACCOUNT_SWATCH_Y + 15, t.label(), 0x090D16, 1, 1);
        }

        self.draw_button(canvas, cx, py + FOOTER_Y, FOOTER_BACK_W, self.t("←  Back", "←  Назад"), false, false);
        self.draw_button(canvas, cx + CW - FOOTER_NEXT_W, py + FOOTER_Y, FOOTER_NEXT_W, self.t("Next  →", "Далее  →"), true, true);
        canvas.draw_str(
            cx,
            py + 466,
            if self.mouse_ok {
                self.t("Mouse active: click rows, swatches or buttons", "Мышь активна: кликай строки, темы и кнопки")
            } else {
                self.t("Type name • ↑/↓ select • ←/→ change • Enter next", "Ввод имени • ↑/↓ выбор • ←/→ изменить • Enter далее")
            },
            0x94A3B8,
            None,
            1,
            1,
        );
        self.finish(canvas);
    }

    fn draw_disks(&self, canvas: &mut Canvas, disks: &[DiskInfo]) {
        let (px, py) = self.draw_shell(
            canvas,
            2,
            self.t("Disks & Partitions", "Диски и разделы"),
            self.t(
                "↑↓ select • ←→ resize • A/R add • Del remove • P preset • D disk",
                "↑↓ выбор • ←→ размер • A/R добавить • Del удалить • P пресет • D диск",
            ),
            disks,
        );
        let cx = px + CX;
        let accent = self.cfg.theme.rgb();

        if disks.is_empty() {
            canvas.draw_glass_panel(cx, py + 110, CW, 150, 14, 0x050814, 155, 0xF87171, 120, false);
            canvas.draw_str_bold(cx + 24, py + 138, self.t("No writable disk found!", "Не найден диск для записи!"), 0xF87171, 1, 1);
            canvas.draw_str(cx + 24, py + 170, self.t("A GPT disk of at least 46 MiB is required.", "Нужен GPT-диск размером не менее 46 MiB."), 0xCBD5E1, None, 1, 1);
            canvas.draw_str(cx + 24, py + 196, self.t("Add a virtual SATA/NVMe disk in VMware and reboot.", "Добавь виртуальный диск SATA/NVMe в VMware и перезагрузись."), 0xCBD5E1, None, 1, 1);
            self.draw_button(canvas, cx, py + FOOTER_Y, FOOTER_BACK_W, self.t("←  Back", "←  Назад"), false, false);
            self.finish(canvas);
            return;
        }

        let d = disks[self.disk_idx];
        let disk_mb = d.size_mb;
        let free_mb = self.layout.free_mb(disk_mb);

        // 1. Target disk selector
        let sy = py + DISK_SEL_Y;
        canvas.fill_rounded_rect_alpha(cx, sy, CW, DISK_SEL_H, 10, accent, 40);
        canvas.stroke_rounded_rect_alpha(cx, sy, CW, DISK_SEL_H, 10, accent, 135);
        canvas.fill_rounded_rect(cx + 10, sy + 10, 4, 12, 2, accent);
        {
            let mut buf = [0u8; 96];
            let mut w = BufWriter::new(&mut buf);
            w.str("< ");
            w.str(self.t("Disk #", "Диск #"));
            w.u32(self.disk_idx as u32);
            w.str(": ");
            w.u32(d.size_mb);
            w.str(" MiB  •  ");
            match d.table {
                DiskTable::Gpt(n) => {
                    w.str("GPT: ");
                    w.u32(n);
                    w.str(self.t(" parts", " разд."));
                }
                DiskTable::GptInvalid => w.str(self.t("GPT invalid", "GPT повреждён")),
                DiskTable::Mbr => w.str("MBR"),
                DiskTable::Empty => w.str(self.t("EMPTY", "ПУСТОЙ")),
            }
            w.str(" >");
            canvas.draw_str_bold(cx + 24, sy + 12, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xFFFFFF, 1, 1);
        }
        {
            let mut nb = [0u8; 16];
            let mut nw = BufWriter::new(&mut nb);
            nw.u32((self.disk_idx + 1) as u32);
            nw.byte(b'/');
            nw.u32(disks.len() as u32);
            let ns = core::str::from_utf8(&nw.buf[..nw.pos]).unwrap_or("");
            canvas.draw_str(cx + CW - 12 - Canvas::text_width(ns, 1), sy + 12, ns, 0xCBD5E1, None, 1, 1);
        }

        // 2. Preset and verify toggles
        let ty = py + PRESET_Y;
        {
            let mut buf = [0u8; 64];
            let mut w = BufWriter::new(&mut buf);
            w.str(self.t("Preset: < ", "Пресет: < "));
            w.str(self.preset_label(self.preset));
            w.str(" >");
            self.draw_pill(canvas, cx, ty, 290, PRESET_H, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xFFFFFF, Some(accent));
        }
        {
            let mut buf = [0u8; 64];
            let mut w = BufWriter::new(&mut buf);
            if self.full_verify {
                w.str(self.t("Verify: < Full CRC32 >", "Проверка: < Полная CRC32 >"));
            } else {
                w.str(self.t("Verify: < Quick GPT >", "Проверка: < Быстрая GPT >"));
            }
            self.draw_pill(canvas, cx + 302, ty, 290, PRESET_H, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None);
        }

        // 3. Partition list
        {
            let mut lb = [0u8; 48];
            let mut lw = BufWriter::new(&mut lb);
            lw.str(self.t("Partition table (", "Таблица разделов ("));
            lw.u32(self.layout.count as u32);
            lw.byte(b'/');
            lw.u32(MAX_PARTITIONS as u32);
            lw.byte(b')');
            canvas.draw_str(cx, py + LIST_LABEL_Y, core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or(""), 0x94A3B8, None, 1, 1);
        }
        {
            let hint = self.t("click size = fill free", "клик по размеру = макс.");
            let hw = Canvas::text_width(hint, 1);
            canvas.draw_str(cx + CW - hw, py + LIST_LABEL_Y, hint, 0x64748B, None, 1, 1);
        }

        for i in 0..self.layout.count {
            let spec = self.layout.parts[i];
            let ry = py + ROWS_Y + i * (ROW_H + ROW_GAP);
            let selected = i == self.sel_part;
            canvas.fill_rounded_rect_alpha(cx, ry, CW, ROW_H, 10, if selected { accent } else { 0xFFFFFF }, if selected { 42 } else { 12 });
            canvas.stroke_rounded_rect_alpha(cx, ry, CW, ROW_H, 10, if selected { accent } else { 0xFFFFFF }, if selected { 200 } else { 28 });
            if selected {
                canvas.fill_rounded_rect(cx + 8, ry + 7, 4, ROW_H - 14, 2, accent);
            }

            let col = kind_color(spec.kind, accent);
            let mut ib = [0u8; 8];
            let mut iw = BufWriter::new(&mut ib);
            iw.u32((i + 1) as u32);
            canvas.draw_str(cx + 20, ry + 13, core::str::from_utf8(&iw.buf[..iw.pos]).unwrap_or(""), 0x94A3B8, None, 1, 1);
            canvas.draw_str_bold(cx + 40, ry + 13, spec.kind.name(), col, 1, 1);

            let mut lab = [0u8; 24];
            let mut lw = BufWriter::new(&mut lab);
            match spec.kind {
                PartitionKind::Esp => lw.str("KRABOS_ESP"),
                PartitionKind::Recovery => lw.str("KRAB_REC"),
                PartitionKind::Data => {
                    lw.str("KRAB_DATA");
                    let ord = self.layout.data_ordinal(i);
                    if ord > 1 {
                        lw.u32(ord);
                    }
                }
            }
            canvas.draw_str(cx + 112, ry + 13, core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or(""), 0xCBD5E1, None, 1, 1);

            let can_shrink = spec.size_mb > MIN_PART_MB;
            self.draw_mini_btn(canvas, cx + ROW_MINUS_X, ry + 5, "-", can_shrink, false);

            let mut sb = [0u8; 24];
            let mut sw = BufWriter::new(&mut sb);
            sw.u32(spec.size_mb);
            sw.str(" MiB");
            let ss = core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or("");
            let swid = Canvas::text_width(ss, 1);
            let sizex = cx + ROW_SIZE_X + ROW_SIZE_W.saturating_sub(swid) / 2;
            canvas.draw_str_bold(sizex, ry + 13, ss, 0xFFFFFF, 1, 1);

            self.draw_mini_btn(canvas, cx + ROW_PLUS_X, ry + 5, "+", free_mb > 0, false);
            self.draw_mini_btn(canvas, cx + ROW_REMOVE_X, ry + 5, "×", i > 0, true);
        }

        // 4. Add partition buttons
        let ay = py + ADD_Y;
        let can_add = self.layout.count < MAX_PARTITIONS;
        self.draw_pill(canvas, cx, ay, 140, ADD_H, "+ DATA", if can_add { 0xFFFFFF } else { 0x64748B }, if can_add { Some(0x34D399) } else { None });
        let has_rec = self.layout.has_kind(PartitionKind::Recovery);
        self.draw_pill(
            canvas,
            cx + 152,
            ay,
            180,
            ADD_H,
            "+ RECOVERY",
            if can_add && !has_rec { 0xFFFFFF } else { 0x64748B },
            if can_add && !has_rec { Some(0xFBBF24) } else { None },
        );

        // 5. Disk map
        canvas.draw_str(
            cx,
            py + MAP_LABEL_Y,
            self.t("Disk map (1 MiB aligned)", "Карта диска (выравнивание 1 MiB)"),
            0x94A3B8,
            None,
            1,
            1,
        );
        if !self.disk_msg.is_empty() {
            let mw = Canvas::text_width(self.disk_msg, 1);
            canvas.draw_str(cx + CW - mw, py + MAP_LABEL_Y, self.disk_msg, 0xFBBF24, None, 1, 1);
        }

        let map_y = py + MAP_Y;
        canvas.fill_rounded_rect_alpha(cx, map_y, CW, MAP_H, 10, 0x050814, 210);
        canvas.stroke_rounded_rect_alpha(cx, map_y, CW, MAP_H, 10, 0xFFFFFF, 36);

        let total = usable_mb(disk_mb).max(1) as usize;
        let segs = self.layout.count + if free_mb > 0 { 1 } else { 0 };
        let gaps = segs.saturating_sub(1) * 2;
        let avail = (CW - 8).saturating_sub(gaps);
        let mut ux = cx + 4;
        let mut used_px = 0usize;
        for i in 0..self.layout.count {
            let spec = self.layout.parts[i];
            let last = i + 1 == self.layout.count && free_mb == 0;
            let seg_w = if last {
                avail.saturating_sub(used_px)
            } else {
                ((avail * spec.size_mb as usize) / total)
                    .max(8)
                    .min(avail.saturating_sub(used_px))
            };
            if seg_w == 0 {
                break;
            }
            let col = kind_color(spec.kind, accent);
            canvas.fill_rounded_rect(ux, map_y + 4, seg_w, MAP_H - 8, 6, col);
            let mut lb = [0u8; 24];
            let mut lw = BufWriter::new(&mut lb);
            lw.str(spec.kind.name());
            lw.byte(b' ');
            lw.u32(spec.size_mb);
            let label = core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or("");
            let lw_px = label.len() * 8;
            if seg_w >= lw_px + 8 {
                canvas.draw_str_bold(ux + (seg_w - lw_px) / 2, map_y + 13, label, 0x090D16, 1, 1);
            } else {
                let short = spec.kind.name();
                let sw_px = short.len() * 8;
                if seg_w >= sw_px + 8 {
                    canvas.draw_str_bold(ux + (seg_w - sw_px) / 2, map_y + 13, short, 0x090D16, 1, 1);
                }
            }
            used_px += seg_w;
            ux += seg_w + 2;
        }
        if free_mb > 0 {
            let seg_w = avail.saturating_sub(used_px);
            if seg_w > 2 {
                canvas.fill_rounded_rect_alpha(ux, map_y + 4, seg_w, MAP_H - 8, 6, 0xFFFFFF, 28);
                canvas.stroke_rounded_rect_alpha(ux, map_y + 4, seg_w, MAP_H - 8, 6, 0xFFFFFF, 45);
                let lbl = self.t("Free", "Свободно");
                let lw_px = Canvas::text_width(lbl, 1);
                if seg_w >= lw_px + 8 {
                    canvas.draw_str(ux + (seg_w - lw_px) / 2, map_y + 13, lbl, 0xCBD5E1, None, 1, 1);
                }
            }
        }

        // 6. Layout summary
        {
            let mut sb = [0u8; 128];
            let mut sw = BufWriter::new(&mut sb);
            sw.str(self.t("Used: ", "Занято: "));
            sw.u32(self.layout.total_mb());
            sw.str(" MiB  •  ");
            sw.str(self.t("Free: ", "Свободно: "));
            sw.u32(free_mb);
            sw.str(" MiB  •  ");
            sw.u32(self.layout.count as u32);
            sw.byte(b'/');
            sw.u32(MAX_PARTITIONS as u32);
            sw.str(self.t(" parts  •  1 MiB", " разд.  •  1 MiB"));
            canvas.draw_str(cx, py + SUMMARY_Y, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), 0xCBD5E1, None, 1, 1);
        }

        self.draw_button(canvas, cx, py + FOOTER_Y, FOOTER_BACK_W, self.t("←  Back", "←  Назад"), false, false);
        self.draw_button(canvas, cx + CW - FOOTER_NEXT_W, py + FOOTER_Y, FOOTER_NEXT_W, self.t("Review  →", "Обзор  →"), true, true);
        self.finish(canvas);
    }

    fn draw_part_row(
        &self,
        canvas: &mut Canvas,
        cx: usize,
        ry: usize,
        idx: usize,
        kind: PartitionKind,
        label: &str,
        size_mb: u32,
        start_lba: u64,
        end_lba: u64,
    ) {
        let accent = self.cfg.theme.rgb();
        let col = kind_color(kind, accent);
        canvas.fill_rounded_rect_alpha(cx, ry, CW, 20, 6, 0xFFFFFF, 10);
        let mut ib = [0u8; 8];
        let mut iw = BufWriter::new(&mut ib);
        iw.u32((idx + 1) as u32);
        canvas.draw_str(cx + 12, ry + 6, core::str::from_utf8(&iw.buf[..iw.pos]).unwrap_or(""), 0x94A3B8, None, 1, 1);
        canvas.draw_str_bold(cx + 40, ry + 6, kind.name(), col, 1, 1);
        canvas.draw_str(cx + 136, ry + 6, label, 0xE2E8F0, None, 1, 1);
        let mut sb = [0u8; 24];
        let mut sw = BufWriter::new(&mut sb);
        sw.u32(size_mb);
        sw.str(" MiB");
        canvas.draw_str(cx + 250, ry + 6, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), 0xFFFFFF, None, 1, 1);
        let mut lb = [0u8; 64];
        let mut lw = BufWriter::new(&mut lb);
        lw.str("LBA ");
        lw.u64(start_lba);
        lw.byte(b'-');
        lw.u64(end_lba);
        canvas.draw_str(cx + 350, ry + 6, core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or(""), 0x94A3B8, None, 1, 1);
    }

    fn draw_review(&self, canvas: &mut Canvas, disks: &[DiskInfo]) {
        let (px, py) = self.draw_shell(
            canvas,
            3,
            self.t("Ready to Install", "Готово к установке"),
            self.t("Confirm configuration and GPT layout", "Проверь параметры и разметку GPT"),
            disks,
        );
        let cx = px + CX;
        let d = disks[self.disk_idx];
        let disk_mb = d.size_mb;
        let used = self.layout.total_mb();
        let free = self.layout.free_mb(disk_mb);

        // Configuration summary card
        canvas.draw_glass_panel(cx, py + 86, CW, 72, 12, 0x050814, 150, 0xFFFFFF, 28, false);
        {
            let mut buf = [0u8; 128];
            let mut w = BufWriter::new(&mut buf);
            w.str(self.t("Language: ", "Язык: "));
            w.str(self.cfg.lang.label());
            w.str(self.t("  •  Timezone: UTC", "  •  Часовой пояс: UTC"));
            if self.cfg.tz_offset_hours >= 0 {
                w.byte(b'+');
                w.u32(self.cfg.tz_offset_hours as u32);
            } else {
                w.byte(b'-');
                w.u32((-self.cfg.tz_offset_hours) as u32);
            }
            canvas.draw_str(cx + 20, py + 100, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None, 1, 1);
        }
        {
            let mut buf = [0u8; 128];
            let mut w = BufWriter::new(&mut buf);
            w.str(self.t("User: ", "Пользователь: "));
            w.str(self.cfg.username());
            w.str("@");
            w.str(self.cfg.hostname());
            w.str(self.t("  •  Theme: ", "  •  Тема: "));
            w.str(self.cfg.theme.label());
            w.str(self.t("  •  Boot: ", "  •  Загрузка: "));
            w.u32(self.cfg.boot_timeout_secs as u32);
            w.byte(b's');
            canvas.draw_str(cx + 20, py + 124, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None, 1, 1);
        }

        // Target disk
        {
            let mut buf = [0u8; 128];
            let mut w = BufWriter::new(&mut buf);
            w.str(self.t("Target disk: #", "Целевой диск: #"));
            w.u32(self.disk_idx as u32);
            w.str("  (");
            w.u32(disk_mb);
            w.str(" MiB, ");
            match d.table {
                DiskTable::Gpt(n) => {
                    w.str("GPT: ");
                    w.u32(n);
                    w.str(self.t(" parts", " разд."));
                }
                DiskTable::GptInvalid => w.str(self.t("GPT invalid", "GPT повреждён")),
                DiskTable::Mbr => w.str("MBR"),
                DiskTable::Empty => w.str(self.t("EMPTY", "ПУСТОЙ")),
            }
            w.str(")");
            canvas.draw_str_bold(cx, py + 170, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xFBBF24, 1, 1);
        }

        // Partition table preview
        canvas.draw_str(cx + 12, py + 186, "#", 0x64748B, None, 1, 1);
        canvas.draw_str(cx + 40, py + 186, self.t("TYPE", "ТИП"), 0x64748B, None, 1, 1);
        canvas.draw_str(cx + 136, py + 186, self.t("LABEL", "МЕТКА"), 0x64748B, None, 1, 1);
        canvas.draw_str(cx + 250, py + 186, self.t("SIZE", "РАЗМЕР"), 0x64748B, None, 1, 1);
        canvas.draw_str(cx + 350, py + 186, self.t("LBA RANGE", "ДИАПАЗОН LBA"), 0x64748B, None, 1, 1);

        let mut cursor = common::disk::ALIGN_SECTORS;
        for i in 0..self.layout.count {
            let spec = self.layout.parts[i];
            let ry = py + REVIEW_ROWS_Y + i * REVIEW_ROW_H;
            let start = cursor;
            let end = start + spec.size_mb as u64 * common::disk::ALIGN_SECTORS - 1;
            cursor = end + 1;
            let mut lab = [0u8; 24];
            let mut lw = BufWriter::new(&mut lab);
            match spec.kind {
                PartitionKind::Esp => lw.str("KRABOS_ESP"),
                PartitionKind::Recovery => lw.str("KRAB_REC"),
                PartitionKind::Data => {
                    lw.str("KRAB_DATA");
                    let ord = self.layout.data_ordinal(i);
                    if ord > 1 {
                        lw.u32(ord);
                    }
                }
            }
            let label = core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or("");
            self.draw_part_row(canvas, cx, ry, i, spec.kind, label, spec.size_mb, start, end);
        }

        {
            let mut sb = [0u8; 128];
            let mut sw = BufWriter::new(&mut sb);
            sw.str(self.t("Used: ", "Занято: "));
            sw.u32(used);
            sw.str(" MiB  •  ");
            sw.str(self.t("Free: ", "Свободно: "));
            sw.u32(free);
            sw.str(" MiB  •  ");
            sw.u32(self.layout.count as u32);
            sw.str(self.t(" partitions  •  1 MiB aligned", " разд.  •  выравнивание 1 MiB"));
            canvas.draw_str(cx, py + 316, core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""), 0xCBD5E1, None, 1, 1);
        }

        // Warning + notes
        canvas.fill_rounded_rect_alpha(cx, py + 344, CW, 42, 12, 0xEF4444, 48);
        canvas.stroke_rounded_rect_alpha(cx, py + 344, CW, 42, 12, 0xEF4444, 180);
        canvas.draw_str_bold(
            cx + 22,
            py + 361,
            self.t("WARNING: All existing data on the selected disk will be erased!", "ВНИМАНИЕ: все данные на выбранном диске будут удалены!"),
            0xFEE2E2,
            1,
            1,
        );
        canvas.draw_str(cx, py + 400, self.t("• Protective MBR + primary & backup GPT headers with CRC32", "• Защитный MBR + основной и резервный GPT с CRC32"), 0xCBD5E1, None, 1, 1);
        canvas.draw_str(cx, py + 420, self.t("• Every partition is 1 MiB aligned and formatted as FAT32", "• Все разделы выровнены по 1 MiB и отформатированы в FAT32"), 0xCBD5E1, None, 1, 1);

        self.draw_button(canvas, cx, py + FOOTER_Y, FOOTER_BACK_W, self.t("←  Back", "←  Назад"), false, false);
        self.draw_button(canvas, cx + CW - FOOTER_INSTALL_W, py + FOOTER_Y, FOOTER_INSTALL_W, self.t("Install KrabOS 0.6", "Установить KrabOS 0.6"), true, true);
        self.finish(canvas);
    }

    fn draw_done(&self, canvas: &mut Canvas, disks: &[DiskInfo], stats: &InstallStats) {
        let (px, py) = self.draw_shell(
            canvas,
            4,
            self.t("Installation Complete!", "Установка завершена!"),
            self.t("KrabOS 0.6 Aurora is ready to boot from disk", "KrabOS 0.6 Aurora готова к запуску с диска"),
            disks,
        );
        let cx = px + CX;
        let accent = self.cfg.theme.rgb();
        let disk_mb = disks.get(self.disk_idx).map(|d| d.size_mb).unwrap_or(0);

        canvas.draw_glass_panel(cx, py + 86, CW, 206, 14, 0x050814, 155, 0x34D399, 150, false);
        {
            let mut buf = [0u8; 128];
            let mut w = BufWriter::new(&mut buf);
            w.str("✓ ");
            w.str(self.t("Installed on Disk #", "Установлено на Диск #"));
            w.u32(self.disk_idx as u32);
            w.str(" (");
            w.u32(disk_mb);
            w.str(" MiB)  •  ");
            w.u32(stats.partition_count);
            w.str(self.t(" GPT partitions", " разд. GPT"));
            canvas.draw_str_bold(cx + 22, py + 102, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0x34D399, 1, 1);
        }

        let mut data_n = 0u32;
        for i in 0..(stats.partition_count as usize).min(MAX_PARTITIONS) {
            let p = stats.parts[i];
            if p.kind == PartitionKind::Data {
                data_n += 1;
            }
            let mut lab = [0u8; 24];
            let mut lw = BufWriter::new(&mut lab);
            match p.kind {
                PartitionKind::Esp => lw.str("KRABOS_ESP"),
                PartitionKind::Recovery => lw.str("KRAB_REC"),
                PartitionKind::Data => {
                    lw.str("KRAB_DATA");
                    if data_n > 1 {
                        lw.u32(data_n);
                    }
                }
            }
            let label = core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or("");
            let ry = py + 128 + i * REVIEW_ROW_H;
            self.draw_part_row(canvas, cx + 12, ry, i, p.kind, label, p.size_mb, p.start_lba, p.end_lba);
        }

        {
            let mut buf = [0u8; 128];
            let mut w = BufWriter::new(&mut buf);
            w.str("Bootloader: ");
            w.u32(stats.bootloader_bytes as u32);
            w.str(" B  •  Kernel: ");
            w.u32(stats.kernel_bytes as u32);
            w.str(" B  •  OS.CFG: ");
            w.u32(stats.cfg_bytes as u32);
            w.str(" B");
            canvas.draw_str(cx + 16, py + 250, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None, 1, 1);
        }
        {
            let mut buf = [0u8; 128];
            let mut w = BufWriter::new(&mut buf);
            w.str("GPT CRC32: 0x");
            w.hex64(stats.gpt_crc32 as u64, 8);
            w.str("  •  ");
            w.str(self.t("Free: ", "Свободно: "));
            w.u32(stats.free_mb);
            w.str(" MiB  •  ");
            w.str(self.cfg.username());
            w.str("@");
            w.str(self.cfg.hostname());
            canvas.draw_str(cx + 16, py + 272, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), accent, None, 1, 1);
        }

        canvas.draw_str_bold(cx, py + 312, "KrabOS 0.6 Aurora", accent, 2, 2);
        canvas.draw_str(
            cx,
            py + 342,
            self.t("Disconnect the installer ISO in VMware, then reboot!", "Отключи ISO в настройках VMware и перезагрузи ВМ!"),
            0xFBBF24,
            None,
            1,
            1,
        );

        self.draw_button(canvas, cx, py + FOOTER_Y, FOOTER_HALF_W, self.t("Restart VM", "Перезагрузить ВМ"), self.done_btn == 0, self.done_btn == 0);
        self.draw_button(canvas, cx + FOOTER_HALF_W + 12, py + FOOTER_Y, FOOTER_HALF_W, self.t("Power Off", "Выключить питание"), self.done_btn == 1, self.done_btn == 1);
        self.finish(canvas);
    }

    fn draw_error(&self, canvas: &mut Canvas, disks: &[DiskInfo]) {
        let (px, py) = self.draw_shell(
            canvas,
            3,
            self.t("Install Error", "Ошибка установки"),
            self.t("The disk may contain partial data", "Диск может содержать частичные данные"),
            disks,
        );
        let cx = px + CX;
        canvas.draw_glass_panel(cx, py + 130, CW, 150, 14, 0x050814, 155, 0xF87171, 140, false);
        canvas.draw_str_bold(cx + 24, py + 158, self.error_msg, 0xF87171, 1, 1);
        canvas.draw_str(cx + 24, py + 194, self.t("Press Enter to return to Disks, Esc to power off.", "Enter — вернуться к разделам, Esc — выключить."), 0xCBD5E1, None, 1, 1);
        canvas.draw_str(cx + 24, py + 218, self.t("Try another layout or a different target disk.", "Попробуй другую разметку или другой диск."), 0x94A3B8, None, 1, 1);
        self.draw_button(canvas, cx, py + FOOTER_Y, FOOTER_BACK_W, self.t("←  Back", "←  Назад"), false, false);
        self.finish(canvas);
    }

    fn redraw(&self, canvas: &mut Canvas, disks: &[DiskInfo], stats: &InstallStats) {
        match self.step {
            Step::Region => self.draw_region(canvas, disks),
            Step::Account => self.draw_account(canvas, disks),
            Step::Disks => self.draw_disks(canvas, disks),
            Step::Review => {
                if disks.is_empty() {
                    self.draw_disks(canvas, disks);
                } else {
                    self.draw_review(canvas, disks);
                }
            }
            Step::Done => self.draw_done(canvas, disks, stats),
            Step::Error => self.draw_error(canvas, disks),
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
    serial_write_str("\n[INSTALLER] KrabOS 0.6 Aurora UEFI Installer started\n");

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

    let mut disks = [DiskInfo {
        bio: core::ptr::null_mut(),
        media_id: 0,
        total_sectors: 0,
        size_mb: 0,
        table: DiskTable::Empty,
    }; 8];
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

    let initial_mb = if num_disks > 0 { active_disks[0].size_mb } else { 64 };
    let initial_layout = DiskLayout::preset(LayoutPreset::Standard, initial_mb);

    let mut wiz = Wizard {
        step: Step::Region,
        field: 0,
        cfg: OsConfig::default_config(),
        disk_idx: 0,
        preset: LayoutPreset::Standard,
        layout: initial_layout,
        sel_part: 0,
        full_verify: true,
        done_btn: 0,
        done_parts: 0,
        error_msg: "",
        disk_msg: "",
        mouse_ok,
        mouse_x: (fb.width / 2) as i32,
        mouse_y: (fb.height / 2) as i32,
        prev_left: false,
    };

    let mut stats = InstallStats::empty();

    cache_wallpaper(&canvas, wiz.cfg.theme);
    wiz.redraw(&mut canvas, active_disks, &stats);
    serial_write_str("[INSTALLER] Sidebar wizard UI with GPT partition editor ready\n");

    let run_install = |wiz: &mut Wizard, canvas: &mut Canvas, stats: &mut InstallStats| {
        let target = active_disks[wiz.disk_idx];
        wiz.cfg.installed_disk_mb = target.size_mb;
        wiz.done_parts = 0;
        wiz.disk_msg = "";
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
            layout: &wiz.layout,
            full_verify: wiz.full_verify,
        };
        serial_write_str("[INSTALLER] Starting GPT/FAT32 install...\n");
        let res = install_krabos(&mut uefi_disk, &payload, |pct, msg| {
            let accent = wiz.cfg.theme.rgb();
            let (px, py) = wiz.draw_shell(
                canvas,
                3,
                wiz.t("Installing KrabOS 0.6...", "Установка KrabOS 0.6..."),
                wiz.t("Do not power off your virtual machine", "Не выключай виртуальную машину"),
                active_disks,
            );
            let cx = px + CX;
            canvas.draw_glass_panel(cx, py + 104, CW, 196, 14, 0x050814, 160, accent, 70, false);
            canvas.draw_str_bold(cx + 24, py + 126, msg, 0xFFFFFF, 1, 1);
            canvas.draw_progress(cx + 24, py + 160, CW - 48, 22, pct, accent);
            let mut pb = [0u8; 16];
            let mut pw = BufWriter::new(&mut pb);
            pw.u32(pct as u32);
            pw.byte(b'%');
            canvas.draw_str_bold(cx + 24, py + 198, core::str::from_utf8(&pw.buf[..pw.pos]).unwrap_or(""), accent, 2, 2);
            canvas.draw_str(cx + 24, py + 234, wiz.t("GPT layout + FAT32 ESP / DATA / RECOVERY + CRC32", "Разметка GPT + FAT32 ESP / DATA / RECOVERY + CRC32"), 0x94A3B8, None, 1, 1);
            canvas.draw_str(cx + 24, py + 258, wiz.t("Existing data on the selected disk is being overwritten", "Данные на выбранном диске перезаписываются"), 0x94A3B8, None, 1, 1);
            wiz.finish(canvas);
        });
        match res {
            Ok(s) => {
                *stats = s;
                wiz.done_parts = stats.partition_count;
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
                let px = (canvas.width() as i32 - WIN_W as i32) / 2;
                let py = (canvas.height() as i32 - WIN_H as i32) / 2;
                let rx = wiz.mouse_x - px;
                let ry = wiz.mouse_y - py;
                need_redraw = true;

                // Sidebar step navigation
                let mut sidebar_hit = false;
                if !matches!(wiz.step, Step::Done | Step::Error)
                    && rx >= SIDEBAR_X as i32
                    && rx < (SIDEBAR_X + SIDEBAR_W) as i32
                {
                    for i in 0..4usize {
                        let iy = SIDEBAR_Y + SIDEBAR_STEPS_Y + i * SIDEBAR_STEP_H;
                        if ry >= iy as i32 && ry < (iy + 40) as i32 {
                            match i {
                                0 => {
                                    wiz.step = Step::Region;
                                    wiz.field = 0;
                                }
                                1 => {
                                    wiz.step = Step::Account;
                                    wiz.field = 4;
                                }
                                2 => {
                                    wiz.step = Step::Disks;
                                    wiz.clamp_sel();
                                }
                                _ => {
                                    if !active_disks.is_empty() {
                                        wiz.step = Step::Review;
                                    }
                                }
                            }
                            wiz.disk_msg = "";
                            sidebar_hit = true;
                            break;
                        }
                    }
                }

                if !sidebar_hit {
                    match wiz.step {
                        Step::Region => {
                            if in_rect(rx, ry, CX, 96, CW, 46) {
                                wiz.field = 0;
                                wiz.cfg.lang = wiz.cfg.lang.toggle();
                                wiz.cfg.tz_offset_hours = if wiz.cfg.lang == Language::Ru { 3 } else { 0 };
                            } else if in_rect(rx, ry, CX, 152, CW, 46) {
                                wiz.field = 1;
                                if rx < (CX + CW / 2) as i32 {
                                    wiz.cfg.tz_offset_hours = (wiz.cfg.tz_offset_hours - 1).max(-12);
                                } else {
                                    wiz.cfg.tz_offset_hours = (wiz.cfg.tz_offset_hours + 1).min(14);
                                }
                            } else if in_rect(rx, ry, CX, 208, CW, 46) {
                                wiz.field = 2;
                                wiz.cfg.minimal_preset = !wiz.cfg.minimal_preset;
                            } else if in_rect(rx, ry, CX + CW - FOOTER_NEXT_W, FOOTER_Y, FOOTER_NEXT_W, BTN_H) {
                                wiz.step = Step::Account;
                                wiz.field = 4;
                            }
                        }
                        Step::Account => {
                            if in_rect(rx, ry, CX, 92, CW, 46) {
                                wiz.field = 0;
                            } else if in_rect(rx, ry, CX, 146, CW, 46) {
                                wiz.field = 1;
                            } else if in_rect(rx, ry, CX, 200, CW, 46) {
                                wiz.field = 2;
                                wiz.cfg.theme = wiz.cfg.theme.next();
                                cache_wallpaper(&canvas, wiz.cfg.theme);
                            } else if in_rect(rx, ry, CX, 254, CW, 46) {
                                wiz.field = 3;
                                if rx < (CX + CW / 2) as i32 {
                                    wiz.cfg.boot_timeout_secs = wiz.cfg.boot_timeout_secs.saturating_sub(1).max(1);
                                } else {
                                    wiz.cfg.boot_timeout_secs = (wiz.cfg.boot_timeout_secs + 1).min(30);
                                }
                            } else if in_rect(rx, ry, CX, ACCOUNT_SWATCH_Y, CW, ACCOUNT_SWATCH_H) {
                                for (i, t) in AccentTheme::ALL.iter().enumerate() {
                                    let sx = CX + i * ACCOUNT_SWATCH_STEP;
                                    if in_rect(rx, ry, sx, ACCOUNT_SWATCH_Y, ACCOUNT_SWATCH_W, ACCOUNT_SWATCH_H) {
                                        wiz.cfg.theme = *t;
                                        wiz.field = 2;
                                        cache_wallpaper(&canvas, wiz.cfg.theme);
                                        break;
                                    }
                                }
                            } else if in_rect(rx, ry, CX, FOOTER_Y, FOOTER_BACK_W, BTN_H) {
                                wiz.step = Step::Region;
                                wiz.field = 0;
                            } else if in_rect(rx, ry, CX + CW - FOOTER_NEXT_W, FOOTER_Y, FOOTER_NEXT_W, BTN_H) {
                                wiz.step = Step::Disks;
                                wiz.clamp_sel();
                                wiz.disk_msg = "";
                            }
                        }
                        Step::Disks if !active_disks.is_empty() => {
                            if in_rect(rx, ry, CX, DISK_SEL_Y, CW, DISK_SEL_H) {
                                let n = active_disks.len();
                                let next = if rx < (CX + CW / 2) as i32 {
                                    (wiz.disk_idx + 1) % n
                                } else {
                                    (wiz.disk_idx + n - 1) % n
                                };
                                wiz.select_disk(next, active_disks);
                            } else if in_rect(rx, ry, CX, PRESET_Y, 290, PRESET_H) {
                                let p = if rx < (CX + 145) as i32 { wiz.preset.prev() } else { wiz.preset.next() };
                                wiz.set_preset(p, active_disks);
                            } else if in_rect(rx, ry, CX + 302, PRESET_Y, 290, PRESET_H) {
                                wiz.full_verify = !wiz.full_verify;
                                wiz.disk_msg = "";
                            } else {
                                let mut row_hit = false;
                                for i in 0..wiz.layout.count {
                                    let ry0 = ROWS_Y + i * (ROW_H + ROW_GAP);
                                    if in_rect(rx, ry, CX, ry0, CW, ROW_H) {
                                        wiz.sel_part = i;
                                        row_hit = true;
                                        if in_rect(rx, ry, CX + ROW_MINUS_X, ry0 + 5, 28, 24) {
                                            wiz.resize_selected(-16, active_disks);
                                        } else if in_rect(rx, ry, CX + ROW_PLUS_X, ry0 + 5, 28, 24) {
                                            wiz.resize_selected(16, active_disks);
                                        } else if in_rect(rx, ry, CX + ROW_SIZE_X, ry0 + 5, ROW_SIZE_W, 24) {
                                            wiz.fill_selected(active_disks);
                                        } else if in_rect(rx, ry, CX + ROW_REMOVE_X, ry0 + 5, 28, 24) {
                                            wiz.remove_selected();
                                        } else {
                                            wiz.disk_msg = "";
                                        }
                                        break;
                                    }
                                }
                                if !row_hit {
                                    if in_rect(rx, ry, CX, ADD_Y, 140, ADD_H) {
                                        wiz.add_part(PartitionKind::Data, active_disks);
                                    } else if in_rect(rx, ry, CX + 152, ADD_Y, 180, ADD_H) {
                                        wiz.add_part(PartitionKind::Recovery, active_disks);
                                    } else if in_rect(rx, ry, CX, FOOTER_Y, FOOTER_BACK_W, BTN_H) {
                                        wiz.step = Step::Account;
                                        wiz.field = 4;
                                        wiz.disk_msg = "";
                                    } else if in_rect(rx, ry, CX + CW - FOOTER_NEXT_W, FOOTER_Y, FOOTER_NEXT_W, BTN_H) {
                                        wiz.step = Step::Review;
                                        wiz.disk_msg = "";
                                    }
                                }
                            }
                        }
                        Step::Review => {
                            if in_rect(rx, ry, CX, FOOTER_Y, FOOTER_BACK_W, BTN_H) {
                                wiz.step = Step::Disks;
                                wiz.disk_msg = "";
                            } else if in_rect(rx, ry, CX + CW - FOOTER_INSTALL_W, FOOTER_Y, FOOTER_INSTALL_W, BTN_H) {
                                run_install(&mut wiz, &mut canvas, &mut stats);
                            }
                        }
                        Step::Done => {
                            if in_rect(rx, ry, CX, FOOTER_Y, FOOTER_HALF_W, BTN_H) {
                                (rt.reset_system)(RESET_COLD, EFI_SUCCESS, 0, core::ptr::null());
                            } else if in_rect(rx, ry, CX + FOOTER_HALF_W + 12, FOOTER_Y, FOOTER_HALF_W, BTN_H) {
                                (rt.reset_system)(RESET_SHUTDOWN, EFI_SUCCESS, 0, core::ptr::null());
                            }
                        }
                        Step::Error => {
                            if in_rect(rx, ry, CX, FOOTER_Y, FOOTER_BACK_W, BTN_H) {
                                wiz.step = Step::Disks;
                                wiz.disk_msg = "";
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
                (SCAN_ESC, _) => {
                    wiz.step = Step::Region;
                    wiz.field = 0;
                }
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
                    wiz.clamp_sel();
                    wiz.disk_msg = "";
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
                        wiz.step = Step::Account;
                        wiz.field = 4;
                    }
                } else {
                    let n = wiz.layout.count.max(1);
                    match (key.scan_code, key.unicode_char) {
                        (SCAN_ESC, _) => {
                            wiz.step = Step::Account;
                            wiz.field = 4;
                            wiz.disk_msg = "";
                        }
                        (SCAN_UP, _) => {
                            wiz.sel_part = if wiz.sel_part == 0 { n - 1 } else { wiz.sel_part - 1 };
                            wiz.disk_msg = "";
                        }
                        (SCAN_DOWN, _) => {
                            wiz.sel_part = (wiz.sel_part + 1) % n;
                            wiz.disk_msg = "";
                        }
                        (SCAN_LEFT, _) => wiz.resize_selected(-16, active_disks),
                        (SCAN_RIGHT, _) => wiz.resize_selected(16, active_disks),
                        (_, 0x0D) | (_, 0x0A) => {
                            wiz.step = Step::Review;
                            wiz.disk_msg = "";
                        }
                        (_, 0x08) | (_, 0x7F) | (0x53, _) => wiz.remove_selected(),
                        (_, 0x61) | (_, 0x41) => wiz.add_part(PartitionKind::Data, active_disks),
                        (_, 0x72) | (_, 0x52) => wiz.add_part(PartitionKind::Recovery, active_disks),
                        (_, 0x70) | (_, 0x50) => wiz.set_preset(wiz.preset.next(), active_disks),
                        (_, 0x76) | (_, 0x56) => {
                            wiz.full_verify = !wiz.full_verify;
                            wiz.disk_msg = "";
                        }
                        (_, 0x64) | (_, 0x44) => wiz.select_disk((wiz.disk_idx + 1) % num_disks, active_disks),
                        (_, 0x6D) | (_, 0x4D) => wiz.fill_selected(active_disks),
                        _ => {}
                    }
                }
            }
            Step::Review => match (key.scan_code, key.unicode_char) {
                (SCAN_ESC, _) => {
                    wiz.step = Step::Disks;
                    wiz.disk_msg = "";
                }
                (_, 0x0D) | (_, 0x0A) => {
                    if !active_disks.is_empty() {
                        run_install(&mut wiz, &mut canvas, &mut stats);
                    }
                }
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
                (_, 0x0D) | (_, 0x0A) => {
                    wiz.step = Step::Disks;
                    wiz.disk_msg = "";
                }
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
