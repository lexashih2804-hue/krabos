#[repr(C)]
#[derive(Clone, Copy)]
pub struct FramebufferInfo {
    pub base: u64,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub is_bgr: u8,
    pub _pad: [u8; 7],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemRegion {
    pub typ: u32,
    pub _pad: u32,
    pub phys_start: u64,
    pub pages: u64,
}

pub const MAX_MEM_REGIONS: usize = 64;
pub const MAX_CFG_BYTES: usize = 512;
pub const BOOT_INFO_MAGIC: u64 = 0x4B52_4142_4F53_3031; // "KRABOS01"

pub const BOOT_MODE_NORMAL: u32 = 0;
pub const BOOT_MODE_VERBOSE: u32 = 1;
pub const BOOT_MODE_SAFE: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BootInfo {
    pub magic: u64,
    pub version: u32,
    pub boot_mode: u32,
    pub fb: FramebufferInfo,
    pub rsdp: u64,
    pub total_ram_bytes: u64,
    pub usable_ram_bytes: u64,
    pub region_count: u32,
    pub cfg_len: u32,
    pub regions: [MemRegion; MAX_MEM_REGIONS],
    pub cfg_bytes: [u8; MAX_CFG_BYTES],
}

impl BootInfo {
    pub const fn empty() -> Self {
        Self {
            magic: BOOT_INFO_MAGIC,
            version: 1,
            boot_mode: BOOT_MODE_NORMAL,
            fb: FramebufferInfo {
                base: 0,
                size: 0,
                width: 0,
                height: 0,
                stride: 0,
                is_bgr: 1,
                _pad: [0; 7],
            },
            rsdp: 0,
            total_ram_bytes: 0,
            usable_ram_bytes: 0,
            region_count: 0,
            cfg_len: 0,
            regions: [MemRegion {
                typ: 0,
                _pad: 0,
                phys_start: 0,
                pages: 0,
            }; MAX_MEM_REGIONS],
            cfg_bytes: [0; MAX_CFG_BYTES],
        }
    }

    pub fn cfg_str(&self) -> &str {
        let len = (self.cfg_len as usize).min(MAX_CFG_BYTES);
        core::str::from_utf8(&self.cfg_bytes[..len]).unwrap_or("")
    }
}
