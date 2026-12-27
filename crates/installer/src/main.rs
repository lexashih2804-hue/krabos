#![no_std]
#![no_main]

use core::ffi::c_void;
use core::panic::PanicInfo;

use common::config::{AccentTheme, BufWriter, OsConfig};
use common::disk::{install_krabos, BlockDevice, InstallPayload, InstallStats, SECTOR_SIZE};
use common::gfx::Canvas;
use common::uefi::{
    init_gop, serial_init, serial_write_str, BlockIoProtocol, BootServices, Handle, InputKey,
    SystemTable, BLOCK_IO_PROTOCOL_GUID, BY_PROTOCOL, EFI_SUCCESS, RESET_COLD, RESET_SHUTDOWN,
    SCAN_DOWN, SCAN_ESC, SCAN_LEFT, SCAN_RIGHT, SCAN_UP,
};

static BOOTLOADER_EFI: &[u8] = include_bytes!(env!("KRABOS_BOOTLOADER_EFI"));
static KERNEL_BIN: &[u8] = include_bytes!(env!("KRABOS_KERNEL_BIN"));
static README_TXT: &[u8] = b"KrabOS 0.1 - Installed by KrabOS UEFI Installer\r\n\
\r\n\
Files:\r\n\
  \\EFI\\BOOT\\BOOTX64.EFI  - Custom KrabOS UEFI Bootloader\r\n\
  \\OS\\KERNEL.BIN          - Pure-Rust x86_64 Bare-Metal Kernel\r\n\
  \\OS\\OS.CFG              - Installation Config (host/user/theme/timeout)\r\n";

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
    block_size: u32,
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
        if !media.media_present || media.logical_partition || media.read_only {
            continue;
        }
        if media.block_size != 512 {
            continue;
        }
        let total_sectors = media.last_block.saturating_add(1);
        let size_mb = ((total_sectors * 512) / (1024 * 1024)) as u32;
        if size_mb < 42 {
            continue;
        }
        out[found] = DiskInfo {
            bio,
            media_id: media.media_id,
            total_sectors,
            size_mb,
            block_size: media.block_size,
        };
        found += 1;
    }
    let _ = (bs.free_pool)(handles as *mut c_void);
    found
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Configure,
    Confirm,
    Done,
    Error,
}

struct InstallerUi {
    screen: Screen,
    field: usize, // 0=disk, 1=hostname, 2=username, 3=theme, 4=timeout, 5=Install btn
    disk_idx: usize,
    cfg: OsConfig,
    done_btn: usize, // 0=Reboot, 1=Shutdown
    error_msg: &'static str,
}

impl InstallerUi {
    fn draw_frame(&self, canvas: &mut Canvas, title: &str, subtitle: &str) -> (usize, usize) {
        let accent = self.cfg.theme.rgb();
        let w = canvas.width();
        let h = canvas.height();
        let px = (w.saturating_sub(760)) / 2;
        let py = (h.saturating_sub(500)) / 2;
        canvas.clear(0x090D16);
        canvas.fill_rect(0, 0, w, 4, accent);
        canvas.draw_panel(px, py, 760, 500, 0x0F172A, 0x263449);
        canvas.draw_crab_logo(px + 28, py + 22, 4, accent);
        canvas.draw_str(px + 96, py + 24, title, 0xF8FAFC, None, 2, 2);
        canvas.draw_str(px + 96, py + 50, subtitle, 0x94A3B8, None, 1, 1);
        canvas.fill_rect(px + 24, py + 78, 712, 2, 0x1E293B);
        (px, py)
    }

    fn draw_configure(&self, canvas: &mut Canvas, disks: &[DiskInfo]) {
        let (px, py) = self.draw_frame(
            canvas,
            "KrabOS 0.1 Installer",
            "Pure-Rust OS  |  GPT Partitioner + FAT32 Formatter + Custom UEFI Bootloader",
        );
        let accent = self.cfg.theme.rgb();

        if disks.is_empty() {
            canvas.draw_str(
                px + 40,
                py + 130,
                "NO WRITABLE VIRTUAL DISK FOUND (>= 42 MiB, 512-byte sectors).",
                0xF87171,
                None,
                1,
                2,
            );
            canvas.draw_str(
                px + 40,
                py + 175,
                "Add a virtual SATA/NVMe/SCSI disk in VMware settings and reboot.",
                0xCBD5E1,
                None,
                1,
                1,
            );
            canvas.draw_str(px + 40, py + 215, "Press R to reboot, or Esc to power off.", 0x94A3B8, None, 1, 1);
            return;
        }

        let d = disks[self.disk_idx];
        let mut val_buf = [0u8; 64];

        let labels = [
            "Target Disk",
            "Hostname",
            "Username",
            "Accent Theme",
            "Boot Timeout",
            "Action",
        ];

        for i in 0..6 {
            let y = py + 104 + i * 54;
            let active = self.field == i;
            let bg = if active { 0x1E293B } else { 0x111A2E };
            canvas.draw_panel(px + 32, y, 696, 44, bg, if active { accent } else { 0x263449 });
            canvas.draw_str(px + 50, y + 18, labels[i], if active { accent } else { 0x94A3B8 }, None, 1, 1);

            let mut w = BufWriter::new(&mut val_buf);
            match i {
                0 => {
                    w.str("Disk #");
                    w.u32(self.disk_idx as u32);
                    w.str("  (");
                    w.u32(d.size_mb);
                    w.str(" MiB, ");
                    w.u32(d.block_size);
                    w.str("B blocks)");
                }
                1 => {
                    w.str(self.cfg.hostname());
                    if active { w.byte(b'_'); }
                }
                2 => {
                    w.str(self.cfg.username());
                    if active { w.byte(b'_'); }
                }
                3 => {
                    w.str("< ");
                    w.str(self.cfg.theme.label());
                    w.str(" >");
                }
                4 => {
                    w.str("< ");
                    w.u32(self.cfg.boot_timeout_secs as u32);
                    w.str(" seconds >");
                }
                _ => {
                    w.str("[ Continue to Install  -> ]");
                }
            }
            let val = core::str::from_utf8(&w.buf[..w.pos]).unwrap_or("");
            canvas.draw_str(px + 220, y + 18, val, 0xF8FAFC, None, 1, 1);
            if i == 3 {
                canvas.fill_rect(px + 660, y + 12, 42, 20, accent);
            }
        }

        // Embedded payload info + controls
        let mut info = [0u8; 80];
        let mut iw = BufWriter::new(&mut info);
        iw.str("Payload: BOOTX64.EFI ");
        iw.u32((BOOTLOADER_EFI.len() / 1024) as u32);
        iw.str(" KiB | KERNEL.BIN ");
        iw.u32((KERNEL_BIN.len() / 1024) as u32);
        iw.str(" KiB");
        canvas.draw_str(px + 32, py + 440, core::str::from_utf8(&iw.buf[..iw.pos]).unwrap_or(""), 0x64748B, None, 1, 1);
        canvas.draw_str(
            px + 32,
            py + 464,
            "Up/Down move | Left/Right change | Type hostname/user | Enter continue",
            0x94A3B8,
            None,
            1,
            1,
        );
    }

    fn draw_confirm(&self, canvas: &mut Canvas, disk: DiskInfo) {
        let (px, py) = self.draw_frame(
            canvas,
            "Confirm Disk Layout",
            "Review changes before writing GPT + FAT32 to the virtual disk",
        );
        let accent = self.cfg.theme.rgb();
        canvas.draw_panel(px + 36, py + 104, 688, 260, 0x0B1324, 0x334155);

        let mut buf = [0u8; 80];
        let mut w = BufWriter::new(&mut buf);
        w.str("Target: Disk #");
        w.u32(self.disk_idx as u32);
        w.str("  (");
        w.u32(disk.size_mb);
        w.str(" MiB, ");
        w.u64(disk.total_sectors);
        w.str(" sectors)");
        canvas.draw_str(px + 58, py + 126, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xFBBF24, None, 1, 1);

        let lines = [
            "WARNING: ALL EXISTING DATA ON THIS DISK WILL BE ERASED.",
            "",
            "1. LBA 0           Protective MBR (type 0xEE, sig 0x55AA)",
            "2. LBA 1..33       Primary GPT Header + Partition Array (CRC32)",
            "3. LBA 2048..      EFI System Partition (FAT32, KRABOS_ESP)",
            "4. \\EFI\\BOOT\\      Custom KrabOS UEFI Bootloader (BOOTX64.EFI)",
            "5. \\OS\\            KERNEL.BIN (ELF64) + OS.CFG + README.TXT",
            "6. End-33..End     Backup Partition Array + Backup GPT Header",
        ];
        for (i, line) in lines.iter().enumerate() {
            let color = if i == 0 { 0xF87171 } else { 0xE2E8F0 };
            canvas.draw_str(px + 58, py + 160 + i * 22, line, color, None, 1, 1);
        }

        canvas.draw_panel(px + 36, py + 390, 320, 46, accent, 0xFFFFFF);
        canvas.draw_str(px + 84, py + 409, "ENTER  ->  INSTALL NOW", 0x090D16, None, 1, 1);
        canvas.draw_panel(px + 404, py + 390, 320, 46, 0x1E293B, 0x475569);
        canvas.draw_str(px + 474, py + 409, "ESC  ->  GO BACK", 0xE2E8F0, None, 1, 1);
    }

    fn draw_done(&self, canvas: &mut Canvas, stats: &InstallStats) {
        let (px, py) = self.draw_frame(
            canvas,
            "Installation Complete!",
            "KrabOS 0.1 has been installed and verified on your virtual disk",
        );
        let accent = self.cfg.theme.rgb();
        canvas.draw_panel(px + 36, py + 104, 688, 224, 0x0B1324, 0x10B981);
        let mut buf = [0u8; 80];
        let mut y = py + 128;

        {
            let mut w = BufWriter::new(&mut buf);
            w.str("EFI System Partition: ");
            w.u32(stats.esp_mb);
            w.str(" MiB FAT32 (");
            w.u32(stats.clusters);
            w.str(" clusters)");
            canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0x34D399, None, 1, 1);
            y += 28;
        }
        {
            let mut w = BufWriter::new(&mut buf);
            w.str("Bootloader written:   ");
            w.u32(stats.bootloader_bytes as u32);
            w.str(" bytes  ->  \\EFI\\BOOT\\BOOTX64.EFI");
            canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None, 1, 1);
            y += 24;
        }
        {
            let mut w = BufWriter::new(&mut buf);
            w.str("Kernel written:       ");
            w.u32(stats.kernel_bytes as u32);
            w.str(" bytes  ->  \\OS\\KERNEL.BIN");
            canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None, 1, 1);
            y += 24;
        }
        {
            let mut w = BufWriter::new(&mut buf);
            w.str("Config written:       ");
            w.u32(stats.cfg_bytes as u32);
            w.str(" bytes  ->  \\OS\\OS.CFG (");
            w.str(self.cfg.username());
            w.str("@");
            w.str(self.cfg.hostname());
            w.str(")");
            canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xE2E8F0, None, 1, 1);
            y += 24;
        }
        {
            let mut w = BufWriter::new(&mut buf);
            w.str("GPT Header CRC32:     0x");
            w.hex64(stats.gpt_crc32 as u64, 8);
            w.str("  [READ-BACK VERIFIED]");
            canvas.draw_str(px + 58, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), accent, None, 1, 1);
        }

        canvas.draw_str(
            px + 36,
            py + 350,
            "Next: Disconnect/eject the installer ISO in VMware, then reboot into KrabOS!",
            0xFBBF24,
            None,
            1,
            1,
        );

        let b0_bg = if self.done_btn == 0 { accent } else { 0x1E293B };
        let b0_fg = if self.done_btn == 0 { 0x090D16 } else { 0xE2E8F0 };
        let b1_bg = if self.done_btn == 1 { accent } else { 0x1E293B };
        let b1_fg = if self.done_btn == 1 { 0x090D16 } else { 0xE2E8F0 };
        canvas.draw_panel(px + 36, py + 394, 320, 48, b0_bg, accent);
        canvas.draw_str(px + 132, py + 414, "Reboot VM", b0_fg, None, 1, 1);
        canvas.draw_panel(px + 404, py + 394, 320, 48, b1_bg, 0x475569);
        canvas.draw_str(px + 500, py + 414, "Power Off", b1_fg, None, 1, 1);
    }

    fn draw_error(&self, canvas: &mut Canvas) {
        let (px, py) = self.draw_frame(canvas, "Installation Failed", "An error occurred while writing to disk");
        canvas.draw_str(px + 40, py + 150, self.error_msg, 0xF87171, None, 1, 2);
        canvas.draw_str(px + 40, py + 220, "Press Enter to return, or Esc to power off.", 0xCBD5E1, None, 1, 1);
    }
}

fn edit_field_char(buf: &mut [u8; 32], len: &mut usize, ch: u8) {
    if *len < 20 && (ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_') {
        buf[*len] = ch;
        *len += 1;
    }
}

#[no_mangle]
pub extern "efiapi" fn efi_main(_image_handle: Handle, system_table: *mut SystemTable) -> usize {
    serial_init();
    serial_write_str("\n[INSTALLER] KrabOS 0.1 UEFI Installer started\n");

    let st = unsafe { &*system_table };
    let bs = unsafe { &*st.boot_services };
    let rt = unsafe { &*st.runtime_services };
    let _ = (bs.set_watchdog_timer)(0, 0, 0, core::ptr::null());

    let Some((_gop, fb)) = (unsafe { init_gop(bs) }) else {
        serial_write_str("[INSTALLER] FATAL: GOP unavailable\n");
        loop {
            unsafe { core::arch::asm!("hlt") };
        }
    };
    let mut canvas = Canvas::new(fb);

    let mut disks = [DiskInfo {
        bio: core::ptr::null_mut(),
        media_id: 0,
        total_sectors: 0,
        size_mb: 0,
        block_size: 0,
    }; 8];
    let num_disks = unsafe { find_target_disks(bs, &mut disks) };
    let active_disks = &disks[..num_disks];

    {
        let mut sbuf = [0u8; 64];
        let mut sw = BufWriter::new(&mut sbuf);
        sw.str("[INSTALLER] Writable disks found: ");
        sw.u32(num_disks as u32);
        sw.str("\n");
        serial_write_str(core::str::from_utf8(&sw.buf[..sw.pos]).unwrap_or(""));
        for (i, d) in active_disks.iter().enumerate() {
            let mut db = [0u8; 64];
            let mut dw = BufWriter::new(&mut db);
            dw.str("[INSTALLER] Disk #");
            dw.u32(i as u32);
            dw.str(": ");
            dw.u32(d.size_mb);
            dw.str(" MiB\n");
            serial_write_str(core::str::from_utf8(&dw.buf[..dw.pos]).unwrap_or(""));
        }
    }

    let mut ui = InstallerUi {
        screen: Screen::Configure,
        field: 5, // default focus on Continue so a single Enter advances nicely
        disk_idx: 0,
        cfg: OsConfig::default_config(),
        done_btn: 0,
        error_msg: "",
    };
    let mut stats = InstallStats {
        esp_mb: 0,
        clusters: 0,
        bootloader_bytes: 0,
        kernel_bytes: 0,
        cfg_bytes: 0,
        gpt_crc32: 0,
    };

    ui.draw_configure(&mut canvas, active_disks);
    serial_write_str("[INSTALLER] Wizard UI ready (awaiting user input)\n");

    loop {
        let mut key = InputKey {
            scan_code: 0,
            unicode_char: 0,
        };
        let con_in = unsafe { &mut *st.con_in };
        if (con_in.read_key_stroke)(con_in, &mut key) != EFI_SUCCESS {
            let _ = (bs.stall)(25_000);
            continue;
        }

        match ui.screen {
            Screen::Configure => {
                if active_disks.is_empty() {
                    if key.unicode_char == b'r' as u16 || key.unicode_char == b'R' as u16 {
                        (rt.reset_system)(RESET_COLD, EFI_SUCCESS, 0, core::ptr::null());
                    } else if key.scan_code == SCAN_ESC {
                        (rt.reset_system)(RESET_SHUTDOWN, EFI_SUCCESS, 0, core::ptr::null());
                    }
                    continue;
                }
                match (key.scan_code, key.unicode_char) {
                    (SCAN_UP, _) => ui.field = if ui.field == 0 { 5 } else { ui.field - 1 },
                    (SCAN_DOWN, _) | (_, 0x09) => ui.field = (ui.field + 1) % 6,
                    (SCAN_LEFT, _) => match ui.field {
                        0 => ui.disk_idx = if ui.disk_idx == 0 { num_disks - 1 } else { ui.disk_idx - 1 },
                        3 => {
                            let idx = AccentTheme::ALL.iter().position(|&t| t == ui.cfg.theme).unwrap_or(0);
                            ui.cfg.theme = AccentTheme::ALL[(idx + 3) % 4];
                        }
                        4 => ui.cfg.boot_timeout_secs = ui.cfg.boot_timeout_secs.saturating_sub(1).max(1),
                        _ => {}
                    },
                    (SCAN_RIGHT, _) => match ui.field {
                        0 => ui.disk_idx = (ui.disk_idx + 1) % num_disks,
                        3 => ui.cfg.theme = ui.cfg.theme.next(),
                        4 => ui.cfg.boot_timeout_secs = (ui.cfg.boot_timeout_secs + 1).min(30),
                        _ => {}
                    },
                    (_, 0x08) => match ui.field {
                        1 if ui.cfg.hostname_len > 1 => ui.cfg.hostname_len -= 1,
                        2 if ui.cfg.username_len > 1 => ui.cfg.username_len -= 1,
                        _ => {}
                    },
                    (_, 0x0D) | (_, 0x0A) => {
                        ui.screen = Screen::Confirm;
                        ui.draw_confirm(&mut canvas, active_disks[ui.disk_idx]);
                        continue;
                    }
                    (_, ch) if ch >= 0x20 && ch <= 0x7E => match ui.field {
                        1 => edit_field_char(&mut ui.cfg.hostname, &mut ui.cfg.hostname_len, ch as u8),
                        2 => edit_field_char(&mut ui.cfg.username, &mut ui.cfg.username_len, ch as u8),
                        _ => {}
                    },
                    _ => {}
                }
                ui.draw_configure(&mut canvas, active_disks);
            }
            Screen::Confirm => match (key.scan_code, key.unicode_char) {
                (SCAN_ESC, _) => {
                    ui.screen = Screen::Configure;
                    ui.draw_configure(&mut canvas, active_disks);
                }
                (_, 0x0D) | (_, 0x0A) => {
                    let target = active_disks[ui.disk_idx];
                    ui.cfg.installed_disk_mb = target.size_mb;
                    let (px, py) = ui.draw_frame(
                        &mut canvas,
                        "Installing KrabOS 0.1...",
                        "Partitioning GPT, formatting FAT32, writing bootloader & kernel",
                    );
                    let accent = ui.cfg.theme.rgb();
                    let mut uefi_disk = UefiDisk {
                        bio: target.bio,
                        media_id: target.media_id,
                        total_sectors: target.total_sectors,
                        scratch: AlignedSector([0; SECTOR_SIZE]),
                    };
                    let payload = InstallPayload {
                        bootloader_efi: BOOTLOADER_EFI,
                        kernel_bin: KERNEL_BIN,
                        config: &ui.cfg,
                        readme: README_TXT,
                    };
                    serial_write_str("[INSTALLER] Starting GPT + FAT32 install...\n");
                    let res = install_krabos(&mut uefi_disk, &payload, |pct, msg| {
                        canvas.fill_rect(px + 36, py + 150, 688, 30, 0x0F172A);
                        canvas.draw_str(px + 36, py + 156, msg, 0xE2E8F0, None, 1, 1);
                        canvas.draw_progress(px + 36, py + 190, 688, 32, pct, accent);
                        let mut pbuf = [0u8; 16];
                        let mut pw = BufWriter::new(&mut pbuf);
                        pw.u32(pct as u32);
                        pw.byte(b'%');
                        canvas.fill_rect(px + 36, py + 234, 120, 24, 0x0F172A);
                        canvas.draw_str(px + 36, py + 238, core::str::from_utf8(&pw.buf[..pw.pos]).unwrap_or(""), accent, None, 1, 1);
                    });
                    match res {
                        Ok(s) => {
                            stats = s;
                            serial_write_str("[INSTALLER] Install complete and verified!\n");
                            ui.screen = Screen::Done;
                            ui.draw_done(&mut canvas, &stats);
                        }
                        Err(e) => {
                            serial_write_str("[INSTALLER] FAILED: ");
                            serial_write_str(e);
                            serial_write_str("\n");
                            ui.error_msg = e;
                            ui.screen = Screen::Error;
                            ui.draw_error(&mut canvas);
                        }
                    }
                }
                _ => {}
            },
            Screen::Done => match (key.scan_code, key.unicode_char) {
                (SCAN_LEFT, _) | (SCAN_RIGHT, _) | (_, 0x09) => {
                    ui.done_btn = 1 - ui.done_btn;
                    ui.draw_done(&mut canvas, &stats);
                }
                (_, 0x0D) | (_, 0x0A) => {
                    if ui.done_btn == 0 {
                        (rt.reset_system)(RESET_COLD, EFI_SUCCESS, 0, core::ptr::null());
                    } else {
                        (rt.reset_system)(RESET_SHUTDOWN, EFI_SUCCESS, 0, core::ptr::null());
                    }
                }
                _ => {}
            },
            Screen::Error => match (key.scan_code, key.unicode_char) {
                (SCAN_ESC, _) => (rt.reset_system)(RESET_SHUTDOWN, EFI_SUCCESS, 0, core::ptr::null()),
                (_, 0x0D) | (_, 0x0A) => {
                    ui.screen = Screen::Configure;
                    ui.draw_configure(&mut canvas, active_disks);
                }
                _ => {}
            },
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    serial_write_str("[INSTALLER] PANIC!\n");
    loop {
        unsafe { core::arch::asm!("hlt") };
    }
}
