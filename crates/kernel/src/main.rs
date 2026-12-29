#![no_std]
#![no_main]

mod arch;
mod desktop;
mod drivers;
mod linux;

use core::panic::PanicInfo;

use common::bootinfo::{BootInfo, BOOT_INFO_MAGIC};
use common::config::{BufWriter, OsConfig};
use common::gfx::Canvas;
use common::uefi::serial_write_str;
use drivers::ahci::AhciDisk;
use drivers::mouse;
use drivers::pci::{self, PciDevice};
use drivers::rtc;

#[repr(C, align(16))]
struct Stack([u8; 128 * 1024]);

static mut KERNEL_STACK: Stack = Stack([0; 128 * 1024]);
static mut SAVED_INFO: BootInfo = BootInfo::empty();
static mut PCI_DEVS: [PciDevice; 32] = [PciDevice::empty(); 32];

#[no_mangle]
#[link_section = ".text.entry"]
pub extern "sysv64" fn _start(boot_info: *const BootInfo) -> ! {
    let stack_top = (core::ptr::addr_of!(KERNEL_STACK) as u64) + (128 * 1024);
    unsafe {
        core::arch::asm!(
            "mov rsp, {stack}",
            "and rsp, ~0xF",
            "mov rdi, {info}",
            "call {entry}",
            stack = in(reg) stack_top,
            info = in(reg) boot_info,
            entry = sym kernel_main,
            options(noreturn)
        );
    }
}

extern "sysv64" fn kernel_main(boot_info_ptr: *const BootInfo) -> ! {
    arch::cli();
    common::uefi::serial_init();
    serial_write_str("\n[KERNEL] KrabOS 0.6 Aurora GUI Desktop Kernel entered!\n");

    if boot_info_ptr.is_null() {
        serial_write_str("[KERNEL] FATAL: BootInfo pointer is null!\n");
        arch::halt_forever();
    }
    let info = unsafe {
        SAVED_INFO = *boot_info_ptr;
        &*core::ptr::addr_of!(SAVED_INFO)
    };
    if info.magic != BOOT_INFO_MAGIC {
        serial_write_str("[KERNEL] FATAL: BootInfo magic mismatch!\n");
        arch::halt_forever();
    }

    let kbase = _start as *const () as u64;
    arch::init_gdt();
    arch::init_paging(info.fb.base, kbase);
    arch::set_exception_handler(on_exception);
    arch::init_idt();
    arch::init_pic_and_pit();
    linux::init();
    match linux::run_elf(linux::HELLO_ELF, "HELLO.ELF") {
        Ok(res) => {
            let mut lb = [0u8; 80];
            let mut lw = BufWriter::new(&mut lb);
            lw.str("[LINUX] self-test HELLO.ELF exit=");
            lw.u64(res.exit_code as u64);
            lw.str(" syscalls=");
            lw.u64(res.syscalls);
            lw.byte(b'\n');
            serial_write_str(core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or(""));
        }
        Err(e) => {
            serial_write_str("[LINUX] self-test FAILED: ");
            serial_write_str(e.as_str());
            serial_write_str("\n");
        }
    }
    serial_write_str("[KERNEL] GDT, Paging, IDT, PIC (IRQ0/1/2/12), PIT ready\n");

    // 1. PS/2 + VMware vmmouse driver
    let (mouse_ok, vm_ok) = mouse::init(info.fb.width as usize, info.fb.height as usize);
    serial_write_str(if vm_ok {
        "[DRV] Mouse: VMware vmmouse absolute pointer + PS/2 OK\n"
    } else if mouse_ok {
        "[DRV] Mouse: PS/2 (IRQ12) OK\n"
    } else {
        "[DRV] Mouse: not detected\n"
    });

    // 2. CMOS RTC clock
    let dt = rtc::read_datetime();
    {
        let mut buf = [0u8; 64];
        let mut w = BufWriter::new(&mut buf);
        w.str("[DRV] CMOS RTC: ");
        w.u32(dt.year as u32);
        w.byte(b'-');
        w.u32(dt.month as u32);
        w.byte(b'-');
        w.u32(dt.day as u32);
        w.byte(b' ');
        w.u32(dt.hour as u32);
        w.byte(b':');
        w.u32(dt.min as u32);
        w.byte(b':');
        w.u32(dt.sec as u32);
        w.byte(b'\n');
        serial_write_str(core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""));
    }

    // 3. PCI Bus Scanner
    let pci_count = unsafe { pci::scan(&mut *core::ptr::addr_of_mut!(PCI_DEVS)) };
    let pci_slice = unsafe {
        core::slice::from_raw_parts(core::ptr::addr_of!(PCI_DEVS) as *const PciDevice, pci_count)
    };
    {
        let mut buf = [0u8; 80];
        let mut w = BufWriter::new(&mut buf);
        w.str("[DRV] PCI Bus scan found ");
        w.u32(pci_count as u32);
        w.str(" devices\n");
        serial_write_str(core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""));
        for d in pci_slice {
            let mut lb = [0u8; 80];
            let mut lw = BufWriter::new(&mut lb);
            lw.str("  PCI ");
            lw.hex64(d.bus as u64, 2);
            lw.byte(b':');
            lw.hex64(d.dev as u64, 2);
            lw.byte(b'.');
            lw.u32(d.func as u32);
            lw.str(" ");
            lw.hex64(d.vendor_id as u64, 4);
            lw.byte(b':');
            lw.hex64(d.device_id as u64, 4);
            lw.str(" ");
            lw.str(d.class_name());
            lw.byte(b'\n');
            serial_write_str(core::str::from_utf8(&lw.buf[..lw.pos]).unwrap_or(""));
        }
    }

    // 4. AHCI SATA DMA driver
    let ahci = AhciDisk::init(pci_slice);
    if let Some(ref d) = ahci {
        let mut buf = [0u8; 96];
        let mut w = BufWriter::new(&mut buf);
        w.str("[DRV] AHCI SATA port ");
        w.u32(d.port as u32);
        w.str(" OK: ");
        w.str(d.model_str());
        w.str(" (");
        w.u64((d.total_sectors * 512) / (1024 * 1024));
        w.str(" MiB)\n");
        serial_write_str(core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""));
    } else {
        serial_write_str("[DRV] AHCI SATA: no drive found\n");
    }

    let cfg = OsConfig::parse(info.cfg_str());
    let mut desktop = desktop::Desktop::new(info, cfg, pci_slice, ahci);
    if desktop.has_fat32() {
        serial_write_str("[DRV] FAT32 read/write filesystem mounted on GPT ESP!\n");
    } else if desktop.has_ahci() {
        serial_write_str("[DRV] FAT32 mount failed on AHCI disk\n");
    }

    desktop.tick();
    // Drain any leftover key/mouse bytes from UEFI before enabling IRQs (edge-triggered i8042!)
    mouse::drain_i8042();
    arch::sti();
    serial_write_str("[KERNEL] KrabOS 0.6 Aurora Desktop GUI ready!\n");

    loop {
        arch::cli();
        arch::poll_ps2();
        mouse::poll_vmmouse();
        arch::sti();
        while let Some(ev) = arch::pop_key() {
            desktop.handle_key(ev);
        }
        desktop.tick();
        arch::hlt();
    }
}

fn on_exception(frame: &arch::InterruptFrame) {
    let info = unsafe { &*core::ptr::addr_of!(SAVED_INFO) };
    let name = arch::exception_name(frame.vector);
    serial_write_str("\n[KERNEL PANIC] ");
    serial_write_str(name);
    serial_write_str("\n");

    let mut canvas = Canvas::new(info.fb);
    canvas.clear(0x450A0A);
    canvas.fill_rect(0, 0, canvas.width(), 56, 0x7F1D1D);
    canvas.draw_str(32, 18, ":(  KRABOS KERNEL PANIC", 0xFFFFFF, None, 2, 2);

    let mut buf = [0u8; 96];
    let mut y = 92usize;
    let mut w = BufWriter::new(&mut buf);
    w.str("Exception: ");
    w.str(name);
    canvas.draw_str(32, y, core::str::from_utf8(&w.buf[..w.pos]).unwrap_or(""), 0xFEE2E2, None, 1, 2);
    y += 34;

    let regs: [(&str, u64); 6] = [
        ("VEC ", frame.vector),
        ("ERR ", frame.error_code),
        ("RIP ", frame.rip),
        ("CR2 ", arch::read_cr2()),
        ("RAX ", frame.rax),
        ("RFL ", frame.rflags),
    ];
    for (label, val) in regs {
        let mut rw = BufWriter::new(&mut buf);
        rw.str(label);
        rw.str("0x");
        rw.hex64(val, 16);
        let s = core::str::from_utf8(&rw.buf[..rw.pos]).unwrap_or("");
        canvas.draw_str(32, y, s, 0xFECACA, None, 1, 1);
        serial_write_str("[KERNEL PANIC] ");
        serial_write_str(s);
        serial_write_str("\n");
        y += 18;
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    serial_write_str("\n[KERNEL RUST PANIC] ");
    if let Some(loc) = info.location() {
        serial_write_str(loc.file());
    }
    serial_write_str("\n");
    let fb = unsafe { (*core::ptr::addr_of!(SAVED_INFO)).fb };
    if fb.base != 0 {
        let mut c = Canvas::new(fb);
        c.clear(0x450A0A);
        c.draw_str(32, 48, "KRABOS RUST PANIC", 0xFFFFFF, None, 2, 2);
    }
    arch::halt_forever();
}
