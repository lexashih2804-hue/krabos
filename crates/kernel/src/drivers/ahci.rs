//! Bare-metal AHCI (SATA) DMA disk driver implementing `common::disk::BlockDevice`.

use common::disk::{BlockDevice, SECTOR_SIZE};
use core::ptr::{read_volatile, write_volatile};

use crate::arch;
use crate::drivers::pci::{self, PciDevice};

const HBA_GHC: usize = 0x04;
const HBA_PI: usize = 0x0C;

const PORT_CLB: usize = 0x00;
const PORT_CLBU: usize = 0x04;
const PORT_FB: usize = 0x08;
const PORT_FBU: usize = 0x0C;
const PORT_IS: usize = 0x10;
const PORT_CMD: usize = 0x18;
const PORT_TFD: usize = 0x20;
const PORT_SIG: usize = 0x24;
const PORT_SSTS: usize = 0x28;
const PORT_SERR: usize = 0x30;
const PORT_CI: usize = 0x38;

const CMD_ST: u32 = 1 << 0;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;

const TFD_BSY: u32 = 1 << 7;
const TFD_DRQ: u32 = 1 << 3;

const SIG_SATA: u32 = 0x0000_0101;
const ATA_CMD_READ_DMA_EXT: u8 = 0x25;
const ATA_CMD_WRITE_DMA_EXT: u8 = 0x35;
const ATA_CMD_IDENTIFY: u8 = 0xEC;

#[repr(C, align(1024))]
struct CmdList([u8; 1024]);

#[repr(C, align(256))]
struct FisArea([u8; 256]);

#[repr(C, align(128))]
struct CmdTable([u8; 256]);

#[repr(C, align(512))]
struct DmaSector([u8; SECTOR_SIZE]);

static mut CMD_LIST: CmdList = CmdList([0; 1024]);
static mut FIS_AREA: FisArea = FisArea([0; 256]);
static mut CMD_TABLE: CmdTable = CmdTable([0; 256]);
static mut DMA_BUF: DmaSector = DmaSector([0; SECTOR_SIZE]);

pub struct AhciDisk {
    pub port: usize,
    pub port_base: usize,
    pub total_sectors: u64,
    pub model: [u8; 40],
    pub model_len: usize,
    pub reads: u32,
    pub writes: u32,
}

impl AhciDisk {
    pub fn model_str(&self) -> &str {
        core::str::from_utf8(&self.model[..self.model_len]).unwrap_or("SATA Disk")
    }

    #[inline]
    unsafe fn reg_r(&self, off: usize) -> u32 {
        read_volatile((self.port_base + off) as *const u32)
    }

    #[inline]
    unsafe fn reg_w(&self, off: usize, val: u32) {
        write_volatile((self.port_base + off) as *mut u32, val);
    }

    pub fn init(devs: &[PciDevice]) -> Option<Self> {
        let ctrl = devs
            .iter()
            .find(|d| d.class_code == 0x01 && d.subclass == 0x06 && d.prog_if == 0x01)?;
        pci::enable_bus_master_mmio(ctrl);

        let abar = (ctrl.bar5 & 0xFFFF_FFF0) as u64;
        if abar == 0 {
            return None;
        }
        unsafe { arch::ensure_high_1gb(abar) };

        // Ensure AHCI mode enabled (GHC.AE)
        let ghc = unsafe { read_volatile((abar as usize + HBA_GHC) as *const u32) };
        unsafe { write_volatile((abar as usize + HBA_GHC) as *mut u32, ghc | (1 << 31)) };

        let pi = unsafe { read_volatile((abar as usize + HBA_PI) as *const u32) };
        let mut found_port = None;
        for p in 0..32usize {
            if (pi & (1 << p)) == 0 {
                continue;
            }
            let pb = abar as usize + 0x100 + p * 0x80;
            let ssts = unsafe { read_volatile((pb + PORT_SSTS) as *const u32) };
            let det = ssts & 0x0F;
            let ipm = (ssts >> 8) & 0x0F;
            let sig = unsafe { read_volatile((pb + PORT_SIG) as *const u32) };
            if det == 3 && ipm == 1 && sig == SIG_SATA {
                found_port = Some((p, pb));
                break;
            }
        }
        let (port, port_base) = found_port?;

        let mut disk = Self {
            port,
            port_base,
            total_sectors: 0,
            model: [0; 40],
            model_len: 0,
            reads: 0,
            writes: 0,
        };

        unsafe {
            // Stop command engine cleanly
            let mut cmd = disk.reg_r(PORT_CMD);
            cmd &= !CMD_ST;
            disk.reg_w(PORT_CMD, cmd);
            for _ in 0..500_000 {
                if (disk.reg_r(PORT_CMD) & CMD_CR) == 0 {
                    break;
                }
            }
            cmd = disk.reg_r(PORT_CMD) & !CMD_FRE;
            disk.reg_w(PORT_CMD, cmd);
            for _ in 0..500_000 {
                if (disk.reg_r(PORT_CMD) & CMD_FR) == 0 {
                    break;
                }
            }

            // Rebase command list and FIS receive buffer
            let clb = core::ptr::addr_of_mut!(CMD_LIST) as *mut u8;
            let fb = core::ptr::addr_of_mut!(FIS_AREA) as *mut u8;
            core::ptr::write_bytes(clb, 0, 1024);
            core::ptr::write_bytes(fb, 0, 256);
            disk.reg_w(PORT_CLB, clb as u64 as u32);
            disk.reg_w(PORT_CLBU, ((clb as u64) >> 32) as u32);
            disk.reg_w(PORT_FB, fb as u64 as u32);
            disk.reg_w(PORT_FBU, ((fb as u64) >> 32) as u32);
            disk.reg_w(PORT_SERR, 0xFFFF_FFFF);
            disk.reg_w(PORT_IS, 0xFFFF_FFFF);

            // Start command engine
            for _ in 0..500_000 {
                if (disk.reg_r(PORT_CMD) & CMD_CR) == 0 {
                    break;
                }
            }
            cmd = disk.reg_r(PORT_CMD) | CMD_FRE;
            disk.reg_w(PORT_CMD, cmd);
            cmd |= CMD_ST;
            disk.reg_w(PORT_CMD, cmd);
        }

        // Send IDENTIFY DEVICE (0xEC) to learn real model & exact sector count
        let mut id = [0u8; SECTOR_SIZE];
        if disk.issue_cmd(ATA_CMD_IDENTIFY, 0, false, &mut id).is_ok() {
            let lba48 = u64::from_le_bytes([
                id[200], id[201], id[202], id[203], id[204], id[205], id[206], id[207],
            ]);
            let lba28 = u32::from_le_bytes([id[120], id[121], id[122], id[123]]) as u64;
            disk.total_sectors = if lba48 > 0 { lba48 } else { lba28 };
            // Words 27..46 (bytes 54..94) hold ASCII model with byte pairs swapped
            for i in 0..20 {
                disk.model[i * 2] = id[54 + i * 2 + 1];
                disk.model[i * 2 + 1] = id[54 + i * 2];
            }
            let mut mlen = 40;
            while mlen > 0 && (disk.model[mlen - 1] == b' ' || disk.model[mlen - 1] == 0) {
                mlen -= 1;
            }
            disk.model_len = mlen;
        }
        if disk.total_sectors == 0 {
            return None;
        }
        Some(disk)
    }

    fn issue_cmd(&mut self, ata_cmd: u8, lba: u64, is_write: bool, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str> {
        unsafe {
            // Wait until drive is not busy
            for _ in 0..1_000_000 {
                if (self.reg_r(PORT_TFD) & (TFD_BSY | TFD_DRQ)) == 0 {
                    break;
                }
            }
            self.reg_w(PORT_IS, 0xFFFF_FFFF);

            let dma_ptr = core::ptr::addr_of_mut!(DMA_BUF) as *mut u8;
            if is_write {
                core::ptr::copy_nonoverlapping(buf.as_ptr(), dma_ptr, SECTOR_SIZE);
            } else {
                core::ptr::write_bytes(dma_ptr, 0, SECTOR_SIZE);
            }

            let cl_ptr = core::ptr::addr_of_mut!(CMD_LIST) as *mut u8;
            let ct_ptr = core::ptr::addr_of_mut!(CMD_TABLE) as *mut u8;
            let ct_addr = ct_ptr as u64;
            let dma_addr = dma_ptr as u64;

            // Setup Command Header 0 (32 bytes)
            let cl = core::slice::from_raw_parts_mut(cl_ptr, 32);
            cl.fill(0);
            // CFL = 5 DWORDs (20 bytes H2D FIS), W bit = bit 6 if write
            let flags: u16 = 5 | if is_write { 1 << 6 } else { 0 };
            cl[0..2].copy_from_slice(&flags.to_le_bytes());
            cl[2..4].copy_from_slice(&1u16.to_le_bytes()); // PRDTL = 1
            cl[8..12].copy_from_slice(&(ct_addr as u32).to_le_bytes());
            cl[12..16].copy_from_slice(&((ct_addr >> 32) as u32).to_le_bytes());

            // Setup Command Table (H2D Register FIS + 1 PRDT entry)
            let ct = core::slice::from_raw_parts_mut(ct_ptr, 256);
            ct.fill(0);
            ct[0] = 0x27; // FIS_TYPE_REG_H2D
            ct[1] = 0x80; // Command flag
            ct[2] = ata_cmd;
            ct[4] = (lba & 0xFF) as u8;
            ct[5] = ((lba >> 8) & 0xFF) as u8;
            ct[6] = ((lba >> 16) & 0xFF) as u8;
            ct[7] = if ata_cmd == ATA_CMD_IDENTIFY { 0 } else { 0x40 }; // LBA mode
            ct[8] = ((lba >> 24) & 0xFF) as u8;
            ct[9] = ((lba >> 32) & 0xFF) as u8;
            ct[10] = ((lba >> 40) & 0xFF) as u8;
            ct[12] = 1; // sector count = 1

            // PRDT entry at offset 0x80 (128)
            ct[128..132].copy_from_slice(&(dma_addr as u32).to_le_bytes());
            ct[132..136].copy_from_slice(&((dma_addr >> 32) as u32).to_le_bytes());
            // DBC = byte_count - 1 (511)
            ct[140..144].copy_from_slice(&(511u32).to_le_bytes());

            // Ensure writes to DMA descriptors are visible before ringing doorbell
            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            self.reg_w(PORT_CI, 1);

            for _ in 0..2_000_000 {
                let ci = self.reg_r(PORT_CI);
                let is = self.reg_r(PORT_IS);
                if (is & (1 << 30)) != 0 {
                    return Err("AHCI task file disk error");
                }
                if (ci & 1) == 0 {
                    if !is_write {
                        core::ptr::copy_nonoverlapping(dma_ptr, buf.as_mut_ptr(), SECTOR_SIZE);
                    }
                    return Ok(());
                }
            }
            Err("AHCI command timeout")
        }
    }
}

impl BlockDevice for AhciDisk {
    fn total_sectors(&self) -> u64 {
        self.total_sectors
    }

    fn read_sector(&mut self, lba: u64, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str> {
        self.issue_cmd(ATA_CMD_READ_DMA_EXT, lba, false, buf)?;
        self.reads = self.reads.wrapping_add(1);
        Ok(())
    }

    fn write_sector(&mut self, lba: u64, buf: &[u8; SECTOR_SIZE]) -> Result<(), &'static str> {
        let mut tmp = *buf;
        self.issue_cmd(ATA_CMD_WRITE_DMA_EXT, lba, true, &mut tmp)?;
        self.writes = self.writes.wrapping_add(1);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        Ok(())
    }
}
