//! Mouse driver: supports VMware `vmmouse` absolute pointer (seamless cursor,
//! backdoor port 0x5658) with automatic fallback to standard PS/2 mouse (IRQ12).

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, Ordering};

use crate::arch::{inb, outb};

const VMWARE_MAGIC: u32 = 0x564D_5868;
const VMWARE_PORT: u16 = 0x5658;
const CMD_GETVERSION: u32 = 10;
const CMD_ABSPOINTER_DATA: u32 = 39;
const CMD_ABSPOINTER_STATUS: u32 = 40;
const CMD_ABSPOINTER_COMMAND: u32 = 41;
const VMMOUSE_READ_ID: u32 = 0x4541_4552;
const VMMOUSE_REQUEST_ABSOLUTE: u32 = 0x5342_4152;
const VMMOUSE_VERSION: u32 = 0x3442_554A;
const VMMOUSE_LEFT_BUTTON: u32 = 0x20;

static PRESENT: AtomicBool = AtomicBool::new(false);
static VMMOUSE_ACTIVE: AtomicBool = AtomicBool::new(false);
static MAX_X: AtomicI32 = AtomicI32::new(1023);
static MAX_Y: AtomicI32 = AtomicI32::new(767);
static CUR_X: AtomicI32 = AtomicI32::new(512);
static CUR_Y: AtomicI32 = AtomicI32::new(384);
static BUTTONS: AtomicU8 = AtomicU8::new(0);
static IRQ_COUNT: AtomicU32 = AtomicU32::new(0);
static DIRTY: AtomicBool = AtomicBool::new(true);

static mut CYCLE: u8 = 0;
static mut PKT: [u8; 3] = [0; 3];

#[derive(Clone, Copy)]
pub struct MouseState {
    pub present: bool,
    pub vmmouse: bool,
    pub x: i32,
    pub y: i32,
    pub left: bool,
    pub irq_count: u32,
}

#[inline]
unsafe fn vmware_cmd(cmd: u32, arg: u32) -> (u32, u32, u32, u32) {
    let mut eax: u32;
    let mut ebx: u32;
    let mut ecx: u32;
    let mut edx: u32;
    asm!(
        "push rbx",
        "mov ebx, {arg:e}",
        "in eax, dx",
        "mov {ebx_out:e}, ebx",
        "pop rbx",
        arg = in(reg) arg,
        ebx_out = out(reg) ebx,
        inout("eax") VMWARE_MAGIC => eax,
        inout("ecx") cmd => ecx,
        inout("edx") VMWARE_PORT as u32 => edx,
        options(nomem, preserves_flags)
    );
    (eax, ebx, ecx, edx)
}

unsafe fn try_init_vmmouse() -> bool {
    let (eax, ebx, _, _) = vmware_cmd(CMD_GETVERSION, 0);
    if eax == 0xFFFF_FFFF || ebx != VMWARE_MAGIC {
        return false;
    }
    let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_READ_ID);
    let (status, _, _, _) = vmware_cmd(CMD_ABSPOINTER_STATUS, 0);
    if (status & 0xFFFF_0000) == 0xFFFF_0000 || (status & 0xFFFF) == 0 {
        return false;
    }
    let (ver, _, _, _) = vmware_cmd(CMD_ABSPOINTER_DATA, 1);
    if ver != VMMOUSE_VERSION {
        return false;
    }
    let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_REQUEST_ABSOLUTE);
    VMMOUSE_ACTIVE.store(true, Ordering::Release);
    true
}

unsafe fn wait_write() -> bool {
    for _ in 0..100_000 {
        if (inb(0x64) & 0x02) == 0 {
            return true;
        }
    }
    false
}

unsafe fn wait_read() -> bool {
    for _ in 0..100_000 {
        if (inb(0x64) & 0x01) != 0 {
            return true;
        }
    }
    false
}

unsafe fn mouse_write(val: u8) {
    let _ = wait_write();
    outb(0x64, 0xD4);
    let _ = wait_write();
    outb(0x60, val);
}

unsafe fn read_ack() -> u8 {
    if wait_read() {
        inb(0x60)
    } else {
        0xFF
    }
}

pub fn drain_i8042() {
    unsafe {
        for _ in 0..64 {
            if (inb(0x64) & 0x01) == 0 {
                break;
            }
            let _ = inb(0x60);
        }
    }
}

pub fn init(width: usize, height: usize) -> (bool, bool) {
    let w = (width as i32).max(1);
    let h = (height as i32).max(1);
    MAX_X.store(w - 1, Ordering::Relaxed);
    MAX_Y.store(h - 1, Ordering::Relaxed);
    CUR_X.store(w / 2, Ordering::Relaxed);
    CUR_Y.store(h / 2, Ordering::Relaxed);

    let ps2_ok = unsafe {
        drain_i8042();

        // Enable both PS/2 ports explicitly
        if wait_write() {
            outb(0x64, 0xAE);
        }
        if wait_write() {
            outb(0x64, 0xA8);
        }

        // Read & update controller command byte: enable IRQ1 + IRQ12 and both clocks
        let mut ok = false;
        if wait_write() {
            outb(0x64, 0x20);
            if wait_read() {
                let mut status = inb(0x60);
                status |= 0x03;
                status &= !0x30;
                if wait_write() {
                    outb(0x64, 0x60);
                    if wait_write() {
                        outb(0x60, status);
                        mouse_write(0xF6);
                        let ack1 = read_ack();
                        mouse_write(0xF4);
                        let ack2 = read_ack();
                        ok = ack1 == 0xFA || ack2 == 0xFA;
                    }
                }
            }
        }
        drain_i8042();
        ok
    };

    // Upgrade to VMware absolute pointer when available (seamless, no grab needed).
    let vm_ok = unsafe { try_init_vmmouse() };
    let any_ok = ps2_ok || vm_ok;
    PRESENT.store(any_ok, Ordering::Relaxed);
    (any_ok, vm_ok)
}

pub fn poll_vmmouse() {
    if !VMMOUSE_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    unsafe {
        for _ in 0..16 {
            let (status, _, _, _) = vmware_cmd(CMD_ABSPOINTER_STATUS, 0);
            if (status & 0xFFFF_0000) == 0xFFFF_0000 {
                VMMOUSE_ACTIVE.store(false, Ordering::Release);
                return;
            }
            let words = status & 0xFFFF;
            if words < 4 {
                break;
            }
            let (flags, abs_x, abs_y, _) = vmware_cmd(CMD_ABSPOINTER_DATA, 4);
            let mx = MAX_X.load(Ordering::Relaxed).max(1) as u64;
            let my = MAX_Y.load(Ordering::Relaxed).max(1) as u64;
            let nx = (((abs_x as u64) * (mx + 1)) >> 16).min(mx) as i32;
            let ny = (((abs_y as u64) * (my + 1)) >> 16).min(my) as i32;
            let btn = if (flags & VMMOUSE_LEFT_BUTTON) != 0 { 1u8 } else { 0u8 };
            CUR_X.store(nx, Ordering::Relaxed);
            CUR_Y.store(ny, Ordering::Relaxed);
            BUTTONS.store(btn, Ordering::Relaxed);
            IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
            DIRTY.store(true, Ordering::Release);
        }
    }
}

pub fn handle_byte(b: u8) {
    // When vmmouse absolute mode is active, PS/2 bytes are just wakeup notifications.
    if VMMOUSE_ACTIVE.load(Ordering::Acquire) {
        poll_vmmouse();
        return;
    }
    IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
    unsafe {
        match CYCLE {
            0 => {
                // Skip stray ACK (0xFA also has bit 3 set!)
                if b == 0xFA {
                    return;
                }
                if (b & 0x08) != 0 {
                    PKT[0] = b;
                    CYCLE = 1;
                }
            }
            1 => {
                PKT[1] = b;
                CYCLE = 2;
            }
            _ => {
                PKT[2] = b;
                CYCLE = 0;
                let flags = PKT[0];
                if (flags & 0xC0) != 0 {
                    return;
                }
                let dx = PKT[1] as i8 as i32;
                let dy = -(PKT[2] as i8 as i32);
                let mx = MAX_X.load(Ordering::Relaxed);
                let my = MAX_Y.load(Ordering::Relaxed);
                let nx = (CUR_X.load(Ordering::Relaxed) + dx).clamp(0, mx);
                let ny = (CUR_Y.load(Ordering::Relaxed) + dy).clamp(0, my);
                CUR_X.store(nx, Ordering::Relaxed);
                CUR_Y.store(ny, Ordering::Relaxed);
                BUTTONS.store(flags & 0x07, Ordering::Relaxed);
                DIRTY.store(true, Ordering::Release);
            }
        }
    }
}

pub fn state() -> MouseState {
    let btn = BUTTONS.load(Ordering::Relaxed);
    MouseState {
        present: PRESENT.load(Ordering::Relaxed),
        vmmouse: VMMOUSE_ACTIVE.load(Ordering::Relaxed),
        x: CUR_X.load(Ordering::Relaxed),
        y: CUR_Y.load(Ordering::Relaxed),
        left: (btn & 0x01) != 0,
        irq_count: IRQ_COUNT.load(Ordering::Relaxed),
    }
}

pub fn take_dirty() -> bool {
    DIRTY.swap(false, Ordering::AcqRel)
}
