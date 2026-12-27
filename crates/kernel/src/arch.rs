//! Bare-metal x86_64 CPU setup: GDT, 4-level identity paging, IDT, ISRs,
//! 8259 PIC, PIT timer (100 Hz), PS/2 keyboard (scancode set 1), CPUID, RDTSC.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

// --- Port I/O ---
#[inline]
pub unsafe fn outb(port: u16, val: u8) {
    asm!("out dx, al", in("dx") port, in("al") val, options(nomem, nostack, preserves_flags));
}

#[inline]
pub unsafe fn inb(port: u16) -> u8 {
    let val: u8;
    asm!("in al, dx", in("dx") port, out("al") val, options(nomem, nostack, preserves_flags));
    val
}

#[inline]
pub unsafe fn io_wait() {
    outb(0x80, 0);
}

#[inline]
pub fn hlt() {
    unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn sti() {
    unsafe { asm!("sti", options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn cli() {
    unsafe { asm!("cli", options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn read_cr2() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr2", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

#[inline]
pub fn read_tsc() -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags));
    }
    ((hi as u64) << 32) | lo as u64
}

pub fn cpu_vendor(out: &mut [u8; 12]) {
    let ebx: u32;
    let ecx: u32;
    let edx: u32;
    unsafe {
        asm!(
            "push rbx",
            "xor eax, eax",
            "cpuid",
            "mov {0:e}, ebx",
            "pop rbx",
            out(reg) ebx,
            out("ecx") ecx,
            out("edx") edx,
            out("eax") _,
            options(nomem, preserves_flags)
        );
    }
    out[0..4].copy_from_slice(&ebx.to_le_bytes());
    out[4..8].copy_from_slice(&edx.to_le_bytes());
    out[8..12].copy_from_slice(&ecx.to_le_bytes());
}

pub fn cpu_brand(out: &mut [u8; 48]) -> usize {
    let max_ext: u32;
    unsafe {
        asm!(
            "push rbx",
            "mov eax, 0x80000000",
            "cpuid",
            "pop rbx",
            out("eax") max_ext,
            out("ecx") _,
            out("edx") _,
            options(nomem, preserves_flags)
        );
    }
    if max_ext < 0x8000_0004 {
        let fallback = b"x86_64 Compatible CPU";
        out[..fallback.len()].copy_from_slice(fallback);
        return fallback.len();
    }
    for i in 0..3u32 {
        let leaf = 0x8000_0002 + i;
        let a: u32;
        let b: u32;
        let c: u32;
        let d: u32;
        unsafe {
            asm!(
                "push rbx",
                "cpuid",
                "mov {b_out:e}, ebx",
                "pop rbx",
                b_out = out(reg) b,
                inout("eax") leaf => a,
                out("ecx") c,
                out("edx") d,
                options(nomem, preserves_flags)
            );
        }
        let off = i as usize * 16;
        out[off..off + 4].copy_from_slice(&a.to_le_bytes());
        out[off + 4..off + 8].copy_from_slice(&b.to_le_bytes());
        out[off + 8..off + 12].copy_from_slice(&c.to_le_bytes());
        out[off + 12..off + 16].copy_from_slice(&d.to_le_bytes());
    }
    // Trim trailing NULs and spaces
    let mut len = 48;
    while len > 0 && (out[len - 1] == 0 || out[len - 1] == b' ') {
        len -= 1;
    }
    len
}

pub fn reboot() -> ! {
    cli();
    unsafe {
        // Wait for input buffer clear, pulse CPU reset line via 8042
        for _ in 0..100_000 {
            if inb(0x64) & 0x02 == 0 {
                break;
            }
        }
        outb(0x64, 0xFE);
    }
    loop {
        hlt();
    }
}

pub fn halt_forever() -> ! {
    cli();
    loop {
        hlt();
    }
}

// --- 64-bit GDT ---
#[repr(C, packed)]
struct GdtPointer {
    limit: u16,
    base: u64,
}

#[repr(C, align(16))]
struct Gdt([u64; 3]);

static mut GDT: Gdt = Gdt([
    0x0000_0000_0000_0000, // 0x00 null
    0x00AF_9A00_0000_FFFF, // 0x08 kernel code 64-bit
    0x00CF_9200_0000_FFFF, // 0x10 kernel data
]);

pub fn init_gdt() {
    unsafe {
        let gdt_ptr = GdtPointer {
            limit: (core::mem::size_of::<Gdt>() - 1) as u16,
            base: core::ptr::addr_of!(GDT) as u64,
        };
        asm!(
            "lgdt [{}]",
            "push 0x08",
            "lea rax, [rip + 2f]",
            "push rax",
            "retfq",
            "2:",
            "mov ax, 0x10",
            "mov ds, ax",
            "mov es, ax",
            "mov ss, ax",
            "mov fs, ax",
            "mov gs, ax",
            in(reg) &gdt_ptr,
            out("rax") _,
            options(preserves_flags)
        );
    }
}

// --- Own 4-level identity page tables (2 MiB huge pages, covers 0..4 GiB + optional high slot) ---
#[repr(C, align(4096))]
struct PageTable([u64; 512]);

const PT_PRESENT: u64 = 1 << 0;
const PT_RW: u64 = 1 << 1;
const PT_PS: u64 = 1 << 7; // 2 MiB huge page

static mut PML4: PageTable = PageTable([0; 512]);
static mut PDPT: PageTable = PageTable([0; 512]);
static mut PDS: [PageTable; 4] = [
    PageTable([0; 512]),
    PageTable([0; 512]),
    PageTable([0; 512]),
    PageTable([0; 512]),
];
static mut EXTRA_PD: PageTable = PageTable([0; 512]);
static mut EXTRA_PDPT_IDX: usize = usize::MAX;

pub fn init_paging(fb_base: u64, kernel_base: u64) {
    unsafe {
        let pdpt_addr = core::ptr::addr_of!(PDPT) as u64;
        PML4.0[0] = pdpt_addr | PT_PRESENT | PT_RW;

        for gi in 0..4usize {
            let pd_addr = core::ptr::addr_of!(PDS[gi]) as u64;
            PDPT.0[gi] = pd_addr | PT_PRESENT | PT_RW;
            for pi in 0..512usize {
                let phys = ((gi as u64) << 30) | ((pi as u64) << 21);
                PDS[gi].0[pi] = phys | PT_PRESENT | PT_RW | PT_PS;
            }
        }

        // If GOP framebuffer lives above 4 GiB, map its 1 GiB window too.
        ensure_high_1gb(fb_base);
        ensure_high_1gb(kernel_base);

        let pml4_addr = core::ptr::addr_of!(PML4) as u64;
        asm!("mov cr3, {}", in(reg) pml4_addr, options(nostack, preserves_flags));
    }
}

pub unsafe fn ensure_high_1gb(addr: u64) {
    let pml4_idx = ((addr >> 39) & 0x1FF) as usize;
    let pdpt_idx = ((addr >> 30) & 0x1FF) as usize;
    if pml4_idx == 0 && pdpt_idx < 4 {
        return;
    }
    if pml4_idx == 0 && (EXTRA_PDPT_IDX == usize::MAX || EXTRA_PDPT_IDX == pdpt_idx) {
        let base_gb = (pdpt_idx as u64) << 30;
        for pi in 0..512usize {
            EXTRA_PD.0[pi] = (base_gb | ((pi as u64) << 21)) | PT_PRESENT | PT_RW | PT_PS;
        }
        PDPT.0[pdpt_idx] = (core::ptr::addr_of!(EXTRA_PD) as u64) | PT_PRESENT | PT_RW;
        EXTRA_PDPT_IDX = pdpt_idx;
    }
}

// --- IDT + Interrupt Frame + ISR Stubs ---
#[repr(C, packed)]
#[derive(Clone, Copy)]
struct IdtEntry {
    off_low: u16,
    selector: u16,
    ist: u8,
    attr: u8,
    off_mid: u16,
    off_high: u32,
    zero: u32,
}

impl IdtEntry {
    const fn missing() -> Self {
        Self {
            off_low: 0,
            selector: 0,
            ist: 0,
            attr: 0,
            off_mid: 0,
            off_high: 0,
            zero: 0,
        }
    }
    fn set_handler(&mut self, handler: u64) {
        self.off_low = handler as u16;
        self.selector = 0x08;
        self.ist = 0;
        self.attr = 0x8E; // Present, DPL=0, Interrupt Gate
        self.off_mid = (handler >> 16) as u16;
        self.off_high = (handler >> 32) as u32;
        self.zero = 0;
    }
}

#[repr(C, packed)]
struct IdtPointer {
    limit: u16,
    base: u64,
}

#[repr(C)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
}

static mut IDT: [IdtEntry; 256] = [IdtEntry::missing(); 256];
static mut EXC_HANDLER: Option<fn(&InterruptFrame)> = None;

pub fn set_exception_handler(f: fn(&InterruptFrame)) {
    unsafe {
        EXC_HANDLER = Some(f);
    }
}

global_asm!(
    r#"
.macro ISR_NOERR num
.global isr_\num
isr_\num:
    push 0
    push \num
    jmp isr_common
.endm

.macro ISR_ERR num
.global isr_\num
isr_\num:
    push \num
    jmp isr_common
.endm

ISR_NOERR 0
ISR_NOERR 1
ISR_NOERR 2
ISR_NOERR 3
ISR_NOERR 4
ISR_NOERR 5
ISR_NOERR 6
ISR_NOERR 7
ISR_ERR   8
ISR_NOERR 9
ISR_ERR   10
ISR_ERR   11
ISR_ERR   12
ISR_ERR   13
ISR_ERR   14
ISR_NOERR 15
ISR_NOERR 16
ISR_ERR   17
ISR_NOERR 18
ISR_NOERR 19
ISR_NOERR 20
ISR_ERR   21
ISR_NOERR 32
ISR_NOERR 33
ISR_NOERR 44

isr_common:
    push rax
    push rbx
    push rcx
    push rdx
    push rbp
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15

    mov rdi, rsp
    call rust_interrupt_dispatch

    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbp
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16
    iretq
"#
);

extern "C" {
    fn isr_0();
    fn isr_1();
    fn isr_2();
    fn isr_3();
    fn isr_4();
    fn isr_5();
    fn isr_6();
    fn isr_7();
    fn isr_8();
    fn isr_9();
    fn isr_10();
    fn isr_11();
    fn isr_12();
    fn isr_13();
    fn isr_14();
    fn isr_15();
    fn isr_16();
    fn isr_17();
    fn isr_18();
    fn isr_19();
    fn isr_20();
    fn isr_21();
    fn isr_32();
    fn isr_33();
    fn isr_44();
}

pub fn init_idt() {
    unsafe {
        IDT[0].set_handler(isr_0 as *const () as u64);
        IDT[1].set_handler(isr_1 as *const () as u64);
        IDT[2].set_handler(isr_2 as *const () as u64);
        IDT[3].set_handler(isr_3 as *const () as u64);
        IDT[4].set_handler(isr_4 as *const () as u64);
        IDT[5].set_handler(isr_5 as *const () as u64);
        IDT[6].set_handler(isr_6 as *const () as u64);
        IDT[7].set_handler(isr_7 as *const () as u64);
        IDT[8].set_handler(isr_8 as *const () as u64);
        IDT[9].set_handler(isr_9 as *const () as u64);
        IDT[10].set_handler(isr_10 as *const () as u64);
        IDT[11].set_handler(isr_11 as *const () as u64);
        IDT[12].set_handler(isr_12 as *const () as u64);
        IDT[13].set_handler(isr_13 as *const () as u64);
        IDT[14].set_handler(isr_14 as *const () as u64);
        IDT[15].set_handler(isr_15 as *const () as u64);
        IDT[16].set_handler(isr_16 as *const () as u64);
        IDT[17].set_handler(isr_17 as *const () as u64);
        IDT[18].set_handler(isr_18 as *const () as u64);
        IDT[19].set_handler(isr_19 as *const () as u64);
        IDT[20].set_handler(isr_20 as *const () as u64);
        IDT[21].set_handler(isr_21 as *const () as u64);
        IDT[32].set_handler(isr_32 as *const () as u64);
        IDT[33].set_handler(isr_33 as *const () as u64);
        IDT[44].set_handler(isr_44 as *const () as u64);

        let idt_ptr = IdtPointer {
            limit: (core::mem::size_of::<[IdtEntry; 256]>() - 1) as u16,
            base: core::ptr::addr_of!(IDT) as u64,
        };
        asm!("lidt [{}]", in(reg) &idt_ptr, options(nostack, preserves_flags));
    }
}

// --- 8259 PIC + PIT (100 Hz) ---
pub fn init_pic_and_pit() {
    unsafe {
        // Remap master PIC to 0x20, slave PIC to 0x28
        outb(0x20, 0x11);
        io_wait();
        outb(0xA0, 0x11);
        io_wait();
        outb(0x21, 0x20);
        io_wait();
        outb(0xA1, 0x28);
        io_wait();
        outb(0x21, 0x04);
        io_wait();
        outb(0xA1, 0x02);
        io_wait();
        outb(0x21, 0x01);
        io_wait();
        outb(0xA1, 0x01);
        io_wait();
        // Unmask IRQ0 (timer), IRQ1 (keyboard), IRQ2 (slave cascade) on master,
        // and IRQ12 (PS/2 mouse, bit 4) on slave.
        outb(0x21, 0xF8);
        outb(0xA1, 0xEF);

        // Configure PIT channel 0 to 100 Hz
        let divisor: u16 = 11932;
        outb(0x43, 0x36);
        outb(0x40, (divisor & 0xFF) as u8);
        outb(0x40, (divisor >> 8) as u8);
    }
}

// --- Timer & Keyboard ring buffer ---
pub static TICKS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    Char(u8),
    Enter,
    Backspace,
    Tab,
    Esc,
    Up,
    Down,
    Left,
    Right,
}

const KEY_BUF_LEN: usize = 64;
static mut KEY_BUF: [u8; KEY_BUF_LEN] = [0; KEY_BUF_LEN];
static KEY_HEAD: AtomicUsize = AtomicUsize::new(0);
static KEY_TAIL: AtomicUsize = AtomicUsize::new(0);
static SHIFT_DOWN: AtomicBool = AtomicBool::new(false);
static CAPS_LOCK: AtomicBool = AtomicBool::new(false);
static EXT_PREFIX: AtomicBool = AtomicBool::new(false);

fn push_key_code(code: u8) {
    let head = KEY_HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % KEY_BUF_LEN;
    if next != KEY_TAIL.load(Ordering::Acquire) {
        unsafe {
            KEY_BUF[head] = code;
        }
        KEY_HEAD.store(next, Ordering::Release);
    }
}

pub fn pop_key() -> Option<KeyEvent> {
    let tail = KEY_TAIL.load(Ordering::Relaxed);
    if tail == KEY_HEAD.load(Ordering::Acquire) {
        return None;
    }
    let code = unsafe { KEY_BUF[tail] };
    KEY_TAIL.store((tail + 1) % KEY_BUF_LEN, Ordering::Release);
    match code {
        0x81 => Some(KeyEvent::Enter),
        0x82 => Some(KeyEvent::Backspace),
        0x83 => Some(KeyEvent::Tab),
        0x84 => Some(KeyEvent::Esc),
        0x85 => Some(KeyEvent::Up),
        0x86 => Some(KeyEvent::Down),
        0x87 => Some(KeyEvent::Left),
        0x88 => Some(KeyEvent::Right),
        c => Some(KeyEvent::Char(c)),
    }
}

fn handle_scancode(sc: u8) {
    if sc == 0xE0 {
        EXT_PREFIX.store(true, Ordering::Relaxed);
        return;
    }
    let ext = EXT_PREFIX.swap(false, Ordering::Relaxed);
    if ext {
        match sc {
            0x48 => push_key_code(0x85), // Up
            0x50 => push_key_code(0x86), // Down
            0x4B => push_key_code(0x87), // Left
            0x4D => push_key_code(0x88), // Right
            _ => {}
        }
        return;
    }
    match sc {
        0x2A | 0x36 => SHIFT_DOWN.store(true, Ordering::Relaxed),
        0xAA | 0xB6 => SHIFT_DOWN.store(false, Ordering::Relaxed),
        0x3A => {
            let v = CAPS_LOCK.load(Ordering::Relaxed);
            CAPS_LOCK.store(!v, Ordering::Relaxed);
        }
        0x1C => push_key_code(0x81), // Enter
        0x0E => push_key_code(0x82), // Backspace
        0x0F => push_key_code(0x83), // Tab
        0x01 => push_key_code(0x84), // Esc
        _ if sc < 0x80 => {
            let shift = SHIFT_DOWN.load(Ordering::Relaxed);
            let caps = CAPS_LOCK.load(Ordering::Relaxed);
            if let Some(ch) = scancode_to_ascii(sc, shift, caps) {
                push_key_code(ch);
            }
        }
        _ => {}
    }
}

fn scancode_to_ascii(sc: u8, shift: bool, caps: bool) -> Option<u8> {
    let base = match sc {
        0x02 => (b'1', b'!'),
        0x03 => (b'2', b'@'),
        0x04 => (b'3', b'#'),
        0x05 => (b'4', b'$'),
        0x06 => (b'5', b'%'),
        0x07 => (b'6', b'^'),
        0x08 => (b'7', b'&'),
        0x09 => (b'8', b'*'),
        0x0A => (b'9', b'('),
        0x0B => (b'0', b')'),
        0x0C => (b'-', b'_'),
        0x0D => (b'=', b'+'),
        0x10 => (b'q', b'Q'),
        0x11 => (b'w', b'W'),
        0x12 => (b'e', b'E'),
        0x13 => (b'r', b'R'),
        0x14 => (b't', b'T'),
        0x15 => (b'y', b'Y'),
        0x16 => (b'u', b'U'),
        0x17 => (b'i', b'I'),
        0x18 => (b'o', b'O'),
        0x19 => (b'p', b'P'),
        0x1A => (b'[', b'{'),
        0x1B => (b']', b'}'),
        0x1E => (b'a', b'A'),
        0x1F => (b's', b'S'),
        0x20 => (b'd', b'D'),
        0x21 => (b'f', b'F'),
        0x22 => (b'g', b'G'),
        0x23 => (b'h', b'H'),
        0x24 => (b'j', b'J'),
        0x25 => (b'k', b'K'),
        0x26 => (b'l', b'L'),
        0x27 => (b';', b':'),
        0x28 => (b'\'', b'"'),
        0x29 => (b'`', b'~'),
        0x2B => (b'\\', b'|'),
        0x2C => (b'z', b'Z'),
        0x2D => (b'x', b'X'),
        0x2E => (b'c', b'C'),
        0x2F => (b'v', b'V'),
        0x30 => (b'b', b'B'),
        0x31 => (b'n', b'N'),
        0x32 => (b'm', b'M'),
        0x33 => (b',', b'<'),
        0x34 => (b'.', b'>'),
        0x35 => (b'/', b'?'),
        0x39 => (b' ', b' '),
        _ => return None,
    };
    let is_letter = base.0.is_ascii_lowercase();
    let upper = if is_letter { shift ^ caps } else { shift };
    Some(if upper { base.1 } else { base.0 })
}

/// Drain any pending i8042 bytes routing strictly by status bit 5 (AUX_OBF).
pub fn poll_ps2() {
    unsafe {
        for _ in 0..32 {
            let status = inb(0x64);
            if (status & 0x01) == 0 {
                break;
            }
            let data = inb(0x60);
            if (status & 0x20) != 0 {
                crate::drivers::mouse::handle_byte(data);
            } else {
                handle_scancode(data);
            }
        }
    }
}

#[no_mangle]
extern "C" fn rust_interrupt_dispatch(frame: &InterruptFrame) {
    match frame.vector {
        32 => {
            TICKS.fetch_add(1, Ordering::Relaxed);
            unsafe { outb(0x20, 0x20) };
        }
        33 => {
            poll_ps2();
            unsafe { outb(0x20, 0x20) };
        }
        44 => {
            poll_ps2();
            unsafe {
                outb(0xA0, 0x20);
                outb(0x20, 0x20);
            }
        }
        _ => {
            let handler = unsafe { EXC_HANDLER };
            if let Some(h) = handler {
                h(frame);
            }
            halt_forever();
        }
    }
}

pub fn exception_name(vec: u64) -> &'static str {
    match vec {
        0 => "Divide-by-Zero (#DE)",
        1 => "Debug (#DB)",
        2 => "Non-Maskable Interrupt",
        3 => "Breakpoint (#BP)",
        4 => "Overflow (#OF)",
        5 => "Bound Range Exceeded (#BR)",
        6 => "Invalid Opcode (#UD)",
        7 => "Device Not Available (#NM)",
        8 => "Double Fault (#DF)",
        10 => "Invalid TSS (#TS)",
        11 => "Segment Not Present (#NP)",
        12 => "Stack-Segment Fault (#SS)",
        13 => "General Protection Fault (#GP)",
        14 => "Page Fault (#PF)",
        16 => "x87 Floating-Point (#MF)",
        17 => "Alignment Check (#AC)",
        18 => "Machine Check (#MC)",
        19 => "SIMD Floating-Point (#XM)",
        _ => "CPU Exception",
    }
}
