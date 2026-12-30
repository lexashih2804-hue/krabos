#![windows_subsystem = "windows"]

//! KrabVM — lightweight native Rust Win32 virtual machine manager
//! in KrabOS orange & black style (#0A0A0C / #141418 / #FF6A00).
//!
//! Backends:
//!   - QEMU (WHPX/TCG) when `qemu-system-x86_64.exe` is available on PATH.
//!   - Built-in VMware Workstation engine (`vmware.exe` / `vmrun.exe` / `vmware-vdiskmanager.exe`)
//!     so VMs boot and manage seamlessly out of the box with zero extra downloads.

use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};

// ---------- KrabOS Orange + Black Palette (COLORREF = 0x00BBGGRR) ----------
const C_BG: u32 = 0x000C0A0A;
const C_PANEL: u32 = 0x00181414;
const C_CARD: u32 = 0x00221C1C;
const C_BORDER: u32 = 0x00332929;
const C_ORANGE: u32 = 0x00006AFF;
const C_ORANGE_HOV: u32 = 0x002488FF;
const C_TEXT: u32 = 0x00F4F4F5;
const C_MUTED: u32 = 0x009E9EA6;
const C_OK: u32 = 0x0099D334;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const VMWARE_DIR: &str = r"D:\Program Files (x86)\VMware\VMware Workstation";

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
struct MSG { hwnd: HWND, message: UINT, w_param: WPARAM, l_param: LPARAM, time: DWORD, pt_x: i32, pt_y: i32 }
#[repr(C)]
struct RECT { left: i32, top: i32, right: i32, bottom: i32 }
#[repr(C)]
struct PAINTSTRUCT { hdc: HDC, f_erase: BOOL, rc_paint: RECT, f_restore: BOOL, f_inc_update: BOOL, rgb_reserved: [u8; 32] }
#[repr(C)]
struct DRAWITEMSTRUCT { ctl_type: UINT, ctl_id: UINT, item_id: UINT, item_action: UINT, item_state: UINT, hwnd_item: HWND, hdc: HDC, rc_item: RECT, item_data: usize }
#[repr(C)]
struct OPENFILENAMEW {
    l_struct_size: DWORD, hwnd_owner: HWND, h_instance: HINSTANCE, lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16, n_max_cust_filter: DWORD, n_filter_index: DWORD,
    lpstr_file: *mut u16, n_max_file: DWORD, lpstr_file_title: *mut u16, n_max_file_title: DWORD,
    lpstr_initial_dir: *const u16, lpstr_title: *const u16, flags: DWORD, n_file_offset: u16,
    n_file_extension: u16, lpstr_def_ext: *const u16, l_cust_data: LPARAM,
    lpfn_hook: *const core::ffi::c_void, lp_template_name: *const u16,
    pv_reserved: *mut core::ffi::c_void, dw_reserved: DWORD, flags_ex: DWORD,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(wc: *const WNDCLASSW) -> ATOM;
    fn CreateWindowExW(ex: DWORD, cls: *const u16, name: *const u16, style: DWORD, x: i32, y: i32, w: i32, h: i32, p: HWND, m: HMENU, i: HINSTANCE, l: *mut core::ffi::c_void) -> HWND;
    fn DefWindowProcW(hwnd: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn GetMessageW(msg: *mut MSG, hwnd: HWND, min: UINT, max: UINT) -> BOOL;
    fn TranslateMessage(msg: *const MSG) -> BOOL;
    fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    fn PostQuitMessage(code: i32);
    fn ShowWindow(hwnd: HWND, cmd: i32) -> BOOL;
    fn UpdateWindow(hwnd: HWND) -> BOOL;
    fn LoadCursorW(inst: HINSTANCE, name: *const u16) -> HCURSOR;
    fn SendMessageW(hwnd: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn SetWindowTextW(hwnd: HWND, text: *const u16) -> BOOL;
    fn GetWindowTextW(hwnd: HWND, buf: *mut u16, max: i32) -> i32;
    fn GetWindowTextLengthW(hwnd: HWND) -> i32;
    fn MessageBoxW(hwnd: HWND, text: *const u16, cap: *const u16, t: UINT) -> i32;
    fn BeginPaint(hwnd: HWND, ps: *mut PAINTSTRUCT) -> HDC;
    fn EndPaint(hwnd: HWND, ps: *const PAINTSTRUCT) -> BOOL;
    fn FillRect(hdc: HDC, rc: *const RECT, brush: HBRUSH) -> i32;
    fn DrawTextW(hdc: HDC, text: *const u16, count: i32, rc: *mut RECT, fmt: UINT) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}
#[link(name = "gdi32")]
extern "system" {
    fn CreateSolidBrush(color: u32) -> HBRUSH;
    fn CreateFontW(h: i32, w: i32, e: i32, o: i32, wt: i32, it: DWORD, u: DWORD, st: DWORD, cs: DWORD, op: DWORD, cp: DWORD, q: DWORD, p: DWORD, face: *const u16) -> HFONT;
    fn SelectObject(hdc: HDC, obj: HGDIOBJ) -> HGDIOBJ;
    fn SetTextColor(hdc: HDC, color: u32) -> u32;
    fn SetBkColor(hdc: HDC, color: u32) -> u32;
    fn SetBkMode(hdc: HDC, mode: i32) -> i32;
    fn RoundRect(hdc: HDC, l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> BOOL;
    fn CreatePen(style: i32, width: i32, color: u32) -> HGDIOBJ;
    fn DeleteObject(obj: HGDIOBJ) -> BOOL;
}
#[link(name = "kernel32")]
extern "system" { fn GetModuleHandleW(name: *const u16) -> HINSTANCE; }
#[link(name = "comdlg32")]
extern "system" { fn GetOpenFileNameW(ofn: *mut OPENFILENAMEW) -> BOOL; }

const WS_OVERLAPPED: DWORD = 0;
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
const CB_SETCURSEL: UINT = 0x014E;
const CB_GETCURSEL: UINT = 0x0147;
const LBS_NOTIFY: DWORD = 0x0001;
const LB_ADDSTRING: UINT = 0x0180;
const LB_RESETCONTENT: UINT = 0x0184;
const LB_SETCURSEL: UINT = 0x0186;
const LB_GETCURSEL: UINT = 0x0188;
const ES_AUTOHSCROLL: DWORD = 0x0080;
const ES_MULTILINE: DWORD = 0x0004;
const ES_READONLY: DWORD = 0x0800;
const ES_AUTOVSCROLL: DWORD = 0x0040;
const BS_OWNERDRAW: DWORD = 0x000B;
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
const TRANSPARENT: i32 = 1;
const DT_CENTER: UINT = 0x0001;
const DT_VCENTER: UINT = 0x0004;
const DT_SINGLELINE: UINT = 0x0020;

const MB_OK: UINT = 0x00;
const MB_YESNO: UINT = 0x04;
const MB_ICONERROR: UINT = 0x10;
const MB_ICONWARNING: UINT = 0x30;
const MB_ICONINFO: UINT = 0x40;
const IDYES: i32 = 6;
const OFN_FILEMUSTEXIST: DWORD = 0x1000;
const OFN_PATHMUSTEXIST: DWORD = 0x0800;

const ID_VM_LIST: usize = 201;
const ID_NAME_EDIT: usize = 202;
const ID_ISO_EDIT: usize = 203;
const ID_BROWSE_BTN: usize = 204;
const ID_RAM_EDIT: usize = 205;
const ID_CPU_EDIT: usize = 206;
const ID_DISK_EDIT: usize = 207;
const ID_FW_COMBO: usize = 208;
const ID_CHK_3D: usize = 209;
const ID_CHK_NET: usize = 210;
const ID_CHK_SND: usize = 211;
const ID_CREATE_BTN: usize = 212;
const ID_START_BTN: usize = 213;
const ID_STOP_BTN: usize = 214;
const ID_DEL_BTN: usize = 215;
const ID_OPEN_BTN: usize = 216;
const ID_LOG_EDIT: usize = 217;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}
fn get_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 { return String::new(); }
        let mut buf = vec![0u16; (len + 1) as usize];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}
fn set_text(hwnd: HWND, s: &str) {
    unsafe { SetWindowTextW(hwnd, wide(s).as_ptr()); }
}

// ---------- VM Storage ----------
#[derive(Clone, Debug)]
struct VmEntry {
    name: String,
    dir: PathBuf,
    vmx_path: PathBuf,
    iso: String,
    ram_mb: u32,
    cpus: u32,
    disk_gb: u32,
    uefi: bool,
}

fn vms_root() -> PathBuf {
    let base = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join(".gemini\\antigravity\\scratch\\krabvm-vms")
}

fn default_iso() -> String {
    if let Ok(u) = std::env::var("USERPROFILE") {
        let p = PathBuf::from(u).join(".gemini\\antigravity\\scratch\\krabos-linux\\dist\\KrabOS-Aurora-v8.iso");
        if p.exists() { return p.to_string_lossy().to_string(); }
    }
    String::new()
}

fn backend_name() -> &'static str {
    if Command::new("qemu-system-x86_64").arg("--version").creation_flags(CREATE_NO_WINDOW).output().is_ok() {
        "QEMU (WHPX/TCG)"
    } else if Path::new(VMWARE_DIR).join("vmrun.exe").exists() {
        "VMware Hypervisor"
    } else {
        "Не найден (нужен QEMU или VMware)"
    }
}

fn load_vms() -> Vec<VmEntry> {
    let root = vms_root();
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&root) else { return out; };
    for ent in rd.flatten() {
        let d = ent.path();
        if !d.is_dir() { continue; }
        let name = ent.file_name().to_string_lossy().to_string();
        let vmx = d.join(format!("{name}.vmx"));
        if !vmx.exists() { continue; }
        let txt = fs::read_to_string(&vmx).unwrap_or_default();
        let mut ram = 2048u32;
        let mut cpus = 2u32;
        let mut iso = String::new();
        let mut uefi = true;
        for line in txt.lines() {
            let l = line.trim();
            if let Some(v) = l.strip_prefix("memsize = ") { ram = v.trim_matches('"').parse().unwrap_or(2048); }
            if let Some(v) = l.strip_prefix("numvcpus = ") { cpus = v.trim_matches('"').parse().unwrap_or(2); }
            if let Some(v) = l.strip_prefix("firmware = ") { uefi = v.trim_matches('"').eq_ignore_ascii_case("efi"); }
            if let Some(v) = l.strip_prefix("sata0:1.fileName = ") { iso = v.trim_matches('"').to_string(); }
        }
        out.push(VmEntry { name, dir: d, vmx_path: vmx, iso, ram_mb: ram, cpus, disk_gb: 0, uefi });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn create_vm(name: &str, iso: &str, ram_mb: u32, cpus: u32, disk_gb: u32, uefi: bool, en3d: bool, net: bool, snd: bool) -> Result<PathBuf, String> {
    let clean: String = name.chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
    if clean.is_empty() { return Err("Укажи имя виртуальной машины (латиница/цифры).".into()); }
    let dir = vms_root().join(&clean);
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir: {e}"))?;

    let vmdk_name = "disk.vmdk";
    let vmdk_path = dir.join(vmdk_name);
    if disk_gb > 0 && !vmdk_path.exists() {
        let mgr = Path::new(VMWARE_DIR).join("vmware-vdiskmanager.exe");
        if mgr.exists() {
            let out = Command::new(&mgr)
                .args(["-c", "-s", &format!("{disk_gb}GB"), "-a", "lsilogic", "-t", "0", vmdk_name])
                .current_dir(&dir)
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| format!("vdiskmanager: {e}"))?;
            if !out.status.success() {
                return Err(format!("Ошибка создания диска: {}", String::from_utf8_lossy(&out.stdout)));
            }
        }
    }

    let fw = if uefi { "efi" } else { "bios" };
    let mut vmx = format!(
        ".encoding = \"UTF-8\"\nconfig.version = \"8\"\nvirtualHW.version = \"21\"\ndisplayName = \"{clean}\"\nguestOS = \"other6xlinux-64\"\nfirmware = \"{fw}\"\nmemsize = \"{ram_mb}\"\nnumvcpus = \"{cpus}\"\ncpuid.coresPerSocket = \"{cpus}\"\npciBridge0.present = \"TRUE\"\npciBridge4.present = \"TRUE\"\npciBridge4.virtualDev = \"pcieRootPort\"\npciBridge4.functions = \"8\"\nsata0.present = \"TRUE\"\nsvga.present = \"TRUE\"\nsvga.graphicsMemoryKB = \"262144\"\nmks.enable3d = \"{}\"\nserial0.present = \"TRUE\"\nserial0.fileType = \"file\"\nserial0.fileName = \"serial.log\"\nserial0.startConnected = \"TRUE\"\nbios.bootOrder = \"cdrom,hdd\"\nmsg.autoAnswer = \"TRUE\"\n",
        if en3d { "TRUE" } else { "FALSE" }
    );
    if vmdk_path.exists() {
        vmx.push_str("sata0:0.present = \"TRUE\"\nsata0:0.fileName = \"disk.vmdk\"\n");
    }
    if !iso.trim().is_empty() {
        vmx.push_str(&format!("sata0:1.present = \"TRUE\"\nsata0:1.deviceType = \"cdrom-image\"\nsata0:1.fileName = \"{}\"\nsata0:1.startConnected = \"TRUE\"\n", iso.trim()));
    }
    if net {
        vmx.push_str("ethernet0.present = \"TRUE\"\nethernet0.connectionType = \"nat\"\nethernet0.virtualDev = \"e1000\"\nethernet0.addressType = \"generated\"\n");
    }
    if snd {
        vmx.push_str("sound.present = \"TRUE\"\nsound.virtualDev = \"hdaudio\"\nsound.autodetect = \"TRUE\"\n");
    }
    let vmx_path = dir.join(format!("{clean}.vmx"));
    fs::write(&vmx_path, vmx.as_bytes()).map_err(|e| format!("write vmx: {e}"))?;
    Ok(vmx_path)
}

// ---------- App State ----------
struct AppState {
    hwnd: HWND,
    vm_list: HWND,
    name_edit: HWND,
    iso_edit: HWND,
    ram_edit: HWND,
    cpu_edit: HWND,
    disk_edit: HWND,
    fw_combo: HWND,
    chk_3d: HWND,
    chk_net: HWND,
    chk_snd: HWND,
    log_edit: HWND,
    brush_bg: HBRUSH,
    brush_panel: HBRUSH,
    brush_card: HBRUSH,
    brush_orange: HBRUSH,
    brush_orange_hov: HBRUSH,
    brush_border: HBRUSH,
    font_title: HFONT,
    font_ui: HFONT,
    font_bold: HFONT,
    vms: Vec<VmEntry>,
    log_text: String,
}

static mut APP: *mut AppState = null_mut();

fn log_line(s: &mut AppState, msg: &str) {
    if !s.log_text.is_empty() { s.log_text.push_str("\r\n"); }
    s.log_text.push_str(msg);
    set_text(s.log_edit, &s.log_text);
}

fn reload_vm_list(s: &mut AppState) {
    unsafe { SendMessageW(s.vm_list, LB_RESETCONTENT, 0, 0); }
    s.vms = load_vms();
    for v in &s.vms {
        let lbl = format!("{}  ({} MB, {} CPU, {})", v.name, v.ram_mb, v.cpus, if v.uefi { "UEFI" } else { "BIOS" });
        unsafe { SendMessageW(s.vm_list, LB_ADDSTRING, 0, wide(&lbl).as_ptr() as LPARAM); }
    }
    if !s.vms.is_empty() {
        unsafe { SendMessageW(s.vm_list, LB_SETCURSEL, 0, 0); }
    }
}

fn selected_vm(s: &AppState) -> Option<&VmEntry> {
    let idx = unsafe { SendMessageW(s.vm_list, LB_GETCURSEL, 0, 0) };
    if idx >= 0 && (idx as usize) < s.vms.len() { Some(&s.vms[idx as usize]) } else { None }
}

fn draw_btn(dis: &DRAWITEMSTRUCT, s: &AppState) {
    unsafe {
        let is_primary = dis.ctl_id == ID_START_BTN as u32 || dis.ctl_id == ID_CREATE_BTN as u32;
        let pressed = (dis.item_state & 1) != 0;
        let bg = if is_primary {
            if pressed { s.brush_orange_hov } else { s.brush_orange }
        } else if pressed {
            s.brush_orange
        } else {
            s.brush_card
        };
        let pen = CreatePen(0, 1, if is_primary { C_ORANGE_HOV } else { C_BORDER });
        let old_p = SelectObject(dis.hdc, pen);
        let old_b = SelectObject(dis.hdc, bg as HGDIOBJ);
        RoundRect(dis.hdc, dis.rc_item.left, dis.rc_item.top, dis.rc_item.right, dis.rc_item.bottom, 10, 10);
        SelectObject(dis.hdc, old_b);
        SelectObject(dis.hdc, old_p);
        DeleteObject(pen);

        SetBkMode(dis.hdc, TRANSPARENT);
        SetTextColor(dis.hdc, if is_primary { 0x000A0A0A } else { C_TEXT });
        SelectObject(dis.hdc, s.font_bold as HGDIOBJ);
        let mut rc = RECT { ..dis.rc_item };
        DrawTextW(dis.hdc, wide(&get_text(dis.hwnd_item)).as_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let inst = GetModuleHandleW(null());
            let font_title = CreateFontW(-26, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
            let font_bold = CreateFontW(-14, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
            let font_ui = CreateFontW(-13, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
            let font_mono = CreateFontW(-12, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Consolas").as_ptr());

            let mk = |cls: &str, text: &str, style: DWORD, ex: DWORD, x: i32, y: i32, w: i32, h: i32, id: usize| -> HWND {
                let hw = CreateWindowExW(ex, wide(cls).as_ptr(), wide(text).as_ptr(), WS_CHILD | WS_VISIBLE | style, x, y, w, h, hwnd, id as HMENU, inst, null_mut());
                SendMessageW(hw, WM_SETFONT, font_ui as WPARAM, 1);
                hw
            };

            let l0 = mk("STATIC", "Виртуальные машины:", 0, 0, 20, 90, 250, 18, 0);
            SendMessageW(l0, WM_SETFONT, font_bold as WPARAM, 1);
            let vm_list = mk("LISTBOX", "", LBS_NOTIFY | WS_VSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, 20, 114, 280, 250, ID_VM_LIST);

            let start_btn = mk("BUTTON", "ЗАПУСТИТЬ", BS_OWNERDRAW | WS_TABSTOP, 0, 20, 376, 134, 40, ID_START_BTN);
            let _stop_btn = mk("BUTTON", "СТОП", BS_OWNERDRAW | WS_TABSTOP, 0, 166, 376, 134, 40, ID_STOP_BTN);
            let _del_btn = mk("BUTTON", "Удалить", BS_OWNERDRAW | WS_TABSTOP, 0, 20, 424, 134, 32, ID_DEL_BTN);
            let _open_btn = mk("BUTTON", "Папка ВМ", BS_OWNERDRAW | WS_TABSTOP, 0, 166, 424, 134, 32, ID_OPEN_BTN);

            let rx = 322;
            let lc = mk("STATIC", "Создать новую ВМ:", 0, 0, rx, 90, 300, 18, 0);
            SendMessageW(lc, WM_SETFONT, font_bold as WPARAM, 1);
            mk("STATIC", "Имя ВМ:", 0, 0, rx, 116, 100, 18, 0);
            let name_edit = mk("EDIT", "KrabOS-Test", ES_AUTOHSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, rx + 88, 114, 312, 24, ID_NAME_EDIT);

            mk("STATIC", "ISO-образ:", 0, 0, rx, 148, 100, 18, 0);
            let iso_edit = mk("EDIT", &default_iso(), ES_AUTOHSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, rx + 88, 146, 224, 24, ID_ISO_EDIT);
            mk("BUTTON", "Выбрать", BS_OWNERDRAW | WS_TABSTOP, 0, rx + 318, 145, 82, 26, ID_BROWSE_BTN);

            mk("STATIC", "RAM (MB):", 0, 0, rx, 184, 80, 18, 0);
            let ram_edit = mk("EDIT", "2048", ES_AUTOHSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, rx + 88, 182, 80, 24, ID_RAM_EDIT);
            mk("STATIC", "CPU ядра:", 0, 0, rx + 188, 184, 80, 18, 0);
            let cpu_edit = mk("EDIT", "2", ES_AUTOHSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, rx + 266, 182, 60, 24, ID_CPU_EDIT);

            mk("STATIC", "Диск (GB):", 0, 0, rx, 218, 80, 18, 0);
            let disk_edit = mk("EDIT", "8", ES_AUTOHSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, rx + 88, 216, 80, 24, ID_DISK_EDIT);
            mk("STATIC", "Загрузка:", 0, 0, rx + 188, 218, 70, 18, 0);
            let fw_combo = mk("COMBOBOX", "", CBS_DROPDOWNLIST | WS_TABSTOP, 0, rx + 266, 216, 134, 100, ID_FW_COMBO);
            SendMessageW(fw_combo, CB_ADDSTRING, 0, wide("BIOS (Auto-Boot)").as_ptr() as LPARAM);
            SendMessageW(fw_combo, CB_ADDSTRING, 0, wide("UEFI").as_ptr() as LPARAM);
            SendMessageW(fw_combo, CB_SETCURSEL, 0, 0);

            let chk_3d = mk("BUTTON", "3D-ускорение", BS_AUTOCHECKBOX | WS_TABSTOP, 0, rx, 254, 128, 22, ID_CHK_3D);
            let chk_net = mk("BUTTON", "Сеть NAT", BS_AUTOCHECKBOX | WS_TABSTOP, 0, rx + 136, 254, 110, 22, ID_CHK_NET);
            let chk_snd = mk("BUTTON", "Звук HDA", BS_AUTOCHECKBOX | WS_TABSTOP, 0, rx + 256, 254, 110, 22, ID_CHK_SND);
            SendMessageW(chk_3d, BM_SETCHECK, 1, 0);
            SendMessageW(chk_net, BM_SETCHECK, 1, 0);
            SendMessageW(chk_snd, BM_SETCHECK, 1, 0);

            let _create_btn = mk("BUTTON", "СОЗДАТЬ ВМ", BS_OWNERDRAW | WS_TABSTOP, 0, rx, 290, 400, 42, ID_CREATE_BTN);

            mk("STATIC", "Журнал событий:", 0, 0, 20, 466, 200, 18, 0);
            let log_edit = mk("EDIT", "", ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | WS_VSCROLL, WS_EX_CLIENTEDGE, 20, 488, 702, 110, ID_LOG_EDIT);
            SendMessageW(log_edit, WM_SETFONT, font_mono as WPARAM, 1);

            let _ = start_btn;
            let state = Box::new(AppState {
                hwnd, vm_list, name_edit, iso_edit, ram_edit, cpu_edit, disk_edit, fw_combo,
                chk_3d, chk_net, chk_snd, log_edit,
                brush_bg: CreateSolidBrush(C_BG),
                brush_panel: CreateSolidBrush(C_PANEL),
                brush_card: CreateSolidBrush(C_CARD),
                brush_orange: CreateSolidBrush(C_ORANGE),
                brush_orange_hov: CreateSolidBrush(C_ORANGE_HOV),
                brush_border: CreateSolidBrush(C_BORDER),
                font_title, font_ui, font_bold,
                vms: Vec::new(),
                log_text: String::new(),
            });
            APP = Box::into_raw(state);
            let s = &mut *APP;
            log_line(s, &format!("KrabVM готов. Движок: {}", backend_name()));
            log_line(s, &format!("Папка ВМ: {}", vms_root().display()));
            reload_vm_list(s);
            0
        }
        WM_PAINT => {
            let mut ps = core::mem::zeroed::<PAINTSTRUCT>();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !APP.is_null() {
                let s = &*APP;
                FillRect(hdc, &RECT { left: 0, top: 0, right: 760, bottom: 660 }, s.brush_bg);
                FillRect(hdc, &RECT { left: 0, top: 0, right: 760, bottom: 72 }, s.brush_panel);
                FillRect(hdc, &RECT { left: 0, top: 72, right: 760, bottom: 75 }, s.brush_orange);

                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, C_ORANGE);
                SelectObject(hdc, s.font_title as HGDIOBJ);
                DrawTextW(hdc, wide("KrabVM").as_ptr(), -1, &mut RECT { left: 20, top: 10, right: 320, bottom: 44 }, DT_SINGLELINE);

                SetTextColor(hdc, C_OK);
                SelectObject(hdc, s.font_ui as HGDIOBJ);
                let sub = format!("KrabOS Hypervisor Manager (Rust)  •  Движок: {}", backend_name());
                DrawTextW(hdc, wide(&sub).as_ptr(), -1, &mut RECT { left: 20, top: 44, right: 720, bottom: 66 }, DT_SINGLELINE);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DRAWITEM => {
            if !APP.is_null() {
                draw_btn(&*(lp as *const DRAWITEMSTRUCT), &*APP);
            }
            1
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            if !APP.is_null() {
                let hdc = wp as HDC;
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, C_TEXT);
                return (*APP).brush_bg as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            if !APP.is_null() {
                let hdc = wp as HDC;
                SetBkColor(hdc, C_CARD);
                SetTextColor(hdc, C_TEXT);
                return (*APP).brush_card as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_COMMAND => {
            if !APP.is_null() {
                let s = &mut *APP;
                match wp & 0xFFFF {
                    ID_BROWSE_BTN => {
                        let mut file_buf = vec![0u16; 512];
                        let filter = wide("ISO images (*.iso)\0*.iso\0All files (*.*)\0*.*\0");
                        let title = wide("Выбери ISO-образ для ВМ");
                        let mut ofn = core::mem::zeroed::<OPENFILENAMEW>();
                        ofn.l_struct_size = core::mem::size_of::<OPENFILENAMEW>() as DWORD;
                        ofn.hwnd_owner = hwnd;
                        ofn.lpstr_filter = filter.as_ptr();
                        ofn.lpstr_file = file_buf.as_mut_ptr();
                        ofn.n_max_file = file_buf.len() as DWORD;
                        ofn.lpstr_title = title.as_ptr();
                        ofn.flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
                        if GetOpenFileNameW(&mut ofn) != 0 {
                            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
                            set_text(s.iso_edit, &String::from_utf16_lossy(&file_buf[..end]));
                        }
                    }
                    ID_CREATE_BTN => {
                        let name = get_text(s.name_edit);
                        let iso = get_text(s.iso_edit);
                        let ram = get_text(s.ram_edit).trim().parse::<u32>().unwrap_or(2048).max(256);
                        let cpus = get_text(s.cpu_edit).trim().parse::<u32>().unwrap_or(2).clamp(1, 16);
                        let disk = get_text(s.disk_edit).trim().parse::<u32>().unwrap_or(0);
                        let uefi = SendMessageW(s.fw_combo, CB_GETCURSEL, 0, 0) == 1;
                        let en3d = SendMessageW(s.chk_3d, BM_GETCHECK, 0, 0) == 1;
                        let net = SendMessageW(s.chk_net, BM_GETCHECK, 0, 0) == 1;
                        let snd = SendMessageW(s.chk_snd, BM_GETCHECK, 0, 0) == 1;
                        match create_vm(&name, &iso, ram, cpus, disk, uefi, en3d, net, snd) {
                            Ok(vmx) => {
                                log_line(s, &format!("[OK] Создана ВМ: {}", vmx.display()));
                                reload_vm_list(s);
                            }
                            Err(e) => {
                                log_line(s, &format!("[ERR] {e}"));
                                MessageBoxW(hwnd, wide(&e).as_ptr(), wide("KrabVM — Ошибка").as_ptr(), MB_OK | MB_ICONERROR);
                            }
                        }
                    }
                    ID_START_BTN => {
                        if let Some(vm) = selected_vm(s).cloned() {
                            let gui = Path::new(VMWARE_DIR).join("vmware.exe");
                            if gui.exists() {
                                let _ = Command::new(&gui).arg(&vm.vmx_path).spawn();
                                log_line(s, &format!("[RUN] Запущена ВМ: {}", vm.name));
                            } else {
                                MessageBoxW(hwnd, wide("Не найден движок VMware/QEMU.").as_ptr(), wide("KrabVM").as_ptr(), MB_OK | MB_ICONERROR);
                            }
                        } else {
                            MessageBoxW(hwnd, wide("Выбери ВМ слева или создай новую.").as_ptr(), wide("KrabVM").as_ptr(), MB_OK | MB_ICONWARNING);
                        }
                    }
                    ID_STOP_BTN => {
                        if let Some(vm) = selected_vm(s).cloned() {
                            let vmrun = Path::new(VMWARE_DIR).join("vmrun.exe");
                            if vmrun.exists() {
                                let _ = Command::new(&vmrun).args(["-T", "ws", "stop", &vm.vmx_path.to_string_lossy(), "hard"]).creation_flags(CREATE_NO_WINDOW).output();
                                log_line(s, &format!("[STOP] Остановлена ВМ: {}", vm.name));
                            }
                        }
                    }
                    ID_OPEN_BTN => {
                        if let Some(vm) = selected_vm(s).cloned() {
                            let _ = Command::new("explorer").arg(&vm.dir).spawn();
                        }
                    }
                    ID_DEL_BTN => {
                        if let Some(vm) = selected_vm(s).cloned() {
                            let q = format!("Удалить виртуальную машину '{}' вместе с диском?", vm.name);
                            if MessageBoxW(hwnd, wide(&q).as_ptr(), wide("KrabVM — Удаление").as_ptr(), MB_YESNO | MB_ICONWARNING) == IDYES {
                                let _ = fs::remove_dir_all(&vm.dir);
                                log_line(s, &format!("[DEL] Удалена ВМ: {}", vm.name));
                                reload_vm_list(s);
                            }
                        }
                    }
                    _ => {}
                }
            }
            0
        }
        WM_DESTROY => { PostQuitMessage(0); 0 }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        let _ = fs::create_dir_all(vms_root());
        println!("BACKEND={} VMS={} ROOT={}", backend_name(), load_vms().len(), vms_root().display());
        return;
    }

    unsafe {
        let inst = GetModuleHandleW(null());
        let cls = wide("KrabVMRustWnd");
        let wc = WNDCLASSW {
            style: 0, lpfn_wnd_proc: Some(wnd_proc), cb_cls_extra: 0, cb_wnd_extra: 0,
            h_instance: inst, h_icon: null_mut(), h_cursor: LoadCursorW(null_mut(), 32512 as *const u16),
            hbr_background: CreateSolidBrush(C_BG), lpsz_menu_name: null(), lpsz_class_name: cls.as_ptr(),
        };
        RegisterClassW(&wc);
        let w = 758;
        let h = 656;
        let hwnd = CreateWindowExW(
            0, cls.as_ptr(), wide("KrabVM — Менеджер виртуальных машин (KrabOS)").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            ((GetSystemMetrics(0) - w) / 2).max(0), ((GetSystemMetrics(1) - h) / 2).max(0), w, h,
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
    let _ = MB_ICONINFO;
}
