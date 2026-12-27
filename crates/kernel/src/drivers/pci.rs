//! PCI Configuration Space scanner (Mechanism #1: ports 0xCF8 / 0xCFC).

use crate::arch;
use core::arch::asm;

const PCI_ADDR: u16 = 0xCF8;
const PCI_DATA: u16 = 0xCFC;

#[derive(Clone, Copy)]
pub struct PciDevice {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_code: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub bar5: u32,
}

impl PciDevice {
    pub const fn empty() -> Self {
        Self {
            bus: 0,
            dev: 0,
            func: 0,
            vendor_id: 0xFFFF,
            device_id: 0xFFFF,
            class_code: 0,
            subclass: 0,
            prog_if: 0,
            bar5: 0,
        }
    }

    pub fn class_name(&self) -> &'static str {
        match (self.class_code, self.subclass, self.prog_if) {
            (0x01, 0x06, 0x01) => "SATA AHCI",
            (0x01, 0x08, _) => "NVMe Storage",
            (0x01, 0x01, _) => "IDE Storage",
            (0x01, _, _) => "Mass Storage",
            (0x02, 0x00, _) => "Ethernet NIC",
            (0x02, _, _) => "Network",
            (0x03, 0x00, _) => "VGA/SVGA GPU",
            (0x03, _, _) => "Display",
            (0x04, 0x01, _) | (0x04, 0x03, _) => "Audio",
            (0x06, 0x00, _) => "Host Bridge",
            (0x06, 0x01, _) => "ISA Bridge",
            (0x06, 0x04, _) => "PCI Bridge",
            (0x06, _, _) => "Bridge",
            (0x0C, 0x03, 0x30) => "USB xHCI",
            (0x0C, 0x03, 0x20) => "USB EHCI",
            (0x0C, 0x03, _) => "USB Ctrl",
            (0x0C, 0x05, _) => "SMBus",
            _ => "PCI Device",
        }
    }
}

#[inline]
unsafe fn outl(port: u16, val: u32) {
    asm!("out dx, eax", in("dx") port, in("eax") val, options(nomem, nostack, preserves_flags));
}

#[inline]
unsafe fn inl(port: u16) -> u32 {
    let val: u32;
    asm!("in eax, dx", in("dx") port, out("eax") val, options(nomem, nostack, preserves_flags));
    val
}

pub fn read_u32(bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
    let addr: u32 = 0x8000_0000
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC);
    unsafe {
        outl(PCI_ADDR, addr);
        inl(PCI_DATA)
    }
}

pub fn write_u32(bus: u8, dev: u8, func: u8, offset: u8, val: u32) {
    let addr: u32 = 0x8000_0000
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC);
    unsafe {
        outl(PCI_ADDR, addr);
        outl(PCI_DATA, val);
    }
}

/// Enable Memory Space (bit 1) and Bus Mastering DMA (bit 2) on a PCI device.
pub fn enable_bus_master_mmio(dev: &PciDevice) {
    let cmd = read_u32(dev.bus, dev.dev, dev.func, 0x04);
    write_u32(dev.bus, dev.dev, dev.func, 0x04, cmd | 0x06);
}

pub fn scan(out: &mut [PciDevice; 32]) -> usize {
    let mut count = 0usize;
    for bus in 0u16..=31 {
        for dev in 0u8..32 {
            let id0 = read_u32(bus as u8, dev, 0, 0x00);
            if (id0 & 0xFFFF) == 0xFFFF {
                continue;
            }
            let hdr_type = ((read_u32(bus as u8, dev, 0, 0x0C) >> 16) & 0xFF) as u8;
            let max_func = if (hdr_type & 0x80) != 0 { 8 } else { 1 };
            for func in 0..max_func {
                let id = read_u32(bus as u8, dev, func, 0x00);
                let vendor = (id & 0xFFFF) as u16;
                if vendor == 0xFFFF {
                    continue;
                }
                let device = (id >> 16) as u16;
                let class_reg = read_u32(bus as u8, dev, func, 0x08);
                let prog_if = ((class_reg >> 8) & 0xFF) as u8;
                let subclass = ((class_reg >> 16) & 0xFF) as u8;
                let class_code = ((class_reg >> 24) & 0xFF) as u8;
                let bar5 = read_u32(bus as u8, dev, func, 0x24);

                if count < out.len() {
                    out[count] = PciDevice {
                        bus: bus as u8,
                        dev,
                        func,
                        vendor_id: vendor,
                        device_id: device,
                        class_code,
                        subclass,
                        prog_if,
                        bar5,
                    };
                    count += 1;
                }
            }
        }
    }
    let _ = arch::io_wait;
    count
}
