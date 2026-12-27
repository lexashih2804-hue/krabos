//! Mouse driver: uses shared VMware `vmmouse` absolute pointer (port 0x5658)
//! with automatic fallback to standard PS/2 mouse (IRQ12).

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, Ordering};

use common::vmmouse;

use crate::arch::{inb, outb};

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
    pub right: bool,
    pub irq_count: u32,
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
    if wait_read() { inb(0x60) } else { 0xFF }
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
        if wait_write() { outb(0x64, 0xAE); }
        if wait_write() { outb(0x64, 0xA8); }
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

    let vm_ok = unsafe { vmmouse::init() };
    VMMOUSE_ACTIVE.store(vm_ok, Ordering::Release);
    let any_ok = ps2_ok || vm_ok;
    PRESENT.store(any_ok, Ordering::Relaxed);
    (any_ok, vm_ok)
}

pub fn poll_vmmouse() {
    if !VMMOUSE_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let mx = MAX_X.load(Ordering::Relaxed);
    let my = MAX_Y.load(Ordering::Relaxed);
    for _ in 0..16 {
        match unsafe { vmmouse::poll(mx, my) } {
            Ok(Some(ev)) => {
                let btn = (if ev.left { 1u8 } else { 0 }) | (if ev.right { 2u8 } else { 0 });
                CUR_X.store(ev.x, Ordering::Relaxed);
                CUR_Y.store(ev.y, Ordering::Relaxed);
                BUTTONS.store(btn, Ordering::Relaxed);
                IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
                DIRTY.store(true, Ordering::Release);
            }
            Ok(None) => break,
            Err(()) => {
                VMMOUSE_ACTIVE.store(false, Ordering::Release);
                return;
            }
        }
    }
}

pub fn handle_byte(b: u8) {
    if VMMOUSE_ACTIVE.load(Ordering::Acquire) {
        poll_vmmouse();
        return;
    }
    IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
    unsafe {
        match CYCLE {
            0 => {
                if b == 0xFA { return; }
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
                if (flags & 0xC0) != 0 { return; }
                let dx = PKT[1] as i8 as i32;
                let dy = -(PKT[2] as i8 as i32);
                let mx = MAX_X.load(Ordering::Relaxed);
                let my = MAX_Y.load(Ordering::Relaxed);
                CUR_X.store((CUR_X.load(Ordering::Relaxed) + dx).clamp(0, mx), Ordering::Relaxed);
                CUR_Y.store((CUR_Y.load(Ordering::Relaxed) + dy).clamp(0, my), Ordering::Relaxed);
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
        right: (btn & 0x02) != 0,
        irq_count: IRQ_COUNT.load(Ordering::Relaxed),
    }
}

pub fn take_dirty() -> bool {
    DIRTY.swap(false, Ordering::AcqRel)
}
