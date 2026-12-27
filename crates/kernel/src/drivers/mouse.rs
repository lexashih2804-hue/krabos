//! PS/2 Mouse driver (i8042 auxiliary device on IRQ12).

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, Ordering};

use crate::arch::{inb, outb};

static PRESENT: AtomicBool = AtomicBool::new(false);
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
    pub x: i32,
    pub y: i32,
    pub left: bool,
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
    if wait_read() {
        inb(0x60)
    } else {
        0xFF
    }
}

pub fn init(width: usize, height: usize) -> bool {
    let w = (width as i32).max(1);
    let h = (height as i32).max(1);
    MAX_X.store(w - 1, Ordering::Relaxed);
    MAX_Y.store(h - 1, Ordering::Relaxed);
    CUR_X.store(w / 2, Ordering::Relaxed);
    CUR_Y.store(h / 2, Ordering::Relaxed);

    unsafe {
        // Drain stale output
        for _ in 0..16 {
            if (inb(0x64) & 0x01) == 0 {
                break;
            }
            let _ = inb(0x60);
        }

        // Enable auxiliary PS/2 device
        if !wait_write() {
            return false;
        }
        outb(0x64, 0xA8);

        // Read & update controller command byte: enable IRQ1 (bit 0) + IRQ12 (bit 1), clear clocks disable
        if !wait_write() {
            return false;
        }
        outb(0x64, 0x20);
        if !wait_read() {
            return false;
        }
        let mut status = inb(0x60);
        status |= 0x03; // enable IRQ1 and IRQ12
        status &= !0x30; // enable keyboard & mouse clocks
        if !wait_write() {
            return false;
        }
        outb(0x64, 0x60);
        if !wait_write() {
            return false;
        }
        outb(0x60, status);

        // Set defaults (0xF6) and enable packet streaming (0xF4)
        mouse_write(0xF6);
        let ack1 = read_ack();
        mouse_write(0xF4);
        let ack2 = read_ack();
        let ok = ack1 == 0xFA || ack2 == 0xFA;
        PRESENT.store(ok, Ordering::Relaxed);
        ok
    }
}

pub fn handle_byte(b: u8) {
    IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
    unsafe {
        match CYCLE {
            0 => {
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
                    return; // overflow — discard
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
        x: CUR_X.load(Ordering::Relaxed),
        y: CUR_Y.load(Ordering::Relaxed),
        left: (btn & 0x01) != 0,
        irq_count: IRQ_COUNT.load(Ordering::Relaxed),
    }
}

pub fn take_dirty() -> bool {
    DIRTY.swap(false, Ordering::AcqRel)
}
