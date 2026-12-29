#![no_std]
#![no_main]

use core::ffi::c_void;
use core::panic::PanicInfo;

use common::bootinfo::{
    BootInfo, MemRegion, BOOT_INFO_MAGIC, BOOT_MODE_NORMAL, BOOT_MODE_SAFE, BOOT_MODE_VERBOSE,
    MAX_CFG_BYTES, MAX_MEM_REGIONS,
};
use common::config::{BufWriter, Language, OsConfig};
use common::gfx::{aurora_pixel, Canvas};
use common::uefi::{
    find_rsdp, init_gop, serial_init, serial_write_str, BootServices, FileProtocol, Handle,
    InputKey, LoadedImageProtocol, MemoryDescriptor, SimpleFileSystemProtocol, SystemTable,
    ALLOCATE_ANY_PAGES, EFI_BUFFER_TOO_SMALL, EFI_CONVENTIONAL_MEMORY, EFI_FILE_MODE_READ,
    EFI_LOADER_CODE, EFI_LOADER_DATA, EFI_SUCCESS, LOADED_IMAGE_PROTOCOL_GUID, RESET_COLD,
    RESET_SHUTDOWN, SCAN_DOWN, SCAN_UP, SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
};

const MAX_KERNEL_BYTES: usize = 4 * 1024 * 1024;
const MAX_W: usize = 1280;
const MAX_H: usize = 800;

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const DT_NULL: i64 = 0;
const DT_RELA: i64 = 7;
const DT_RELASZ: i64 = 8;
const R_X86_64_RELATIVE: u32 = 8;

static mut BOOT_INFO: BootInfo = BootInfo::empty();

#[repr(C, align(4096))]
struct FbBuf([u32; MAX_W * MAX_H]);

static mut BACKBUF: FbBuf = FbBuf([0; MAX_W * MAX_H]);
static mut WALLBUF: FbBuf = FbBuf([0; MAX_W * MAX_H]);

#[inline]
fn u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
#[inline]
fn u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}
#[inline]
fn u64_le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off], b[off + 1], b[off + 2], b[off + 3], b[off + 4], b[off + 5], b[off + 6], b[off + 7],
    ])
}

fn utf16_lit(s: &str, out: &mut [u16]) {
    let mut i = 0;
    for b in s.bytes() {
        if i + 1 >= out.len() {
            break;
        }
        out[i] = b as u16;
        i += 1;
    }
    out[i] = 0;
}

unsafe fn open_boot_volume(
    image: Handle,
    bs: &BootServices,
) -> Result<*mut FileProtocol, &'static str> {
    let mut li_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(image, &LOADED_IMAGE_PROTOCOL_GUID, &mut li_ptr) != EFI_SUCCESS
        || li_ptr.is_null()
    {
        return Err("LoadedImageProtocol unavailable");
    }
    let li = &*(li_ptr as *mut LoadedImageProtocol);
    let mut fs_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(li.device_handle, &SIMPLE_FILE_SYSTEM_PROTOCOL_GUID, &mut fs_ptr)
        != EFI_SUCCESS
        || fs_ptr.is_null()
    {
        return Err("SimpleFileSystemProtocol unavailable");
    }
    let sfs = &mut *(fs_ptr as *mut SimpleFileSystemProtocol);
    let mut root: *mut FileProtocol = core::ptr::null_mut();
    if (sfs.open_volume)(sfs, &mut root) != EFI_SUCCESS || root.is_null() {
        return Err("open_volume failed");
    }
    Ok(root)
}

unsafe fn read_file_into(
    root: *mut FileProtocol,
    path_ascii: &str,
    dst: *mut u8,
    max_len: usize,
) -> Result<usize, &'static str> {
    let mut wpath = [0u16; 64];
    utf16_lit(path_ascii, &mut wpath);
    let mut file: *mut FileProtocol = core::ptr::null_mut();
    if ((*root).open)(root, &mut file, wpath.as_ptr(), EFI_FILE_MODE_READ, 0) != EFI_SUCCESS
        || file.is_null()
    {
        return Err("File open failed");
    }
    let mut total = 0usize;
    loop {
        if total >= max_len {
            let _ = ((*file).close)(file);
            return Err("File exceeds buffer");
        }
        let mut chunk = (max_len - total).min(64 * 1024);
        let st = ((*file).read)(file, &mut chunk, dst.add(total) as *mut c_void);
        if st != EFI_SUCCESS {
            let _ = ((*file).close)(file);
            return Err("File read failed");
        }
        if chunk == 0 {
            break;
        }
        total += chunk;
    }
    let _ = ((*file).close)(file);
    Ok(total)
}

unsafe fn load_elf64_kernel(bs: &BootServices, data: &[u8]) -> Result<(u64, u64), &'static str> {
    if data.len() < 64 || &data[0..4] != b"\x7FELF" || data[4] != 2 || data[5] != 1 {
        return Err("Invalid ELF64 kernel");
    }
    if u16_le(data, 18) != 0x3E {
        return Err("Kernel must target x86_64");
    }
    let e_entry = u64_le(data, 24);
    let e_phoff = u64_le(data, 32) as usize;
    let e_phentsize = u16_le(data, 54) as usize;
    let e_phnum = u16_le(data, 56) as usize;

    let mut min_va = u64::MAX;
    let mut max_va = 0u64;
    let mut dyn_vaddr = None;
    let mut dyn_size = 0usize;

    for i in 0..e_phnum {
        let off = e_phoff + i * e_phentsize;
        if off + 56 > data.len() {
            return Err("Truncated program header");
        }
        let p_type = u32_le(data, off);
        let p_vaddr = u64_le(data, off + 16);
        let p_memsz = u64_le(data, off + 40);
        if p_type == PT_LOAD && p_memsz > 0 {
            if p_vaddr < min_va {
                min_va = p_vaddr;
            }
            if p_vaddr + p_memsz > max_va {
                max_va = p_vaddr + p_memsz;
            }
        } else if p_type == PT_DYNAMIC {
            dyn_vaddr = Some(p_vaddr);
            dyn_size = p_memsz as usize;
        }
    }
    if min_va == u64::MAX || max_va <= min_va {
        return Err("No PT_LOAD segments");
    }

    let pages = ((max_va - min_va) as usize).div_ceil(4096);
    let mut load_base = 0u64;
    if (bs.allocate_pages)(ALLOCATE_ANY_PAGES, EFI_LOADER_CODE, pages, &mut load_base)
        != EFI_SUCCESS
    {
        return Err("AllocatePages failed for kernel");
    }
    core::ptr::write_bytes(load_base as *mut u8, 0, pages * 4096);

    for i in 0..e_phnum {
        let off = e_phoff + i * e_phentsize;
        if u32_le(data, off) != PT_LOAD {
            continue;
        }
        let p_offset = u64_le(data, off + 8) as usize;
        let p_vaddr = u64_le(data, off + 16);
        let p_filesz = u64_le(data, off + 32) as usize;
        let p_memsz = u64_le(data, off + 40) as usize;
        if p_memsz == 0 {
            continue;
        }
        if p_offset + p_filesz > data.len() {
            return Err("Segment extends past ELF file");
        }
        core::ptr::copy_nonoverlapping(
            data.as_ptr().add(p_offset),
            (load_base + (p_vaddr - min_va)) as *mut u8,
            p_filesz,
        );
    }

    let load_bias = load_base.wrapping_sub(min_va);
    if let Some(dv) = dyn_vaddr {
        let dyn_ptr = (load_base + (dv - min_va)) as *const u8;
        let mut rela_addr = 0u64;
        let mut rela_sz = 0usize;
        let mut pos = 0usize;
        while pos + 16 <= dyn_size {
            let tag = i64::from_le_bytes(core::slice::from_raw_parts(dyn_ptr.add(pos), 8).try_into().unwrap());
            let val = u64::from_le_bytes(core::slice::from_raw_parts(dyn_ptr.add(pos + 8), 8).try_into().unwrap());
            if tag == DT_NULL {
                break;
            } else if tag == DT_RELA {
                rela_addr = val;
            } else if tag == DT_RELASZ {
                rela_sz = val as usize;
            }
            pos += 16;
        }
        if rela_addr != 0 && rela_sz > 0 {
            let rela_ptr = (load_base + (rela_addr - min_va)) as *const u8;
            let mut roff = 0usize;
            while roff + 24 <= rela_sz {
                let r_offset = u64::from_le_bytes(core::slice::from_raw_parts(rela_ptr.add(roff), 8).try_into().unwrap());
                let r_info = u64::from_le_bytes(core::slice::from_raw_parts(rela_ptr.add(roff + 8), 8).try_into().unwrap());
                let r_addend = i64::from_le_bytes(core::slice::from_raw_parts(rela_ptr.add(roff + 16), 8).try_into().unwrap());
                if (r_info & 0xFFFF_FFFF) as u32 == R_X86_64_RELATIVE {
                    let target = (load_base + (r_offset - min_va)) as *mut u64;
                    target.write_unaligned((load_bias as i64).wrapping_add(r_addend) as u64);
                }
                roff += 24;
            }
        }
    }

    Ok((load_base, load_base + (e_entry - min_va)))
}

fn cache_wallpaper(canvas: &Canvas, cfg: &OsConfig) {
    let w = canvas.width().min(MAX_W);
    let h = canvas.height().min(MAX_H);
    let wp = unsafe { core::ptr::addr_of_mut!(WALLBUF.0) as *mut u32 };
    let bgr = canvas.fb.is_bgr != 0;
    for y in 0..h {
        for x in 0..w {
            let rgb = aurora_pixel(x, y, w, h, cfg.theme);
            let encoded = if bgr {
                rgb & 0x00FF_FFFF
            } else {
                ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF)
            };
            unsafe { *wp.add(y * w + x) = encoded };
        }
    }
}

fn draw_boot_menu(
    canvas: &mut Canvas,
    cfg: &OsConfig,
    selected: usize,
    countdown: Option<u32>,
    kernel_size: usize,
) {
    let accent = cfg.theme.rgb();
    let ru = cfg.lang == Language::Ru;
    let w = canvas.width();
    let h = canvas.height();

    if let Some(bb) = canvas.backbuf {
        let wp = unsafe { core::ptr::addr_of!(WALLBUF.0) as *const u32 };
        unsafe { core::ptr::copy_nonoverlapping(wp, bb, w.min(MAX_W) * h.min(MAX_H)) };
    } else {
        canvas.draw_aurora_wallpaper(cfg.theme);
    }

    let cw = 640usize;
    let ch = 412usize;
    let px = w.saturating_sub(cw) / 2;
    let py = h.saturating_sub(ch) / 2;

    canvas.draw_glass_panel(px, py, cw, ch, 16, 0x0B1122, 185, 0xFFFFFF, 55, true);
    canvas.draw_crab_logo(px + 30, py + 28, 4, accent);
    canvas.draw_str_bold(px + 96, py + 30, "KrabOS 0.6", 0xFFFFFF, 2, 2);
    canvas.draw_str(
        px + 96,
        py + 54,
        if ru { "Менеджер загрузки UEFI" } else { "UEFI Boot Manager" },
        0xCBD5E1,
        None,
        1,
        1,
    );

    let mut badge = [0u8; 64];
    let mut bw = BufWriter::new(&mut badge);
    bw.str(cfg.username());
    bw.str("@");
    bw.str(cfg.hostname());
    bw.str("  •  ");
    bw.u32((kernel_size / 1024) as u32);
    bw.str(" KiB");
    let bstr = core::str::from_utf8(&bw.buf[..bw.pos]).unwrap_or("");
    let bwid = Canvas::text_width(bstr, 1) + 22;
    canvas.fill_rounded_rect_alpha(px + cw - bwid - 26, py + 34, bwid, 26, 13, 0xFFFFFF, 22);
    canvas.draw_str(px + cw - bwid - 15, py + 43, bstr, 0xE2E8F0, None, 1, 1);

    let items: [&str; 5] = if ru {
        [
            "Запустить KrabOS 0.6  (Обычный режим)",
            "Запустить KrabOS 0.6  (Подробный лог)",
            "Запустить KrabOS 0.6  (Безопасный режим)",
            "Перезагрузить компьютер",
            "Выключить питание",
        ]
    } else {
        [
            "Start KrabOS 0.6  (Normal Mode)",
            "Start KrabOS 0.6  (Verbose Serial)",
            "Start KrabOS 0.6  (Safe Mode)",
            "Restart System",
            "Power Off",
        ]
    };

    for (i, label) in items.iter().enumerate() {
        let iy = py + 104 + i * 48;
        if i == selected {
            canvas.fill_rounded_rect_alpha(px + 28, iy, cw - 56, 38, 10, accent, 52);
            canvas.stroke_rounded_rect_alpha(px + 28, iy, cw - 56, 38, 10, accent, 200);
            canvas.fill_rounded_rect(px + 34, iy + 9, 4, 20, 2, accent);
            canvas.draw_str_bold(px + 52, iy + 15, label, 0xFFFFFF, 1, 1);
        } else {
            canvas.fill_rounded_rect_alpha(px + 28, iy, cw - 56, 38, 10, 0xFFFFFF, 10);
            canvas.draw_str(px + 52, iy + 15, label, 0xCBD5E1, None, 1, 1);
        }
    }

    // Countdown / hint footer
    let total_ms = cfg.boot_timeout_secs.max(1) as usize;
    let pct = countdown.map(|s| ((s as usize) * 100) / total_ms).unwrap_or(0);
    canvas.draw_progress(px + 28, py + 354, cw - 56, 8, pct, accent);

    let mut foot = [0u8; 96];
    let mut fw = BufWriter::new(&mut foot);
    if let Some(secs) = countdown {
        if ru {
            fw.str("Автозапуск через ");
            fw.u32(secs);
            fw.str(" с  •  ↑/↓ выбор, Enter старт");
        } else {
            fw.str("Auto-starting in ");
            fw.u32(secs);
            fw.str("s  •  Up/Down select, Enter boot");
        }
    } else if ru {
        fw.str("Таймер остановлен  •  ↑/↓ выбор, Enter подтвердить");
    } else {
        fw.str("Countdown paused  •  Up/Down select, Enter confirm");
    }
    canvas.draw_str(
        px + 28,
        py + 374,
        core::str::from_utf8(&fw.buf[..fw.pos]).unwrap_or(""),
        accent,
        None,
        1,
        1,
    );
    canvas.present();
}

fn show_error(canvas: &mut Canvas, msg: &str) {
    serial_write_str("[BOOT] ERROR: ");
    serial_write_str(msg);
    serial_write_str("\n");
    canvas.clear(0x2B0909);
    canvas.draw_str_bold(40, 60, "KRABOS BOOTLOADER ERROR", 0xFFFFFF, 2, 2);
    canvas.draw_str(40, 110, msg, 0xFCA5A5, None, 1, 2);
    canvas.present();
}

#[no_mangle]
pub extern "efiapi" fn efi_main(image_handle: Handle, system_table: *mut SystemTable) -> usize {
    serial_init();
    serial_write_str("\n[BOOT] KrabOS 0.6 UEFI Bootloader started\n");

    let st = unsafe { &*system_table };
    let bs = unsafe { &*st.boot_services };
    let rt = unsafe { &*st.runtime_services };
    let _ = (bs.set_watchdog_timer)(0, 0, 0, core::ptr::null());

    let Some((_gop, fb)) = (unsafe { init_gop(bs) }) else {
        serial_write_str("[BOOT] FATAL: GOP not found\n");
        loop {
            unsafe { core::arch::asm!("hlt") };
        }
    };
    let mut canvas = if (fb.width as usize) <= MAX_W && (fb.height as usize) <= MAX_H {
        Canvas::with_backbuffer(fb, unsafe { core::ptr::addr_of_mut!(BACKBUF.0) as *mut u32 })
    } else {
        Canvas::new(fb)
    };

    let root = match unsafe { open_boot_volume(image_handle, bs) } {
        Ok(r) => r,
        Err(e) => {
            show_error(&mut canvas, e);
            loop { unsafe { core::arch::asm!("hlt") }; }
        }
    };

    let mut cfg_buf = [0u8; MAX_CFG_BYTES];
    let cfg_len = unsafe {
        read_file_into(root, "\\SYSTEM\\OS.CFG", cfg_buf.as_mut_ptr(), MAX_CFG_BYTES)
            .or_else(|_| read_file_into(root, "\\OS\\OS.CFG", cfg_buf.as_mut_ptr(), MAX_CFG_BYTES))
            .unwrap_or(0)
    };
    let cfg_str = core::str::from_utf8(&cfg_buf[..cfg_len]).unwrap_or("");
    let cfg = OsConfig::parse(cfg_str);
    serial_write_str("[BOOT] Config: ");
    serial_write_str(cfg.username());
    serial_write_str("@");
    serial_write_str(cfg.hostname());
    serial_write_str("\n");

    let mut kbuf_pages_addr = 0u64;
    let kbuf_pages = MAX_KERNEL_BYTES / 4096;
    if (bs.allocate_pages)(ALLOCATE_ANY_PAGES, EFI_LOADER_DATA, kbuf_pages, &mut kbuf_pages_addr)
        != EFI_SUCCESS
    {
        show_error(&mut canvas, "Out of memory for kernel buffer");
        loop { unsafe { core::arch::asm!("hlt") }; }
    }
    let kernel_len = match unsafe {
        read_file_into(root, "\\SYSTEM\\KERNEL.BIN", kbuf_pages_addr as *mut u8, MAX_KERNEL_BYTES)
            .or_else(|_| read_file_into(root, "\\OS\\KERNEL.BIN", kbuf_pages_addr as *mut u8, MAX_KERNEL_BYTES))
    } {
        Ok(n) if n > 64 => n,
        _ => {
            show_error(&mut canvas, "Failed to read \\SYSTEM\\KERNEL.BIN");
            loop { unsafe { core::arch::asm!("hlt") }; }
        }
    };
    serial_write_str("[BOOT] Read \\SYSTEM\\KERNEL.BIN OK\n");

    cache_wallpaper(&canvas, &cfg);

    let mut selected = 0usize;
    let mut remaining_ms: i32 = (cfg.boot_timeout_secs as i32) * 1000;
    let mut countdown_active = true;
    let mut last_shown_sec = cfg.boot_timeout_secs as u32;
    draw_boot_menu(&mut canvas, &cfg, selected, Some(last_shown_sec), kernel_len);

    let boot_mode = loop {
        let mut key = InputKey { scan_code: 0, unicode_char: 0 };
        let con_in = unsafe { &mut *st.con_in };
        if (con_in.read_key_stroke)(con_in, &mut key) == EFI_SUCCESS {
            countdown_active = false;
            match (key.scan_code, key.unicode_char) {
                (SCAN_UP, _) => selected = if selected == 0 { 4 } else { selected - 1 },
                (SCAN_DOWN, _) => selected = (selected + 1) % 5,
                (_, 0x0D) | (_, 0x0A) => match selected {
                    0 => break BOOT_MODE_NORMAL,
                    1 => break BOOT_MODE_VERBOSE,
                    2 => break BOOT_MODE_SAFE,
                    3 => (rt.reset_system)(RESET_COLD, EFI_SUCCESS, 0, core::ptr::null()),
                    _ => (rt.reset_system)(RESET_SHUTDOWN, EFI_SUCCESS, 0, core::ptr::null()),
                },
                (_, 0x31..=0x33) => break (key.unicode_char - b'1' as u16) as u32,
                _ => {}
            }
            draw_boot_menu(&mut canvas, &cfg, selected, None, kernel_len);
        }

        if countdown_active {
            if remaining_ms <= 0 {
                break BOOT_MODE_NORMAL;
            }
            let cur_sec = ((remaining_ms + 999) / 1000) as u32;
            if cur_sec != last_shown_sec {
                last_shown_sec = cur_sec;
                draw_boot_menu(&mut canvas, &cfg, selected, Some(cur_sec), kernel_len);
            }
            let _ = (bs.stall)(100_000);
            remaining_ms -= 100;
        } else {
            let _ = (bs.stall)(30_000);
        }
    };

    serial_write_str("[BOOT] Loading ELF64 kernel into memory...\n");
    let kslice = unsafe { core::slice::from_raw_parts(kbuf_pages_addr as *const u8, kernel_len) };
    let (_kbase, entry_addr) = match unsafe { load_elf64_kernel(bs, kslice) } {
        Ok(res) => res,
        Err(e) => {
            show_error(&mut canvas, e);
            loop { unsafe { core::arch::asm!("hlt") }; }
        }
    };
    let _ = (bs.free_pages)(kbuf_pages_addr, kbuf_pages);

    let rsdp = find_rsdp(st);
    unsafe {
        BOOT_INFO.magic = BOOT_INFO_MAGIC;
        BOOT_INFO.version = 1;
        BOOT_INFO.boot_mode = boot_mode;
        BOOT_INFO.fb = fb;
        BOOT_INFO.rsdp = rsdp;
        BOOT_INFO.cfg_len = cfg_len.min(MAX_CFG_BYTES) as u32;
        BOOT_INFO.cfg_bytes[..cfg_len.min(MAX_CFG_BYTES)]
            .copy_from_slice(&cfg_buf[..cfg_len.min(MAX_CFG_BYTES)]);
    }

    let mmap_size = 64 * 1024usize;
    let mut mmap_addr = 0u64;
    if (bs.allocate_pages)(ALLOCATE_ANY_PAGES, EFI_LOADER_DATA, mmap_size / 4096, &mut mmap_addr)
        != EFI_SUCCESS
    {
        show_error(&mut canvas, "Failed to allocate memory map buffer");
        loop { unsafe { core::arch::asm!("hlt") }; }
    }

    serial_write_str("[BOOT] Exiting UEFI Boot Services and jumping to kernel!\n");
    let mut map_key = 0usize;
    let mut desc_size = 0usize;
    let mut desc_ver = 0u32;
    let mut exited = false;
    for _ in 0..3 {
        let mut cur_size = mmap_size;
        let st_mm = (bs.get_memory_map)(
            &mut cur_size,
            mmap_addr as *mut MemoryDescriptor,
            &mut map_key,
            &mut desc_size,
            &mut desc_ver,
        );
        if st_mm != EFI_SUCCESS && st_mm != EFI_BUFFER_TOO_SMALL {
            break;
        }
        if st_mm == EFI_SUCCESS && desc_size > 0 {
            let count = cur_size / desc_size;
            let mut total_bytes = 0u64;
            let mut usable_bytes = 0u64;
            let mut saved = 0usize;
            for i in 0..count {
                let d = unsafe {
                    &*((mmap_addr as *const u8).add(i * desc_size) as *const MemoryDescriptor)
                };
                if d.typ == EFI_CONVENTIONAL_MEMORY
                    || d.typ == EFI_LOADER_CODE as u32
                    || d.typ == EFI_LOADER_DATA as u32
                    || d.typ == 3
                    || d.typ == 4
                {
                    total_bytes += d.number_of_pages * 4096;
                }
                if d.typ == EFI_CONVENTIONAL_MEMORY {
                    usable_bytes += d.number_of_pages * 4096;
                }
                if saved < MAX_MEM_REGIONS {
                    unsafe {
                        BOOT_INFO.regions[saved] = MemRegion {
                            typ: d.typ,
                            _pad: 0,
                            phys_start: d.physical_start,
                            pages: d.number_of_pages,
                        };
                    }
                    saved += 1;
                }
            }
            unsafe {
                BOOT_INFO.total_ram_bytes = total_bytes;
                BOOT_INFO.usable_ram_bytes = usable_bytes;
                BOOT_INFO.region_count = saved as u32;
            }
            if (bs.exit_boot_services)(image_handle, map_key) == EFI_SUCCESS {
                exited = true;
                break;
            }
        }
    }

    if !exited {
        show_error(&mut canvas, "ExitBootServices failed");
        loop { unsafe { core::arch::asm!("hlt") }; }
    }

    let entry: extern "sysv64" fn(*const BootInfo) -> ! =
        unsafe { core::mem::transmute(entry_addr as usize) };
    entry(core::ptr::addr_of!(BOOT_INFO))
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    serial_write_str("[BOOT] PANIC!\n");
    loop { unsafe { core::arch::asm!("hlt") }; }
}
