//! Real GPT partition table + FAT32 formatter & verifier.
//! Supports both single-ESP layout and Split layout (EFI System Partition + KRAB_DATA FAT32).

use crate::config::OsConfig;

pub const SECTOR_SIZE: usize = 512;
pub const ESP_START_LBA: u64 = 2048; // 1 MiB alignment
pub const MAX_ESP_SECTORS: u64 = 262_144; // 128 MiB cap
pub const RESERVED_SECTORS: u32 = 32;
pub const NUM_FATS: u32 = 2;

/// EFI System Partition Type GUID: C12A7328-F81F-11D2-BA4B-00A0C93EC93B
pub const ESP_TYPE_GUID: [u8; 16] = [
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
];

/// Microsoft Basic Data Partition Type GUID: EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
pub const BASIC_DATA_TYPE_GUID: [u8; 16] = [
    0xA2, 0xA0, 0xD0, 0xEB, 0xE5, 0xB9, 0x33, 0x44, 0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7,
];

pub const DISK_GUID: [u8; 16] = [
    0x4B, 0x52, 0x41, 0x42, 0x4F, 0x53, 0x03, 0x40, 0x9A, 0x11, 0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x01,
];

pub const ESP_PART_GUID: [u8; 16] = [
    0x4B, 0x52, 0x41, 0x42, 0x45, 0x53, 0x50, 0x40, 0x9A, 0x11, 0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x02,
];

pub const DATA_PART_GUID: [u8; 16] = [
    0x4B, 0x52, 0x41, 0x42, 0x44, 0x41, 0x54, 0x40, 0x9A, 0x11, 0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x03,
];

pub trait BlockDevice {
    fn total_sectors(&self) -> u64;
    fn read_sector(&mut self, lba: u64, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str>;
    fn write_sector(&mut self, lba: u64, buf: &[u8; SECTOR_SIZE]) -> Result<(), &'static str>;
    fn flush(&mut self) -> Result<(), &'static str>;
}

pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0xFFFF_FFFF, data) ^ 0xFFFF_FFFF
}

pub fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

#[derive(Clone, Copy)]
pub struct Fat32Layout {
    pub esp_start: u64,
    pub esp_sectors: u64,
    pub sectors_per_cluster: u32,
    pub fat_sectors: u32,
    pub data_start_rel: u32,
    pub total_clusters: u32,
}

impl Fat32Layout {
    pub fn compute_region(start_lba: u64, part_sectors: u64) -> Result<Self, &'static str> {
        if part_sectors < 81_920 {
            return Err("Partition too small for FAT32 (need >= 40 MiB)");
        }
        let spc: u32 = if part_sectors < 262_144 {
            1
        } else if part_sectors < 524_288 {
            2
        } else if part_sectors < 1_048_576 {
            4
        } else {
            8
        };

        let mut fat_sectors = 1024u32;
        let mut total_clusters;
        loop {
            let overhead = RESERVED_SECTORS + NUM_FATS * fat_sectors;
            if overhead as u64 >= part_sectors {
                return Err("FAT32 geometry invalid");
            }
            let data_sectors = (part_sectors as u32) - overhead;
            total_clusters = data_sectors / spc;
            let needed = (total_clusters + 2).div_ceil(128);
            if needed <= fat_sectors && fat_sectors - needed <= 8 {
                break;
            }
            fat_sectors = needed;
        }
        if total_clusters < 65_525 {
            return Err("Partition has fewer than 65525 clusters (not valid FAT32)");
        }
        Ok(Self {
            esp_start: start_lba,
            esp_sectors: part_sectors,
            sectors_per_cluster: spc,
            fat_sectors,
            data_start_rel: RESERVED_SECTORS + NUM_FATS * fat_sectors,
            total_clusters,
        })
    }

    pub fn compute(total_disk_sectors: u64) -> Result<Self, &'static str> {
        if total_disk_sectors < ESP_START_LBA + 81_920 + 34 {
            return Err("Disk too small (need >= 42 MiB for GPT + FAT32 ESP)");
        }
        let last_usable = total_disk_sectors - 34;
        let max_esp = last_usable - ESP_START_LBA + 1;
        Self::compute_region(ESP_START_LBA, max_esp.min(MAX_ESP_SECTORS))
    }

    #[inline]
    pub fn cluster_lba(&self, cluster: u32) -> u64 {
        self.esp_start + self.data_start_rel as u64 + ((cluster - 2) as u64) * (self.sectors_per_cluster as u64)
    }

    #[inline]
    pub fn fat_lba(&self, fat_index: u32) -> u64 {
        self.esp_start + RESERVED_SECTORS as u64 + (fat_index * self.fat_sectors) as u64
    }
}

pub struct InstallPlan {
    pub esp_mb: u32,
    pub data_mb: u32,
    pub full_verify: bool,
}

pub struct InstallPayload<'a> {
    pub bootloader_efi: &'a [u8],
    pub kernel_bin: &'a [u8],
    pub config: &'a OsConfig,
    pub readme: &'a [u8],
    pub plan: InstallPlan,
}

pub struct InstallStats {
    pub esp_mb: u32,
    pub data_mb: u32,
    pub clusters: u32,
    pub bootloader_bytes: usize,
    pub kernel_bytes: usize,
    pub cfg_bytes: usize,
    pub gpt_crc32: u32,
    pub partition_count: u32,
}

fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

fn write_gpt_entry(
    dst: &mut [u8],
    off: usize,
    type_guid: &[u8; 16],
    part_guid: &[u8; 16],
    start: u64,
    end: u64,
    name: &str,
) {
    dst[off..off + 16].copy_from_slice(type_guid);
    dst[off + 16..off + 32].copy_from_slice(part_guid);
    put_u64(dst, off + 32, start);
    put_u64(dst, off + 40, end);
    put_u64(dst, off + 48, 0);
    for (i, ch) in name.bytes().enumerate() {
        put_u16(dst, off + 56 + i * 2, ch as u16);
    }
}

fn write_dir_entry(buf: &mut [u8], slot: usize, name83: &[u8; 11], attr: u8, cluster: u32, size: u32) {
    let off = slot * 32;
    buf[off..off + 11].copy_from_slice(name83);
    buf[off + 11] = attr;
    put_u16(buf, off + 20, (cluster >> 16) as u16);
    put_u16(buf, off + 26, (cluster & 0xFFFF) as u16);
    put_u32(buf, off + 28, size);
}

fn write_cluster_data(
    dev: &mut impl BlockDevice,
    layout: &Fat32Layout,
    start_cluster: u32,
    data: &[u8],
) -> Result<u32, &'static str> {
    let cluster_bytes = (layout.sectors_per_cluster as usize) * SECTOR_SIZE;
    let num_clusters = if data.is_empty() {
        1
    } else {
        data.len().div_ceil(cluster_bytes)
    } as u32;
    let mut sector_buf = [0u8; SECTOR_SIZE];
    let mut offset = 0usize;
    for c in 0..num_clusters {
        let lba_base = layout.cluster_lba(start_cluster + c);
        for s in 0..layout.sectors_per_cluster {
            sector_buf.fill(0);
            if offset < data.len() {
                let take = (data.len() - offset).min(SECTOR_SIZE);
                sector_buf[..take].copy_from_slice(&data[offset..offset + take]);
                offset += take;
            }
            dev.write_sector(lba_base + s as u64, &sector_buf)?;
        }
    }
    Ok(num_clusters)
}

fn write_fat32_headers(
    dev: &mut impl BlockDevice,
    layout: &Fat32Layout,
    label: &[u8; 11],
    serial: u32,
    used_clusters: u32,
    next_free: u32,
) -> Result<(), &'static str> {
    let mut bpb = [0u8; SECTOR_SIZE];
    bpb[0] = 0xEB;
    bpb[1] = 0x58;
    bpb[2] = 0x90;
    bpb[3..11].copy_from_slice(b"KRABOS03");
    put_u16(&mut bpb, 11, SECTOR_SIZE as u16);
    bpb[13] = layout.sectors_per_cluster as u8;
    put_u16(&mut bpb, 14, RESERVED_SECTORS as u16);
    bpb[16] = NUM_FATS as u8;
    bpb[21] = 0xF8;
    put_u16(&mut bpb, 24, 63);
    put_u16(&mut bpb, 26, 255);
    put_u32(&mut bpb, 28, layout.esp_start as u32);
    put_u32(&mut bpb, 32, layout.esp_sectors as u32);
    put_u32(&mut bpb, 36, layout.fat_sectors);
    put_u32(&mut bpb, 44, 2); // root cluster
    put_u16(&mut bpb, 48, 1); // FSInfo
    put_u16(&mut bpb, 50, 6); // Backup boot
    bpb[64] = 0x80;
    bpb[66] = 0x29;
    put_u32(&mut bpb, 67, serial);
    bpb[71..82].copy_from_slice(label);
    bpb[82..90].copy_from_slice(b"FAT32   ");
    bpb[510] = 0x55;
    bpb[511] = 0xAA;
    dev.write_sector(layout.esp_start, &bpb)?;
    dev.write_sector(layout.esp_start + 6, &bpb)?;

    let mut fsinfo = [0u8; SECTOR_SIZE];
    put_u32(&mut fsinfo, 0, 0x4161_5252);
    put_u32(&mut fsinfo, 484, 0x6141_7272);
    put_u32(&mut fsinfo, 488, layout.total_clusters.saturating_sub(used_clusters));
    put_u32(&mut fsinfo, 492, next_free);
    put_u32(&mut fsinfo, 508, 0xAA55_0000);
    dev.write_sector(layout.esp_start + 1, &fsinfo)?;
    dev.write_sector(layout.esp_start + 7, &fsinfo)?;
    Ok(())
}

fn set_fat_entry(
    dev: &mut impl BlockDevice,
    layout: &Fat32Layout,
    fat_cache: &mut [u8; SECTOR_SIZE],
    cached_sec: &mut Option<u32>,
    cluster: u32,
    value: u32,
) -> Result<(), &'static str> {
    let sec_idx = cluster / 128;
    let entry_off = (cluster % 128) as usize * 4;
    if *cached_sec != Some(sec_idx) {
        if let Some(prev) = *cached_sec {
            dev.write_sector(layout.fat_lba(0) + prev as u64, fat_cache)?;
            dev.write_sector(layout.fat_lba(1) + prev as u64, fat_cache)?;
        }
        dev.read_sector(layout.fat_lba(0) + sec_idx as u64, fat_cache)?;
        *cached_sec = Some(sec_idx);
    }
    put_u32(fat_cache, entry_off, value & 0x0FFF_FFFF);
    Ok(())
}

fn flush_fat_cache(
    dev: &mut impl BlockDevice,
    layout: &Fat32Layout,
    fat_cache: &mut [u8; SECTOR_SIZE],
    cached_sec: &mut Option<u32>,
) -> Result<(), &'static str> {
    if let Some(prev) = cached_sec.take() {
        dev.write_sector(layout.fat_lba(0) + prev as u64, fat_cache)?;
        dev.write_sector(layout.fat_lba(1) + prev as u64, fat_cache)?;
    }
    Ok(())
}

fn link_chain(
    dev: &mut impl BlockDevice,
    layout: &Fat32Layout,
    fat_cache: &mut [u8; SECTOR_SIZE],
    cached_sec: &mut Option<u32>,
    start: u32,
    count: u32,
) -> Result<(), &'static str> {
    for i in 0..count {
        let cur = start + i;
        let next = if i + 1 < count { cur + 1 } else { 0x0FFF_FFFF };
        set_fat_entry(dev, layout, fat_cache, cached_sec, cur, next)?;
    }
    Ok(())
}

pub fn install_krabos(
    dev: &mut impl BlockDevice,
    payload: &InstallPayload<'_>,
    mut progress: impl FnMut(usize, &'static str),
) -> Result<InstallStats, &'static str> {
    let total_sectors = dev.total_sectors();
    if total_sectors < ESP_START_LBA + 81_920 + 34 {
        return Err("Disk too small (need >= 42 MiB)");
    }
    let last_lba = total_sectors - 1;
    let first_usable = 34u64;
    let last_usable = total_sectors - 34;
    let max_usable_sectors = last_usable - ESP_START_LBA + 1;

    let req_esp_sec = (payload.plan.esp_mb as u64).max(44) * 2048;
    let esp_sectors = req_esp_sec.min(max_usable_sectors).min(MAX_ESP_SECTORS);
    let esp_layout = Fat32Layout::compute_region(ESP_START_LBA, esp_sectors)?;
    let esp_last_lba = esp_layout.esp_start + esp_layout.esp_sectors - 1;

    // Optional 2nd GPT partition: KRAB_DATA (FAT32 Basic Data Partition)
    let data_start_lba = (esp_last_lba + 1).div_ceil(2048) * 2048;
    let avail_data_sec = last_usable.saturating_sub(data_start_lba.saturating_sub(1));
    let req_data_sec = (payload.plan.data_mb as u64) * 2048;
    let data_sectors = if payload.plan.data_mb >= 44 && avail_data_sec >= 81_920 {
        req_data_sec.min(avail_data_sec).min(262_144)
    } else {
        0
    };
    let data_layout = if data_sectors >= 81_920 {
        Some(Fat32Layout::compute_region(data_start_lba, data_sectors)?)
    } else {
        None
    };

    progress(5, "Writing Protective MBR and GPT tables...");

    // 1. Protective MBR (LBA 0)
    let mut mbr = [0u8; SECTOR_SIZE];
    let p_off = 446;
    mbr[p_off + 2] = 0x02;
    mbr[p_off + 4] = 0xEE;
    mbr[p_off + 5] = 0xFF;
    mbr[p_off + 6] = 0xFF;
    mbr[p_off + 7] = 0xFF;
    put_u32(&mut mbr, p_off + 8, 1);
    put_u32(&mut mbr, p_off + 12, last_lba.min(0xFFFF_FFFF) as u32);
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    dev.write_sector(0, &mbr)?;

    // 2. Partition Entry Array (ESP + optional KRAB_DATA)
    let mut part_sec0 = [0u8; SECTOR_SIZE];
    write_gpt_entry(
        &mut part_sec0,
        0,
        &ESP_TYPE_GUID,
        &ESP_PART_GUID,
        esp_layout.esp_start,
        esp_last_lba,
        "KRABOS ESP",
    );
    let mut partition_count = 1u32;
    if let Some(dl) = data_layout {
        write_gpt_entry(
            &mut part_sec0,
            128,
            &BASIC_DATA_TYPE_GUID,
            &DATA_PART_GUID,
            dl.esp_start,
            dl.esp_start + dl.esp_sectors - 1,
            "KRAB DATA",
        );
        partition_count = 2;
    }

    let zero_sec = [0u8; SECTOR_SIZE];
    let mut arr_crc = 0xFFFF_FFFFu32;
    arr_crc = crc32_update(arr_crc, &part_sec0);
    dev.write_sector(2, &part_sec0)?;
    dev.write_sector(total_sectors - 33, &part_sec0)?;
    for s in 1..32u64 {
        arr_crc = crc32_update(arr_crc, &zero_sec);
        dev.write_sector(2 + s, &zero_sec)?;
        dev.write_sector(total_sectors - 33 + s, &zero_sec)?;
    }
    arr_crc ^= 0xFFFF_FFFF;

    // 3. Primary & Backup GPT Headers
    let mut gpt_hdr = [0u8; SECTOR_SIZE];
    gpt_hdr[0..8].copy_from_slice(b"EFI PART");
    put_u32(&mut gpt_hdr, 8, 0x0001_0000);
    put_u32(&mut gpt_hdr, 12, 92);
    put_u64(&mut gpt_hdr, 24, 1);
    put_u64(&mut gpt_hdr, 32, last_lba);
    put_u64(&mut gpt_hdr, 40, first_usable);
    put_u64(&mut gpt_hdr, 48, last_usable);
    gpt_hdr[56..72].copy_from_slice(&DISK_GUID);
    put_u64(&mut gpt_hdr, 72, 2);
    put_u32(&mut gpt_hdr, 80, 128);
    put_u32(&mut gpt_hdr, 84, 128);
    put_u32(&mut gpt_hdr, 88, arr_crc);
    let primary_crc = crc32(&gpt_hdr[..92]);
    put_u32(&mut gpt_hdr, 16, primary_crc);
    dev.write_sector(1, &gpt_hdr)?;

    put_u32(&mut gpt_hdr, 16, 0);
    put_u64(&mut gpt_hdr, 24, last_lba);
    put_u64(&mut gpt_hdr, 32, 1);
    put_u64(&mut gpt_hdr, 72, total_sectors - 33);
    let backup_crc = crc32(&gpt_hdr[..92]);
    put_u32(&mut gpt_hdr, 16, backup_crc);
    dev.write_sector(last_lba, &gpt_hdr)?;

    // 4. Format ESP FAT32 tables
    progress(18, "Formatting FAT32 EFI System Partition...");
    for s in 0..RESERVED_SECTORS {
        dev.write_sector(esp_layout.esp_start + s as u64, &zero_sec)?;
    }
    let esp_fat_secs = esp_layout.fat_sectors * NUM_FATS;
    for s in 0..esp_fat_secs {
        dev.write_sector(esp_layout.esp_start + RESERVED_SECTORS as u64 + s as u64, &zero_sec)?;
        if s % 256 == 0 {
            let p = 18 + (s as usize * 18) / (esp_fat_secs as usize).max(1);
            progress(p, "Formatting FAT32 ESP tables...");
        }
    }

    // 5. Write bootloader, kernel, config & readme
    progress(42, "Installing KrabOS UEFI bootloader...");
    let mut cfg_buf = [0u8; 512];
    let mut final_cfg = *payload.config;
    let esp_mb = ((esp_layout.esp_sectors * SECTOR_SIZE as u64) / (1024 * 1024)) as u32;
    let data_mb = data_layout
        .map(|dl| ((dl.esp_sectors * SECTOR_SIZE as u64) / (1024 * 1024)) as u32)
        .unwrap_or(0);
    final_cfg.esp_mb = esp_mb;
    final_cfg.data_part_mb = data_mb;
    let cfg_len = final_cfg.serialize(&mut cfg_buf);

    let mut next_cluster = 6u32;
    let boot_cluster = next_cluster;
    let boot_clusters = write_cluster_data(dev, &esp_layout, boot_cluster, payload.bootloader_efi)?;
    next_cluster += boot_clusters;

    progress(58, "Installing KrabOS 0.3 Aurora kernel...");
    let kernel_cluster = next_cluster;
    let kernel_clusters = write_cluster_data(dev, &esp_layout, kernel_cluster, payload.kernel_bin)?;
    next_cluster += kernel_clusters;

    let cfg_cluster = next_cluster;
    let cfg_clusters = write_cluster_data(dev, &esp_layout, cfg_cluster, &cfg_buf[..cfg_len])?;
    next_cluster += cfg_clusters;

    let readme_cluster = next_cluster;
    let readme_clusters = write_cluster_data(dev, &esp_layout, readme_cluster, payload.readme)?;
    next_cluster += readme_clusters;

    let mut demo_buf = [0u8; 512];
    let demo_len = crate::kbg::KbgGame::demo_platformer().serialize(&mut demo_buf)?;
    let demo_cluster = next_cluster;
    let demo_clusters = write_cluster_data(dev, &esp_layout, demo_cluster, &demo_buf[..demo_len])?;
    next_cluster += demo_clusters;

    let mut vg_buf = [0u8; 512];
    let vg_len = crate::kbg::KbgGame::voltgrid_level().serialize(&mut vg_buf)?;
    let vg_cluster = next_cluster;
    let vg_clusters = write_cluster_data(dev, &esp_layout, vg_cluster, &vg_buf[..vg_len])?;
    next_cluster += vg_clusters;

    let mut dir = [0u8; SECTOR_SIZE];
    dir.fill(0);
    write_dir_entry(&mut dir, 0, b"KRABOS_ESP ", 0x08, 0, 0);
    write_dir_entry(&mut dir, 1, b"EFI        ", 0x10, 3, 0);
    write_dir_entry(&mut dir, 2, b"OS         ", 0x10, 5, 0);
    write_dir_entry(&mut dir, 3, b"README  TXT", 0x20, readme_cluster, payload.readme.len() as u32);
    write_cluster_data(dev, &esp_layout, 2, &dir)?;

    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 3, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 0, 0);
    write_dir_entry(&mut dir, 2, b"BOOT       ", 0x10, 4, 0);
    write_cluster_data(dev, &esp_layout, 3, &dir)?;

    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 4, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 3, 0);
    write_dir_entry(&mut dir, 2, b"BOOTX64 EFI", 0x20, boot_cluster, payload.bootloader_efi.len() as u32);
    write_cluster_data(dev, &esp_layout, 4, &dir)?;

    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 5, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 0, 0);
    write_dir_entry(&mut dir, 2, b"KERNEL  BIN", 0x20, kernel_cluster, payload.kernel_bin.len() as u32);
    write_dir_entry(&mut dir, 3, b"OS      CFG", 0x20, cfg_cluster, cfg_len as u32);
    write_dir_entry(&mut dir, 4, b"DEMO    KBG", 0x20, demo_cluster, demo_len as u32);
    write_dir_entry(&mut dir, 5, b"VOLTGRIDKBG", 0x20, vg_cluster, vg_len as u32);
    write_cluster_data(dev, &esp_layout, 5, &dir)?;

    let mut fat_cache = [0u8; SECTOR_SIZE];
    let mut cached_sec: Option<u32> = None;
    set_fat_entry(dev, &esp_layout, &mut fat_cache, &mut cached_sec, 0, 0x0FFF_FFF8)?;
    set_fat_entry(dev, &esp_layout, &mut fat_cache, &mut cached_sec, 1, 0x0FFF_FFFF)?;
    for c in 2..=5u32 {
        link_chain(dev, &esp_layout, &mut fat_cache, &mut cached_sec, c, 1)?;
    }
    link_chain(dev, &esp_layout, &mut fat_cache, &mut cached_sec, boot_cluster, boot_clusters)?;
    link_chain(dev, &esp_layout, &mut fat_cache, &mut cached_sec, kernel_cluster, kernel_clusters)?;
    link_chain(dev, &esp_layout, &mut fat_cache, &mut cached_sec, cfg_cluster, cfg_clusters)?;
    link_chain(dev, &esp_layout, &mut fat_cache, &mut cached_sec, readme_cluster, readme_clusters)?;
    link_chain(dev, &esp_layout, &mut fat_cache, &mut cached_sec, demo_cluster, demo_clusters)?;
    link_chain(dev, &esp_layout, &mut fat_cache, &mut cached_sec, vg_cluster, vg_clusters)?;
    flush_fat_cache(dev, &esp_layout, &mut fat_cache, &mut cached_sec)?;
    write_fat32_headers(dev, &esp_layout, b"KRABOS_ESP ", 0x4B52_4142, next_cluster - 2, next_cluster)?;

    // 6. Optional 2nd FAT32 partition: KRAB_DATA
    if let Some(dl) = data_layout {
        progress(74, "Formatting KRAB_DATA partition (FAT32)...");
        for s in 0..RESERVED_SECTORS {
            dev.write_sector(dl.esp_start + s as u64, &zero_sec)?;
        }
        for s in 0..(dl.fat_sectors * NUM_FATS) {
            dev.write_sector(dl.esp_start + RESERVED_SECTORS as u64 + s as u64, &zero_sec)?;
        }
        let welcome = b"KrabOS 0.3 User Data Partition (FAT32)\r\n";
        let wc = write_cluster_data(dev, &dl, 3, welcome)?;
        dir.fill(0);
        write_dir_entry(&mut dir, 0, b"KRAB_DATA  ", 0x08, 0, 0);
        write_dir_entry(&mut dir, 1, b"WELCOME TXT", 0x20, 3, welcome.len() as u32);
        write_cluster_data(dev, &dl, 2, &dir)?;

        cached_sec = None;
        set_fat_entry(dev, &dl, &mut fat_cache, &mut cached_sec, 0, 0x0FFF_FFF8)?;
        set_fat_entry(dev, &dl, &mut fat_cache, &mut cached_sec, 1, 0x0FFF_FFFF)?;
        link_chain(dev, &dl, &mut fat_cache, &mut cached_sec, 2, 1)?;
        link_chain(dev, &dl, &mut fat_cache, &mut cached_sec, 3, wc)?;
        flush_fat_cache(dev, &dl, &mut fat_cache, &mut cached_sec)?;
        write_fat32_headers(dev, &dl, b"KRAB_DATA  ", 0x4B52_4441, 1 + wc, 3 + wc)?;
    }

    dev.flush()?;

    // 7. Read-back verification
    progress(92, "Verifying GPT headers, CRC32, and kernel...");
    let mut verify = [0u8; SECTOR_SIZE];
    dev.read_sector(0, &mut verify)?;
    if verify[510] != 0x55 || verify[511] != 0xAA || verify[446 + 4] != 0xEE {
        return Err("Verify failed: Protective MBR invalid");
    }
    dev.read_sector(1, &mut verify)?;
    if &verify[0..8] != b"EFI PART" {
        return Err("Verify failed: GPT header missing");
    }
    let stored_crc = u32::from_le_bytes([verify[16], verify[17], verify[18], verify[19]]);
    put_u32(&mut verify, 16, 0);
    if crc32(&verify[..92]) != stored_crc {
        return Err("Verify failed: GPT header CRC32 mismatch");
    }
    dev.read_sector(esp_layout.esp_start, &mut verify)?;
    if verify[510] != 0x55 || verify[511] != 0xAA || &verify[82..90] != b"FAT32   " {
        return Err("Verify failed: FAT32 ESP invalid");
    }
    if let Some(dl) = data_layout {
        dev.read_sector(dl.esp_start, &mut verify)?;
        if verify[510] != 0x55 || verify[511] != 0xAA || &verify[82..90] != b"FAT32   " {
            return Err("Verify failed: FAT32 DATA partition invalid");
        }
    }
    if payload.plan.full_verify {
        dev.read_sector(esp_layout.cluster_lba(kernel_cluster), &mut verify)?;
        let check_len = payload.kernel_bin.len().min(32);
        if verify[..check_len] != payload.kernel_bin[..check_len] {
            return Err("Verify failed: KERNEL.BIN data mismatch");
        }
    }

    progress(100, "Installation complete and verified!");

    Ok(InstallStats {
        esp_mb,
        data_mb,
        clusters: esp_layout.total_clusters,
        bootloader_bytes: payload.bootloader_efi.len(),
        kernel_bytes: payload.kernel_bin.len(),
        cfg_bytes: cfg_len,
        gpt_crc32: primary_crc,
        partition_count,
    })
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use crate::config::AccentTheme;

    struct MemDisk(std::vec::Vec<u8>);
    impl BlockDevice for MemDisk {
        fn total_sectors(&self) -> u64 {
            (self.0.len() / SECTOR_SIZE) as u64
        }
        fn read_sector(&mut self, lba: u64, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str> {
            let off = lba as usize * SECTOR_SIZE;
            buf.copy_from_slice(&self.0[off..off + SECTOR_SIZE]);
            Ok(())
        }
        fn write_sector(&mut self, lba: u64, buf: &[u8; SECTOR_SIZE]) -> Result<(), &'static str> {
            let off = lba as usize * SECTOR_SIZE;
            self.0[off..off + SECTOR_SIZE].copy_from_slice(buf);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), &'static str> {
            Ok(())
        }
    }

    #[test]
    fn install_split_two_gpt_partitions_valid() {
        let mut disk = MemDisk(std::vec![0u8; 256 * 1024 * 1024]);
        let mut cfg = OsConfig::default_config();
        cfg.set_hostname("split-vm");
        cfg.theme = AccentTheme::Sunset;
        let payload = InstallPayload {
            bootloader_efi: b"MZ_BOOT_EFI",
            kernel_bin: b"\x7FELF_KERN_BIN",
            config: &cfg,
            readme: b"Hello KrabOS 0.3!\n",
            plan: InstallPlan {
                esp_mb: 64,
                data_mb: 128,
                full_verify: true,
            },
        };
        let stats = install_krabos(&mut disk, &payload, |_, _| {}).unwrap();
        assert_eq!(stats.partition_count, 2);
        assert_eq!(stats.esp_mb, 64);
        assert_eq!(stats.data_mb, 128);

        // Verify partition entry 1 (ESP) and entry 2 (BASIC_DATA)
        let p0 = 2 * SECTOR_SIZE;
        assert_eq!(&disk.data_slice()[p0..p0 + 16], &ESP_TYPE_GUID);
        assert_eq!(&disk.data_slice()[p0 + 128..p0 + 144], &BASIC_DATA_TYPE_GUID);
    }

    #[test]
    fn install_single_esp_valid() {
        let mut disk = MemDisk(std::vec![0u8; 96 * 1024 * 1024]);
        let cfg = OsConfig::default_config();
        let payload = InstallPayload {
            bootloader_efi: b"MZ_BOOT",
            kernel_bin: b"\x7FELF_KERN",
            config: &cfg,
            readme: b"Hi\n",
            plan: InstallPlan {
                esp_mb: 94,
                data_mb: 0,
                full_verify: true,
            },
        };
        let stats = install_krabos(&mut disk, &payload, |_, _| {}).unwrap();
        assert_eq!(stats.partition_count, 1);
        assert!(stats.clusters >= 65_525);
    }

    #[test]
    fn crc32_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    impl MemDisk {
        fn data_slice(&self) -> &[u8] {
            &self.0
        }
    }
}
