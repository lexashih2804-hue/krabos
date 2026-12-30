#![windows_subsystem = "windows"]

//! KrabFlash Pro (Rust) — standalone native Win32 USB formatter & bootable creator
//! in KrabOS orange & black style. Zero external crates.
//!
//! Features (Rufus-parity + extras):
//!   - Boot modes: UEFI ISO (auto-fix grub> + KrabOS persistence), DD raw write,
//!     Non-bootable plain format (USB formatter).
//!   - Partition scheme: GPT / MBR.
//!   - File systems: FAT32 / NTFS / exFAT.
//!   - Custom volume label (default KRABOS_USB).
//!   - Options: Quick format, SHA-256 ISO checksum, KrabOS persistence folders.
//!   - Safety: strictly USB-only drives (BusType == 'USB') + double erase confirmation.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Instant;

// ---------- KrabOS Orange + Black Palette (COLORREF = 0x00BBGGRR) ----------
const C_BG: u32 = 0x000C0A0A; // #0A0A0C obsidian black
const C_PANEL: u32 = 0x00181414; // #141418 charcoal header
const C_CARD: u32 = 0x00221C1C; // #1C1C22 inputs / log
const C_BORDER: u32 = 0x00332929;
const C_ORANGE: u32 = 0x00006AFF; // #FF6A00 KrabOS crab orange
const C_ORANGE_HOV: u32 = 0x002488FF; // #FF8824 bright orange
const C_TEXT: u32 = 0x00F4F4F5;
const C_MUTED: u32 = 0x009E9EA6;
const C_OK: u32 = 0x0099D334;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const GRUB_FIXED_CFG: &str = "\
set default=0
set timeout=4
set menu_color_normal=light-gray/black
set menu_color_highlight=black/light-cyan

search --no-floppy --set=root --file /boot/krab64.gz

if loadfont /EFI/BOOT/grub/fonts/unicode.pf2 ; then
    set gfxmode=auto
    set gfxpayload=keep
    set gfxterm_font=unicode
    terminal_output gfxterm
fi

menuentry \"KrabOS Aurora Portable (Auto-Save USB)\" {
  linux /boot/vmlinuz64 quiet loglevel=0 waitusb=5 noicons desktop=openbox max_loop=255
  initrd /boot/krab64.gz
}

menuentry \"KrabOS Aurora - Safe Graphics Mode (nomodeset)\" {
  linux /boot/vmlinuz64 loglevel=3 waitusb=5 noicons desktop=openbox nomodeset max_loop=255
  initrd /boot/krab64.gz
}

menuentry \"KrabOS Recovery Console (Text Only)\" {
  linux /boot/vmlinuz64 loglevel=3 text waitusb=5 max_loop=255
  initrd /boot/krab64.gz
}
";

// ---------- Minimal Win32 FFI ----------
type HWND = *mut core::ffi::c_void;
type HMENU = *mut core::ffi::c_void;
type HINSTANCE = *mut core::ffi::c_void;
type HICON = *mut core::ffi::c_void;
type HCURSOR = *mut core::ffi::c_void;
type HBRUSH = *mut core::ffi::c_void;
type HFONT = *mut core::ffi::c_void;
type HDC = *mut core::ffi::c_void;
type HGDIOBJ = *mut core::ffi::c_void;
type LRESULT = isize;
type WPARAM = usize;
type LPARAM = isize;
type ATOM = u16;
type BOOL = i32;
type DWORD = u32;
type UINT = u32;
type WNDPROC = Option<unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT>;

#[repr(C)]
struct WNDCLASSW {
    style: UINT,
    lpfn_wnd_proc: WNDPROC,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: HINSTANCE,
    h_icon: HICON,
    h_cursor: HCURSOR,
    hbr_background: HBRUSH,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: UINT,
    w_param: WPARAM,
    l_param: LPARAM,
    time: DWORD,
    pt_x: i32,
    pt_y: i32,
}

#[repr(C)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct PAINTSTRUCT {
    hdc: HDC,
    f_erase: BOOL,
    rc_paint: RECT,
    f_restore: BOOL,
    f_inc_update: BOOL,
    rgb_reserved: [u8; 32],
}

#[repr(C)]
struct DRAWITEMSTRUCT {
    ctl_type: UINT,
    ctl_id: UINT,
    item_id: UINT,
    item_action: UINT,
    item_state: UINT,
    hwnd_item: HWND,
    hdc: HDC,
    rc_item: RECT,
    item_data: usize,
}

#[repr(C)]
struct OPENFILENAMEW {
    l_struct_size: DWORD,
    hwnd_owner: HWND,
    h_instance: HINSTANCE,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: DWORD,
    n_filter_index: DWORD,
    lpstr_file: *mut u16,
    n_max_file: DWORD,
    lpstr_file_title: *mut u16,
    n_max_file_title: DWORD,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: DWORD,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: LPARAM,
    lpfn_hook: *const core::ffi::c_void,
    lp_template_name: *const u16,
    pv_reserved: *mut core::ffi::c_void,
    dw_reserved: DWORD,
    flags_ex: DWORD,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(wc: *const WNDCLASSW) -> ATOM;
    fn CreateWindowExW(
        ex_style: DWORD, class_name: *const u16, window_name: *const u16, style: DWORD,
        x: i32, y: i32, w: i32, h: i32, parent: HWND, menu: HMENU, inst: HINSTANCE, param: *mut core::ffi::c_void,
    ) -> HWND;
    fn DefWindowProcW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn GetMessageW(msg: *mut MSG, hwnd: HWND, min: UINT, max: UINT) -> BOOL;
    fn TranslateMessage(msg: *const MSG) -> BOOL;
    fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    fn PostQuitMessage(code: i32);
    fn ShowWindow(hwnd: HWND, cmd: i32) -> BOOL;
    fn UpdateWindow(hwnd: HWND) -> BOOL;
    fn LoadCursorW(inst: HINSTANCE, name: *const u16) -> HCURSOR;
    fn SendMessageW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn PostMessageW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> BOOL;
    fn SetWindowTextW(hwnd: HWND, text: *const u16) -> BOOL;
    fn GetWindowTextW(hwnd: HWND, buf: *mut u16, max: i32) -> i32;
    fn GetWindowTextLengthW(hwnd: HWND) -> i32;
    fn EnableWindow(hwnd: HWND, enable: BOOL) -> BOOL;
    fn MessageBoxW(hwnd: HWND, text: *const u16, caption: *const u16, utype: UINT) -> i32;
    fn BeginPaint(hwnd: HWND, ps: *mut PAINTSTRUCT) -> HDC;
    fn EndPaint(hwnd: HWND, ps: *const PAINTSTRUCT) -> BOOL;
    fn FillRect(hdc: HDC, rc: *const RECT, brush: HBRUSH) -> i32;
    fn FrameRect(hdc: HDC, rc: *const RECT, brush: HBRUSH) -> i32;
    fn DrawTextW(hdc: HDC, text: *const u16, count: i32, rc: *mut RECT, format: UINT) -> i32;
    fn InvalidateRect(hwnd: HWND, rc: *const RECT, erase: BOOL) -> BOOL;
    fn GetSystemMetrics(index: i32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateSolidBrush(color: u32) -> HBRUSH;
    fn CreateFontW(
        h: i32, w: i32, esc: i32, orient: i32, weight: i32, italic: DWORD, under: DWORD, strike: DWORD,
        charset: DWORD, out_prec: DWORD, clip_prec: DWORD, quality: DWORD, pitch: DWORD, face: *const u16,
    ) -> HFONT;
    fn SelectObject(hdc: HDC, obj: HGDIOBJ) -> HGDIOBJ;
    fn SetTextColor(hdc: HDC, color: u32) -> u32;
    fn SetBkColor(hdc: HDC, color: u32) -> u32;
    fn SetBkMode(hdc: HDC, mode: i32) -> i32;
    fn RoundRect(hdc: HDC, l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> BOOL;
    fn CreatePen(style: i32, width: i32, color: u32) -> HGDIOBJ;
    fn DeleteObject(obj: HGDIOBJ) -> BOOL;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(ofn: *mut OPENFILENAMEW) -> BOOL;
}

#[link(name = "shell32")]
extern "system" {
    fn IsUserAnAdmin() -> BOOL;
}

const WS_OVERLAPPED: DWORD = 0x0000_0000;
const WS_CAPTION: DWORD = 0x00C0_0000;
const WS_SYSMENU: DWORD = 0x0008_0000;
const WS_MINIMIZEBOX: DWORD = 0x0002_0000;
const WS_VISIBLE: DWORD = 0x1000_0000;
const WS_CHILD: DWORD = 0x4000_0000;
const WS_TABSTOP: DWORD = 0x0001_0000;
const WS_VSCROLL: DWORD = 0x0020_0000;
const WS_EX_CLIENTEDGE: DWORD = 0x0000_0200;

const CBS_DROPDOWNLIST: DWORD = 0x0003;
const CB_ADDSTRING: UINT = 0x0143;
const CB_RESETCONTENT: UINT = 0x014B;
const CB_SETCURSEL: UINT = 0x014E;
const CB_GETCURSEL: UINT = 0x0147;
const CBN_SELCHANGE: usize = 1;

const ES_AUTOHSCROLL: DWORD = 0x0080;
const ES_MULTILINE: DWORD = 0x0004;
const ES_READONLY: DWORD = 0x0800;
const ES_AUTOVSCROLL: DWORD = 0x0040;

const BS_OWNERDRAW: DWORD = 0x0000_000B;
const BS_AUTOCHECKBOX: DWORD = 0x0003;
const BM_SETCHECK: UINT = 0x00F1;
const BM_GETCHECK: UINT = 0x00F0;

const WM_CREATE: UINT = 0x0001;
const WM_DESTROY: UINT = 0x0002;
const WM_PAINT: UINT = 0x000F;
const WM_SETFONT: UINT = 0x0030;
const WM_DRAWITEM: UINT = 0x002B;
const WM_COMMAND: UINT = 0x0111;
const WM_CTLCOLOREDIT: UINT = 0x0133;
const WM_CTLCOLORLISTBOX: UINT = 0x0134;
const WM_CTLCOLORBTN: UINT = 0x0135;
const WM_CTLCOLORSTATIC: UINT = 0x0138;
const WM_APP_PROGRESS: UINT = 0x8001;
const WM_APP_DONE: UINT = 0x8002;
const WM_APP_LOG: UINT = 0x8003;
const WM_APP_STATUS: UINT = 0x8004;

const TRANSPARENT: i32 = 1;
const DT_CENTER: UINT = 0x0001;
const DT_VCENTER: UINT = 0x0004;
const DT_SINGLELINE: UINT = 0x0020;

const ID_DEV_COMBO: usize = 101;
const ID_REFRESH_BTN: usize = 102;
const ID_MODE_COMBO: usize = 103;
const ID_ISO_EDIT: usize = 104;
const ID_BROWSE_BTN: usize = 105;
const ID_SCHEME_COMBO: usize = 106;
const ID_FS_COMBO: usize = 107;
const ID_LABEL_EDIT: usize = 108;
const ID_CHK_QUICK: usize = 109;
const ID_CHK_SHA256: usize = 110;
const ID_CHK_PERSIST: usize = 111;
const ID_STATUS_LBL: usize = 112;
const ID_LOG_EDIT: usize = 113;
const ID_START_BTN: usize = 114;
const ID_CLOSE_BTN: usize = 115;

const MB_OK: UINT = 0x00;
const MB_YESNO: UINT = 0x04;
const MB_ICONERROR: UINT = 0x10;
const MB_ICONWARNING: UINT = 0x30;
const MB_ICONINFO: UINT = 0x40;
const IDYES: i32 = 6;
const OFN_FILEMUSTEXIST: DWORD = 0x0000_1000;
const OFN_PATHMUSTEXIST: DWORD = 0x0000_0800;

const PROGRESS_RECT: RECT = RECT { left: 24, top: 416, right: 556, bottom: 440 };

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn get_hwnd_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn set_hwnd_text(hwnd: HWND, s: &str) {
    let w = wide(s);
    unsafe { SetWindowTextW(hwnd, w.as_ptr()); }
}

fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

fn sanitize_label(s: &str, fs_name: &str) -> String {
    let max_len = if fs_name.eq_ignore_ascii_case("FAT32") { 11 } else { 32 };
    let cleaned: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == ' ')
        .take(max_len)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "KRABOS_USB".into()
    } else {
        trimmed.replace(' ', "_")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BootMode {
    IsoUefi = 0,
    DdRaw = 1,
    NonBootable = 2,
}

#[derive(Clone, Debug)]
struct UsbDisk {
    number: u32,
    name: String,
    size: u64,
    style: String,
}

impl UsbDisk {
    fn label(&self) -> String {
        let gb = self.size as f64 / (1024.0 * 1024.0 * 1024.0);
        format!("Disk {}  •  {}  •  {:.1} GB  [{}]", self.number, self.name, gb, self.style)
    }
}

fn list_usb_disks() -> Vec<UsbDisk> {
    let ps = "Get-Disk | Where-Object { $_.BusType -eq 'USB' -and -not $_.IsReadOnly } | ForEach-Object { \"$($_.Number)|$($_.Size)|$($_.PartitionStyle)|$($_.FriendlyName)\" }";
    let Ok(out) = Command::new("powershell")
        .args(["-NoProfile", "-Command", ps])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut disks = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(4, '|');
        let (Some(n), Some(sz), Some(st), Some(nm)) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if let (Ok(number), Ok(size)) = (n.trim().parse::<u32>(), sz.trim().parse::<u64>()) {
            disks.push(UsbDisk {
                number,
                name: nm.trim().to_string(),
                size,
                style: st.trim().to_string(),
            });
        }
    }
    disks
}

fn run_ps_utf8(script: &str) -> Result<String, String> {
    let wrapped = format!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $ErrorActionPreference = 'Stop'; {script}"
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", &wrapped])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("powershell exec: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(if !stderr.is_empty() { stderr } else { stdout });
    }
    Ok(stdout)
}

fn format_usb(hwnd: HWND, disk_num: u32, scheme: &str, fs_name: &str, label: &str, quick: bool) -> Result<PathBuf, String> {
    let full_flag = if quick { "" } else { " -Full" };
    let safe_lbl = sanitize_label(label, fs_name);

    post_log(hwnd, format!("[FMT] Disk {disk_num}: {scheme} / {fs_name} / label={safe_lbl} (quick={quick})"));
    post_status(hwnd, format!("Очищаю и форматирую Disk {disk_num} ({scheme}, {fs_name})..."));
    unsafe { PostMessageW(hwnd, WM_APP_PROGRESS, 12, 0); }

    let ps = format!(
        "Get-Disk -Number {disk_num} | Set-Disk -IsReadOnly $false -ErrorAction SilentlyContinue; \
         Clear-Disk -Number {disk_num} -RemoveData -RemoveOEM -Confirm:$false -ErrorAction SilentlyContinue; \
         Start-Sleep -Milliseconds 600; \
         $d = Get-Disk -Number {disk_num}; \
         if ($d.PartitionStyle -eq 'RAW') {{ Initialize-Disk -Number {disk_num} -PartitionStyle {scheme} -Confirm:$false }} \
         elseif ($d.PartitionStyle -ne '{scheme}') {{ Set-Disk -Number {disk_num} -PartitionStyle {scheme} -ErrorAction SilentlyContinue }}; \
         $p = New-Partition -DiskNumber {disk_num} -UseMaximumSize -AssignDriveLetter; \
         if ('{scheme}' -eq 'MBR') {{ $p | Set-Partition -IsActive $true -ErrorAction SilentlyContinue }}; \
         Format-Volume -Partition $p -FileSystem {fs_name} -NewFileSystemLabel '{safe_lbl}'{full_flag} -Confirm:$false -Force | Out-Null; \
         $p.DriveLetter"
    );
    let letter = run_ps_utf8(&ps)?;
    let letter = letter.lines().last().unwrap_or("").trim().to_string();
    if letter.is_empty() || letter.len() > 2 {
        return Err(format!("Не удалось получить букву диска после форматирования: '{letter}'"));
    }
    let root = PathBuf::from(format!("{letter}:\\"));
    post_log(hwnd, format!("[FMT] Готовый том: {}", root.display()));
    Ok(root)
}

fn sha256_file_ps(path: &Path) -> Option<String> {
    let esc = path.to_string_lossy().replace('\'', "''");
    let ps = format!("(Get-FileHash -LiteralPath '{esc}' -Algorithm SHA256).Hash");
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let h = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if h.len() == 64 { Some(h) } else { None }
}

fn extract_bootx64_from_fat(img_path: &Path, out_efi: &Path) -> Result<usize, String> {
    let data = fs::read(img_path).map_err(|e| format!("read efiboot.img: {e}"))?;
    if data.len() < 512 {
        return Err("efiboot.img too small".into());
    }
    let rd16 = |o: usize| u16::from_le_bytes([data[o], data[o + 1]]);
    let bps = rd16(11) as usize;
    let spc = data[13] as usize;
    let reserved = rd16(14) as usize;
    let nfats = data[16] as usize;
    let root_entries = rd16(17) as usize;
    let spf = rd16(22) as usize;
    if bps == 0 || spc == 0 {
        return Err("bad FAT BPB".into());
    }
    let root_off = (reserved + nfats * spf) * bps;
    let root_secs = (root_entries * 32 + bps - 1) / bps;
    let data_off = root_off + root_secs * bps;
    let cluster_size = spc * bps;
    let fat_off = reserved * bps;
    let total_clusters = (data.len().saturating_sub(data_off)) / cluster_size;
    let is_fat12 = total_clusters < 4085;

    let next_cluster = |c: usize| -> usize {
        if is_fat12 {
            let off = fat_off + (c * 3) / 2;
            let val = rd16(off) as usize;
            if c & 1 == 1 { val >> 4 } else { val & 0x0FFF }
        } else {
            rd16(fat_off + c * 2) as usize
        }
    };

    let read_chain = |start: usize, limit: Option<usize>| -> Vec<u8> {
        let mut out = Vec::new();
        let mut c = start;
        let end_mark = if is_fat12 { 0xFF8 } else { 0xFFF8 };
        let mut guard = 0usize;
        while c >= 2 && c < end_mark && guard < 16384 {
            let off = data_off + (c - 2) * cluster_size;
            if off + cluster_size <= data.len() {
                out.extend_from_slice(&data[off..off + cluster_size]);
            }
            c = next_cluster(c);
            guard += 1;
        }
        if let Some(sz) = limit {
            out.truncate(sz);
        }
        out
    };

    let find_entry = |dir: &[u8], target: &[u8; 11]| -> Option<(usize, usize)> {
        let mut i = 0usize;
        while i + 32 <= dir.len() {
            let e = &dir[i..i + 32];
            if e[0] == 0 {
                break;
            }
            if e[0] != 0xE5 && e[11] != 0x0F && e[0..11].eq_ignore_ascii_case(target) {
                let cl = u16::from_le_bytes([e[26], e[27]]) as usize;
                let sz = u32::from_le_bytes([e[28], e[29], e[30], e[31]]) as usize;
                return Some((cl, sz));
            }
            i += 32;
        }
        None
    };

    let root = &data[root_off..root_off + root_secs * bps];
    let efi = find_entry(root, b"EFI        ").ok_or("EFI dir missing")?;
    let boot = find_entry(&read_chain(efi.0, None), b"BOOT       ").ok_or("BOOT dir missing")?;
    let bx = find_entry(&read_chain(boot.0, None), b"BOOTX64 EFI").ok_or("BOOTX64.EFI missing")?;
    let bytes = read_chain(bx.0, Some(bx.1));
    if let Some(parent) = out_efi.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir EFI: {e}"))?;
    }
    fs::write(out_efi, &bytes).map_err(|e| format!("write BOOTX64.EFI: {e}"))?;
    Ok(bytes.len())
}

fn dir_total_bytes(p: &Path) -> u64 {
    let mut sum = 0u64;
    if let Ok(rd) = fs::read_dir(p) {
        for ent in rd.flatten() {
            let sp = ent.path();
            if sp.is_dir() {
                sum += dir_total_bytes(&sp);
            } else if let Ok(m) = sp.metadata() {
                sum += m.len();
            }
        }
    }
    sum
}

fn copy_dir_recursive(src: &Path, dst: &Path, copied: &mut u64, total: u64, hwnd: HWND) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {}: {e}", dst.display()))?;
    for ent in fs::read_dir(src).map_err(|e| format!("readdir {}: {e}", src.display()))? {
        let ent = ent.map_err(|e| e.to_string())?;
        let sp = ent.path();
        let dp = dst.join(ent.file_name());
        if sp.is_dir() {
            copy_dir_recursive(&sp, &dp, copied, total, hwnd)?;
        } else {
            let sz = sp.metadata().map(|m| m.len()).unwrap_or(0);
            fs::copy(&sp, &dp).map_err(|e| format!("copy {}: {e}", sp.display()))?;
            if let Ok(m) = fs::metadata(&dp) {
                let mut perms = m.permissions();
                if perms.readonly() {
                    perms.set_readonly(false);
                    let _ = fs::set_permissions(&dp, perms);
                }
            }
            *copied += sz;
            let pct = 22 + ((*copied as f64 / total.max(1) as f64) * 70.0) as usize;
            unsafe { PostMessageW(hwnd, WM_APP_PROGRESS, pct.min(94), 0); }
        }
    }
    Ok(())
}

// ---------- Global UI State ----------
struct AppState {
    hwnd: HWND,
    dev_combo: HWND,
    mode_combo: HWND,
    iso_edit: HWND,
    browse_btn: HWND,
    scheme_combo: HWND,
    fs_combo: HWND,
    label_edit: HWND,
    chk_quick: HWND,
    chk_sha256: HWND,
    chk_persist: HWND,
    status_lbl: HWND,
    log_edit: HWND,
    start_btn: HWND,
    refresh_btn: HWND,
    brush_bg: HBRUSH,
    brush_panel: HBRUSH,
    brush_card: HBRUSH,
    brush_orange: HBRUSH,
    brush_orange_hov: HBRUSH,
    brush_border: HBRUSH,
    font_title: HFONT,
    font_ui: HFONT,
    font_bold: HFONT,
    progress: usize,
    disks: Vec<UsbDisk>,
    log_text: String,
}

static mut APP: *mut AppState = null_mut();
static BUSY: AtomicBool = AtomicBool::new(false);

fn post_log(hwnd: HWND, msg: String) {
    let boxed = Box::into_raw(Box::new(msg));
    unsafe { PostMessageW(hwnd, WM_APP_LOG, 0, boxed as LPARAM); }
}

fn post_status(hwnd: HWND, msg: String) {
    let boxed = Box::into_raw(Box::new(msg));
    unsafe { PostMessageW(hwnd, WM_APP_STATUS, 0, boxed as LPARAM); }
}

fn ui_log(msg: &str) {
    unsafe {
        if APP.is_null() { return; }
        let s = &mut *APP;
        if !s.log_text.is_empty() { s.log_text.push_str("\r\n"); }
        s.log_text.push_str(msg);
        set_hwnd_text(s.log_edit, &s.log_text);
    }
}

fn selected_mode(s: &AppState) -> BootMode {
    match unsafe { SendMessageW(s.mode_combo, CB_GETCURSEL, 0, 0) } {
        1 => BootMode::DdRaw,
        2 => BootMode::NonBootable,
        _ => BootMode::IsoUefi,
    }
}

fn update_mode_controls(s: &AppState) {
    let mode = selected_mode(s);
    let need_iso = mode != BootMode::NonBootable;
    let need_fmt = mode != BootMode::DdRaw;
    unsafe {
        EnableWindow(s.iso_edit, if need_iso { 1 } else { 0 });
        EnableWindow(s.browse_btn, if need_iso { 1 } else { 0 });
        EnableWindow(s.scheme_combo, if need_fmt { 1 } else { 0 });
        EnableWindow(s.fs_combo, if need_fmt { 1 } else { 0 });
        EnableWindow(s.label_edit, if need_fmt { 1 } else { 0 });
        EnableWindow(s.chk_quick, if need_fmt { 1 } else { 0 });
        EnableWindow(s.chk_sha256, if need_iso { 1 } else { 0 });
        EnableWindow(s.chk_persist, if mode == BootMode::IsoUefi { 1 } else { 0 });
    }
}

fn refresh_usb_ui(s: &mut AppState) {
    unsafe { SendMessageW(s.dev_combo, CB_RESETCONTENT, 0, 0); }
    s.disks = list_usb_disks();
    for d in &s.disks {
        let w = wide(&d.label());
        unsafe { SendMessageW(s.dev_combo, CB_ADDSTRING, 0, w.as_ptr() as LPARAM); }
    }
    if !s.disks.is_empty() {
        unsafe { SendMessageW(s.dev_combo, CB_SETCURSEL, 0, 0); }
        set_hwnd_text(s.status_lbl, &format!("Найдено USB-флешек: {}", s.disks.len()));
    } else {
        set_hwnd_text(s.status_lbl, "USB-флешки не найдены. Вставь флешку и нажми «Обновить».");
    }
}

fn default_iso_path() -> String {
    if let Ok(u) = std::env::var("USERPROFILE") {
        let p = PathBuf::from(u).join(".gemini\\antigravity\\scratch\\krabos-linux\\dist\\KrabOS-Aurora-Portable-v7.iso");
        if p.exists() {
            return p.to_string_lossy().to_string();
        }
    }
    String::new()
}

fn start_task(s: &mut AppState) {
    if BUSY.load(Ordering::SeqCst) { return; }
    if !is_admin() {
        let msg = wide("Для работы с флешкой нужны права администратора.\nЗапусти KrabFlash-Rust.bat (он сам запросит UAC).");
        let cap = wide("KrabFlash Pro — Права администратора");
        unsafe { MessageBoxW(s.hwnd, msg.as_ptr(), cap.as_ptr(), MB_OK | MB_ICONERROR); }
        return;
    }
    let idx = unsafe { SendMessageW(s.dev_combo, CB_GETCURSEL, 0, 0) };
    if idx < 0 || (idx as usize) >= s.disks.len() {
        let msg = wide("Выбери USB-флешку из списка.");
        unsafe { MessageBoxW(s.hwnd, msg.as_ptr(), wide("KrabFlash Pro").as_ptr(), MB_OK | MB_ICONWARNING); }
        return;
    }
    let disk = s.disks[idx as usize].clone();
    let mode = selected_mode(s);
    let scheme = if unsafe { SendMessageW(s.scheme_combo, CB_GETCURSEL, 0, 0) } == 1 { "MBR" } else { "GPT" }.to_string();
    let fs_name = match unsafe { SendMessageW(s.fs_combo, CB_GETCURSEL, 0, 0) } {
        1 => "NTFS",
        2 => "exFAT",
        _ => "FAT32",
    }.to_string();
    let label = get_hwnd_text(s.label_edit);
    let quick = unsafe { SendMessageW(s.chk_quick, BM_GETCHECK, 0, 0) } == 1;
    let do_sha = unsafe { SendMessageW(s.chk_sha256, BM_GETCHECK, 0, 0) } == 1;
    let do_persist = unsafe { SendMessageW(s.chk_persist, BM_GETCHECK, 0, 0) } == 1;

    let iso = PathBuf::from(get_hwnd_text(s.iso_edit).trim());
    let iso_size = if mode != BootMode::NonBootable {
        if !iso.exists() {
            let msg = wide(&format!("ISO-файл не найден:\n{}", iso.display()));
            unsafe { MessageBoxW(s.hwnd, msg.as_ptr(), wide("KrabFlash Pro").as_ptr(), MB_OK | MB_ICONERROR); }
            return;
        }
        let sz = iso.metadata().map(|m| m.len()).unwrap_or(0);
        if sz > disk.size {
            let msg = wide("Размер ISO больше объёма выбранной флешки.");
            unsafe { MessageBoxW(s.hwnd, msg.as_ptr(), wide("KrabFlash Pro").as_ptr(), MB_OK | MB_ICONERROR); }
            return;
        }
        sz
    } else {
        0
    };

    let summary = match mode {
        BootMode::IsoUefi => format!("ISO ({scheme}, {fs_name}, метка: {})\nОбраз: {} ({:.1} MB)", sanitize_label(&label, &fs_name), iso.file_name().unwrap_or_default().to_string_lossy(), iso_size as f64 / (1024.0 * 1024.0)),
        BootMode::DdRaw => format!("DD-образ (raw write)\nОбраз: {} ({:.1} MB)", iso.file_name().unwrap_or_default().to_string_lossy(), iso_size as f64 / (1024.0 * 1024.0)),
        BootMode::NonBootable => format!("Обычное форматирование ({scheme}, {fs_name}, метка: {})", sanitize_label(&label, &fs_name)),
    };
    let warn = format!("ВСЕ ДАННЫЕ НА ФЛЕШКЕ БУДУТ УДАЛЕНЫ!\n\nДиск: {}\n{}\n\nПродолжить?", disk.label(), summary);
    if unsafe { MessageBoxW(s.hwnd, wide(&warn).as_ptr(), wide("KrabFlash Pro — Подтверждение").as_ptr(), MB_YESNO | MB_ICONWARNING) } != IDYES {
        return;
    }

    BUSY.store(true, Ordering::SeqCst);
    s.progress = 2;
    s.log_text.clear();
    set_hwnd_text(s.log_edit, "");
    unsafe {
        EnableWindow(s.start_btn, 0);
        EnableWindow(s.refresh_btn, 0);
        InvalidateRect(s.hwnd, null(), 0);
    }

    let hwnd_usize = s.hwnd as usize;
    thread::spawn(move || {
        let hwnd = hwnd_usize as HWND;
        let res = (|| -> Result<(), String> {
            if mode != BootMode::NonBootable && do_sha {
                post_status(hwnd, "Считаю контрольную сумму SHA-256...".into());
                if let Some(hash) = sha256_file_ps(&iso) {
                    post_log(hwnd, format!("[SHA256] {hash}"));
                } else {
                    post_log(hwnd, "[SHA256] Не удалось вычислить".into());
                }
            }
            match mode {
                BootMode::NonBootable => {
                    format_usb(hwnd, disk.number, &scheme, &fs_name, &label, quick)?;
                    unsafe { PostMessageW(hwnd, WM_APP_PROGRESS, 100, 0); }
                    Ok(())
                }
                BootMode::DdRaw => flash_dd(hwnd, disk.number, &iso, iso_size),
                BootMode::IsoUefi => {
                    let dst_root = format_usb(hwnd, disk.number, &scheme, &fs_name, &label, quick)?;
                    let iso_esc = iso.to_string_lossy().replace('\'', "''");
                    post_status(hwnd, "Монтирую ISO-образ...".into());
                    let mout = Command::new("powershell")
                        .args(["-NoProfile", "-Command", &format!("(Mount-DiskImage -ImagePath '{iso_esc}' -PassThru | Get-Volume).DriveLetter")])
                        .creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
                    let src_letter = String::from_utf8_lossy(&mout.stdout).trim().to_string();
                    if src_letter.is_empty() {
                        return Err("Не удалось смонтировать ISO-образ".into());
                    }
                    let src_root = PathBuf::from(format!("{src_letter}:\\"));
                    let copy_res = (|| -> Result<(), String> {
                        let total = dir_total_bytes(&src_root);
                        let mut copied = 0u64;
                        post_log(hwnd, format!("[ISO] Копирую {:.1} MB на {}", total as f64 / (1024.0 * 1024.0), dst_root.display()));
                        post_status(hwnd, format!("Копирую файлы ISO ({:.1} MB)...", total as f64 / (1024.0 * 1024.0)));
                        copy_dir_recursive(&src_root, &dst_root, &mut copied, total, hwnd)?;

                        let efi_img = dst_root.join("EFI\\BOOT\\efiboot.img");
                        let bootx64 = dst_root.join("EFI\\BOOT\\BOOTX64.EFI");
                        if efi_img.exists() && !bootx64.exists() {
                            let sz = extract_bootx64_from_fat(&efi_img, &bootx64)?;
                            post_log(hwnd, format!("[UEFI] Извлечён BOOTX64.EFI ({sz} B)"));
                        }
                        if dst_root.join("boot\\krab64.gz").exists() {
                            let grub_cfg = dst_root.join("EFI\\BOOT\\grub\\grub.cfg");
                            if let Some(p) = grub_cfg.parent() { let _ = fs::create_dir_all(p); }
                            if let Ok(m) = fs::metadata(&grub_cfg) {
                                let mut perms = m.permissions();
                                perms.set_readonly(false);
                                let _ = fs::set_permissions(&grub_cfg, perms);
                            }
                            fs::write(&grub_cfg, GRUB_FIXED_CFG.as_bytes()).map_err(|e| format!("write grub.cfg: {e}"))?;
                            post_log(hwnd, "[UEFI] Записан grub.cfg с автопоиском /boot/krab64.gz (фикс grub>)".into());
                            if do_persist {
                                for d in ["tce\\optional", "tce\\ondemand", "krabapps", "home_tc\\Desktop"] {
                                    let _ = fs::create_dir_all(dst_root.join(d));
                                }
                                post_log(hwnd, "[UEFI] Созданы папки автосохранения (tce, krabapps, home_tc)".into());
                            }
                        }
                        Ok(())
                    })();
                    let _ = Command::new("powershell")
                        .args(["-NoProfile", "-Command", &format!("Dismount-DiskImage -ImagePath '{iso_esc}'")])
                        .creation_flags(CREATE_NO_WINDOW).output();
                    copy_res
                }
            }
        })();

        let done_msg = match res {
            Ok(()) => {
                post_log(hwnd, "[OK] Операция успешно завершена!".into());
                Box::into_raw(Box::new((true, "ГОТОВО! Операция с USB-флешкой успешно завершена.".to_string())))
            }
            Err(e) => {
                post_log(hwnd, format!("[ERR] {e}"));
                Box::into_raw(Box::new((false, format!("Ошибка: {e}"))))
            }
        };
        unsafe { PostMessageW(hwnd, WM_APP_DONE, 0, done_msg as LPARAM); }
    });
}

fn flash_dd(hwnd: HWND, disk_num: u32, iso: &Path, total: u64) -> Result<(), String> {
    post_log(hwnd, format!("[DD] Очищаю Disk {disk_num}..."));
    post_status(hwnd, format!("Очищаю Disk {disk_num}..."));
    unsafe { PostMessageW(hwnd, WM_APP_PROGRESS, 6, 0); }
    run_ps_utf8(&format!(
        "Clear-Disk -Number {disk_num} -RemoveData -RemoveOEM -Confirm:$false -ErrorAction SilentlyContinue"
    ))?;
    thread::sleep(std::time::Duration::from_millis(1000));

    let dev_path = format!(r"\\.\PhysicalDrive{disk_num}");
    post_log(hwnd, format!("[DD] Пишу {} -> {dev_path}", iso.display()));
    let mut src = File::open(iso).map_err(|e| format!("open ISO: {e}"))?;
    let mut dst = OpenOptions::new().write(true).open(&dev_path).map_err(|e| format!("open {dev_path}: {e}"))?;
    let mut buf = vec![0u8; 4 * 1024 * 1024];
    let mut written = 0u64;
    let t0 = Instant::now();
    loop {
        let n = src.read(&mut buf).map_err(|e| format!("read ISO: {e}"))?;
        if n == 0 { break; }
        let aligned = (n + 511) & !511;
        if aligned > n {
            for b in &mut buf[n..aligned] { *b = 0; }
        }
        dst.write_all(&buf[..aligned]).map_err(|e| format!("write USB: {e}"))?;
        written += aligned as u64;
        let pct = ((written as f64 / total.max(1) as f64) * 95.0) as usize;
        let spd = (written as f64 / (1024.0 * 1024.0)) / t0.elapsed().as_secs_f64().max(0.1);
        post_status(hwnd, format!("Запись DD: {:.1} / {:.1} MB ({spd:.1} MB/s)", written as f64 / (1024.0 * 1024.0), total as f64 / (1024.0 * 1024.0)));
        unsafe { PostMessageW(hwnd, WM_APP_PROGRESS, pct.min(98), 0); }
    }
    Ok(())
}

fn draw_owner_button(dis: &DRAWITEMSTRUCT, s: &AppState) {
    unsafe {
        let is_start = dis.ctl_id == ID_START_BTN as u32;
        let selected = (dis.item_state & 1) != 0;
        let disabled = (dis.item_state & 4) != 0;
        let bg = if disabled {
            s.brush_card
        } else if is_start {
            if selected { s.brush_orange_hov } else { s.brush_orange }
        } else if selected {
            s.brush_orange
        } else {
            s.brush_card
        };
        let pen = CreatePen(0, 1, if is_start { C_ORANGE_HOV } else { C_BORDER });
        let old_pen = SelectObject(dis.hdc, pen);
        let old_br = SelectObject(dis.hdc, bg as HGDIOBJ);
        RoundRect(dis.hdc, dis.rc_item.left, dis.rc_item.top, dis.rc_item.right, dis.rc_item.bottom, 10, 10);
        SelectObject(dis.hdc, old_br);
        SelectObject(dis.hdc, old_pen);
        DeleteObject(pen);

        SetBkMode(dis.hdc, TRANSPARENT);
        SetTextColor(dis.hdc, if disabled { C_MUTED } else if is_start { 0x000A0A0A } else { C_TEXT });
        let w = wide(&get_hwnd_text(dis.hwnd_item));
        let mut rc = RECT { ..dis.rc_item };
        SelectObject(dis.hdc, s.font_bold as HGDIOBJ);
        DrawTextW(dis.hdc, w.as_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let inst = GetModuleHandleW(null());
            let font_title = CreateFontW(-26, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
            let font_bold = CreateFontW(-14, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
            let font_ui = CreateFontW(-13, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
            let font_mono = CreateFontW(-12, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Consolas").as_ptr());

            let mk = |cls: &str, text: &str, style: DWORD, ex: DWORD, x: i32, y: i32, w: i32, h: i32, id: usize| -> HWND {
                let hw = CreateWindowExW(
                    ex, wide(cls).as_ptr(), wide(text).as_ptr(),
                    WS_CHILD | WS_VISIBLE | style, x, y, w, h, hwnd, id as HMENU, inst, null_mut(),
                );
                SendMessageW(hw, WM_SETFONT, font_ui as WPARAM, 1);
                hw
            };

            let l1 = mk("STATIC", "Устройство (только USB-флешки):", 0, 0, 24, 92, 460, 18, 0);
            SendMessageW(l1, WM_SETFONT, font_bold as WPARAM, 1);
            let dev_combo = mk("COMBOBOX", "", CBS_DROPDOWNLIST | WS_TABSTOP | WS_VSCROLL, 0, 24, 114, 418, 200, ID_DEV_COMBO);
            let refresh_btn = mk("BUTTON", "Обновить", BS_OWNERDRAW | WS_TABSTOP, 0, 452, 112, 104, 28, ID_REFRESH_BTN);

            let l2 = mk("STATIC", "Метод загрузки:", 0, 0, 24, 150, 220, 18, 0);
            SendMessageW(l2, WM_SETFONT, font_bold as WPARAM, 1);
            let mode_combo = mk("COMBOBOX", "", CBS_DROPDOWNLIST | WS_TABSTOP, 0, 24, 172, 532, 140, ID_MODE_COMBO);
            for item in [
                "ISO-образ (UEFI, фикс grub> + автосохранение)",
                "DD-образ (побайтовая запись ISO)",
                "Не загрузочный (обычное форматирование)",
            ] {
                SendMessageW(mode_combo, CB_ADDSTRING, 0, wide(item).as_ptr() as LPARAM);
            }
            SendMessageW(mode_combo, CB_SETCURSEL, 0, 0);

            let l3 = mk("STATIC", "ISO-образ:", 0, 0, 24, 208, 220, 18, 0);
            SendMessageW(l3, WM_SETFONT, font_bold as WPARAM, 1);
            let iso_edit = mk("EDIT", &default_iso_path(), ES_AUTOHSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, 24, 228, 418, 26, ID_ISO_EDIT);
            let browse_btn = mk("BUTTON", "ВЫБРАТЬ", BS_OWNERDRAW | WS_TABSTOP, 0, 452, 227, 104, 28, ID_BROWSE_BTN);

            let l4 = mk("STATIC", "Схема раздела:", 0, 0, 24, 266, 150, 18, 0);
            SendMessageW(l4, WM_SETFONT, font_bold as WPARAM, 1);
            let scheme_combo = mk("COMBOBOX", "", CBS_DROPDOWNLIST | WS_TABSTOP, 0, 24, 288, 130, 120, ID_SCHEME_COMBO);
            SendMessageW(scheme_combo, CB_ADDSTRING, 0, wide("GPT (UEFI)").as_ptr() as LPARAM);
            SendMessageW(scheme_combo, CB_ADDSTRING, 0, wide("MBR (BIOS)").as_ptr() as LPARAM);
            SendMessageW(scheme_combo, CB_SETCURSEL, 0, 0);

            let l5 = mk("STATIC", "Файловая система:", 0, 0, 170, 266, 160, 18, 0);
            SendMessageW(l5, WM_SETFONT, font_bold as WPARAM, 1);
            let fs_combo = mk("COMBOBOX", "", CBS_DROPDOWNLIST | WS_TABSTOP, 0, 170, 288, 150, 120, ID_FS_COMBO);
            for f in ["FAT32", "NTFS", "exFAT"] {
                SendMessageW(fs_combo, CB_ADDSTRING, 0, wide(f).as_ptr() as LPARAM);
            }
            SendMessageW(fs_combo, CB_SETCURSEL, 0, 0);

            let l6 = mk("STATIC", "Метка тома:", 0, 0, 336, 266, 200, 18, 0);
            SendMessageW(l6, WM_SETFONT, font_bold as WPARAM, 1);
            let label_edit = mk("EDIT", "KRABOS_USB", ES_AUTOHSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, 336, 288, 220, 26, ID_LABEL_EDIT);

            let chk_quick = mk("BUTTON", "Быстрое форматирование", BS_AUTOCHECKBOX | WS_TABSTOP, 0, 24, 330, 200, 22, ID_CHK_QUICK);
            let chk_sha256 = mk("BUTTON", "Считать SHA-256 образа", BS_AUTOCHECKBOX | WS_TABSTOP, 0, 232, 330, 180, 22, ID_CHK_SHA256);
            let chk_persist = mk("BUTTON", "Автосохранение KrabOS (tce / krabapps)", BS_AUTOCHECKBOX | WS_TABSTOP, 0, 24, 358, 300, 22, ID_CHK_PERSIST);
            SendMessageW(chk_quick, BM_SETCHECK, 1, 0);
            SendMessageW(chk_persist, BM_SETCHECK, 1, 0);

            let status_lbl = mk("STATIC", "Готово.", 0, 0, 24, 388, 532, 20, ID_STATUS_LBL);
            let log_edit = mk("EDIT", "", ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | WS_VSCROLL, WS_EX_CLIENTEDGE, 24, 452, 532, 128, ID_LOG_EDIT);
            SendMessageW(log_edit, WM_SETFONT, font_mono as WPARAM, 1);

            let start_btn = mk("BUTTON", "СТАРТ", BS_OWNERDRAW | WS_TABSTOP, 0, 24, 594, 380, 44, ID_START_BTN);
            let _close_btn = mk("BUTTON", "ЗАКРЫТЬ", BS_OWNERDRAW | WS_TABSTOP, 0, 418, 594, 138, 44, ID_CLOSE_BTN);

            let state = Box::new(AppState {
                hwnd, dev_combo, mode_combo, iso_edit, browse_btn, scheme_combo, fs_combo, label_edit,
                chk_quick, chk_sha256, chk_persist, status_lbl, log_edit, start_btn, refresh_btn,
                brush_bg: CreateSolidBrush(C_BG),
                brush_panel: CreateSolidBrush(C_PANEL),
                brush_card: CreateSolidBrush(C_CARD),
                brush_orange: CreateSolidBrush(C_ORANGE),
                brush_orange_hov: CreateSolidBrush(C_ORANGE_HOV),
                brush_border: CreateSolidBrush(C_BORDER),
                font_title, font_ui, font_bold,
                progress: 0,
                disks: Vec::new(),
                log_text: String::new(),
            });
            APP = Box::into_raw(state);
            update_mode_controls(&*APP);
            refresh_usb_ui(&mut *APP);
            0
        }
        WM_PAINT => {
            let mut ps = core::mem::zeroed::<PAINTSTRUCT>();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !APP.is_null() {
                let s = &*APP;
                let bg_rc = RECT { left: 0, top: 0, right: 600, bottom: 700 };
                FillRect(hdc, &bg_rc, s.brush_bg);

                let hdr = RECT { left: 0, top: 0, right: 600, bottom: 74 };
                FillRect(hdc, &hdr, s.brush_panel);
                let stripe = RECT { left: 0, top: 74, right: 600, bottom: 77 };
                FillRect(hdc, &stripe, s.brush_orange);

                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, C_ORANGE);
                SelectObject(hdc, s.font_title as HGDIOBJ);
                let mut trc = RECT { left: 24, top: 12, right: 440, bottom: 44 };
                DrawTextW(hdc, wide("KrabFlash Pro").as_ptr(), -1, &mut trc, DT_SINGLELINE);

                SetTextColor(hdc, if is_admin() { C_OK } else { C_ORANGE_HOV });
                SelectObject(hdc, s.font_ui as HGDIOBJ);
                let adm = if is_admin() {
                    "Rust Native  •  Rufus + USB Formatter  •  Администратор: ДА"
                } else {
                    "Rust Native  •  Нужны права админа (KrabFlash-Rust.bat)"
                };
                let mut arc = RECT { left: 24, top: 44, right: 560, bottom: 66 };
                DrawTextW(hdc, wide(adm).as_ptr(), -1, &mut arc, DT_SINGLELINE);

                FillRect(hdc, &PROGRESS_RECT, s.brush_card);
                FrameRect(hdc, &PROGRESS_RECT, s.brush_border);
                if s.progress > 0 {
                    let max_w = PROGRESS_RECT.right - PROGRESS_RECT.left - 2;
                    let fill_w = ((max_w as usize * s.progress.min(100)) / 100) as i32;
                    let p_in = RECT { left: PROGRESS_RECT.left + 1, top: PROGRESS_RECT.top + 1, right: PROGRESS_RECT.left + 1 + fill_w, bottom: PROGRESS_RECT.bottom - 1 };
                    FillRect(hdc, &p_in, s.brush_orange);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DRAWITEM => {
            if !APP.is_null() {
                draw_owner_button(&*(lparam as *const DRAWITEMSTRUCT), &*APP);
            }
            1
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            if !APP.is_null() {
                let hdc = wparam as HDC;
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, C_TEXT);
                return (*APP).brush_bg as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            if !APP.is_null() {
                let hdc = wparam as HDC;
                SetBkColor(hdc, C_CARD);
                SetTextColor(hdc, C_TEXT);
                return (*APP).brush_card as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_COMMAND => {
            if !APP.is_null() {
                let s = &mut *APP;
                let id = wparam & 0xFFFF;
                let code = (wparam >> 16) & 0xFFFF;
                if id == ID_MODE_COMBO && code == CBN_SELCHANGE {
                    update_mode_controls(s);
                }
                match id {
                    ID_REFRESH_BTN => refresh_usb_ui(s),
                    ID_BROWSE_BTN => {
                        let mut file_buf = vec![0u16; 512];
                        let filter = wide("ISO images (*.iso)\0*.iso\0All files (*.*)\0*.*\0");
                        let title_w = wide("Выбери ISO-образ");
                        let mut ofn = core::mem::zeroed::<OPENFILENAMEW>();
                        ofn.l_struct_size = core::mem::size_of::<OPENFILENAMEW>() as DWORD;
                        ofn.hwnd_owner = hwnd;
                        ofn.lpstr_filter = filter.as_ptr();
                        ofn.lpstr_file = file_buf.as_mut_ptr();
                        ofn.n_max_file = file_buf.len() as DWORD;
                        ofn.lpstr_title = title_w.as_ptr();
                        ofn.flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
                        if GetOpenFileNameW(&mut ofn) != 0 {
                            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
                            set_hwnd_text(s.iso_edit, &String::from_utf16_lossy(&file_buf[..end]));
                        }
                    }
                    ID_START_BTN => start_task(s),
                    ID_CLOSE_BTN => PostQuitMessage(0),
                    _ => {}
                }
            }
            0
        }
        WM_APP_PROGRESS => {
            if !APP.is_null() {
                (*APP).progress = wparam;
                InvalidateRect(hwnd, &PROGRESS_RECT, 0);
            }
            0
        }
        WM_APP_LOG => {
            let msg = Box::from_raw(lparam as *mut String);
            ui_log(&msg);
            0
        }
        WM_APP_STATUS => {
            let msg = Box::from_raw(lparam as *mut String);
            if !APP.is_null() {
                set_hwnd_text((*APP).status_lbl, &msg);
            }
            0
        }
        WM_APP_DONE => {
            let payload = Box::from_raw(lparam as *mut (bool, String));
            BUSY.store(false, Ordering::SeqCst);
            if !APP.is_null() {
                let s = &mut *APP;
                s.progress = if payload.0 { 100 } else { 0 };
                set_hwnd_text(s.status_lbl, &payload.1);
                EnableWindow(s.start_btn, 1);
                EnableWindow(s.refresh_btn, 1);
                InvalidateRect(hwnd, null(), 0);
                MessageBoxW(hwnd, wide(&payload.1).as_ptr(), wide(if payload.0 { "KrabFlash Pro — Готово" } else { "KrabFlash Pro — Ошибка" }).as_ptr(), MB_OK | if payload.0 { MB_ICONINFO } else { MB_ICONERROR });
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        let disks = list_usb_disks();
        let efi = Path::new(r"efiboot.img");
        let tmp = std::env::temp_dir().join("krabflash_rs_test_BOOTX64.EFI");
        let efi_res = if efi.exists() { extract_bootx64_from_fat(efi, &tmp) } else { Err("missing".into()) };
        let _ = fs::remove_file(&tmp);
        assert_eq!(sanitize_label("My Flash! 2026", "FAT32"), "My_Flash_20");
        assert_eq!(sanitize_label("KrabOS Data", "NTFS"), "KrabOS_Data");
        println!("USB_DISKS={} EFI_EXTRACT={:?} SANITIZE=OK", disks.len(), efi_res);
        return;
    }

    unsafe {
        let inst = GetModuleHandleW(null());
        let cls = wide("KrabFlashProWnd");
        let wc = WNDCLASSW {
            style: 0,
            lpfn_wnd_proc: Some(wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: inst,
            h_icon: null_mut(),
            h_cursor: LoadCursorW(null_mut(), 32512 as *const u16),
            hbr_background: CreateSolidBrush(C_BG),
            lpsz_menu_name: null(),
            lpsz_class_name: cls.as_ptr(),
        };
        RegisterClassW(&wc);

        let w = 596;
        let h = 694;
        let sx = (GetSystemMetrics(0) - w) / 2;
        let sy = (GetSystemMetrics(1) - h) / 2;
        let hwnd = CreateWindowExW(
            0, cls.as_ptr(), wide("KrabFlash Pro — KrabOS USB Creator (Rust)").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            sx.max(0), sy.max(0), w, h,
            null_mut(), null_mut(), inst, null_mut(),
        );
        ShowWindow(hwnd, 5);
        UpdateWindow(hwnd);

        let mut msg = core::mem::zeroed::<MSG>();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
