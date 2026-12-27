//! Real GPT partition table + FAT32 formatter & file writer + verifier.
//! Zero dependencies, works identically in UEFI installer and host unit tests.

use crate::config::OsConfig;

pub const SECTOR_SIZE: usize = 512;
pub const ESP_START_LBA: u64 = 2048; // 1 MiB alignment
pub const MAX_ESP_SECTORS: u64 = 262_144; // 128 MiB cap keeps install super fast
pub const RESERVED_SECTORS: u32 = 32;
pub const NUM_FATS: u32 = 2;

/// EFI System Partition Type GUID: C12A7328-F81F-11D2-BA4B-00A0C93EC93B (mixed-endian)
pub const ESP_TYPE_GUID: [u8; 16] = [
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
];

pub const DISK_GUID: [u8; 16] = [
    0x4B, 0x52, 0x41, 0x42, 0x4F, 0x53, 0x01, 0x40, 0x9A, 0x11, 0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x01,
];

pub const ESP_PART_GUID: [u8; 16] = [
    0x4B, 0x52, 0x41, 0x42, 0x45, 0x53, 0x50, 0x40, 0x9A, 0x11, 0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x02,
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
    pub fn compute(total_disk_sectors: u64) -> Result<Self, &'static str> {
        // Reserve 34 sectors at start and 33 sectors at end for GPT headers/arrays.
        if total_disk_sectors < ESP_START_LBA + 81_920 + 34 {
            return Err("Disk too small (need >= 42 MiB for GPT + FAT32 ESP)");
        }
        let last_usable = total_disk_sectors - 34;
        let max_esp = last_usable - ESP_START_LBA + 1;
        let esp_sectors = max_esp.min(MAX_ESP_SECTORS);
        let spc: u32 = if esp_sectors < 262_144 { 1 } else { 2 };

        let mut fat_sectors = 1024u32;
        let mut total_clusters;
        loop {
            let overhead = RESERVED_SECTORS + NUM_FATS * fat_sectors;
            if overhead as u64 >= esp_sectors {
                return Err("ESP geometry invalid");
            }
            let data_sectors = (esp_sectors as u32) - overhead;
            total_clusters = data_sectors / spc;
            let needed = (total_clusters + 2).div_ceil(128);
            if needed <= fat_sectors && fat_sectors - needed <= 8 {
                break;
            }
            fat_sectors = needed;
        }
        if total_clusters < 65_525 {
            return Err("ESP has fewer than 65525 clusters (not valid FAT32)");
        }
        Ok(Self {
            esp_start: ESP_START_LBA,
            esp_sectors,
            sectors_per_cluster: spc,
            fat_sectors,
            data_start_rel: RESERVED_SECTORS + NUM_FATS * fat_sectors,
            total_clusters,
        })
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

pub struct InstallPayload<'a> {
    pub bootloader_efi: &'a [u8],
    pub kernel_bin: &'a [u8],
    pub config: &'a OsConfig,
    pub readme: &'a [u8],
}

pub struct InstallStats {
    pub esp_mb: u32,
    pub clusters: u32,
    pub bootloader_bytes: usize,
    pub kernel_bytes: usize,
    pub cfg_bytes: usize,
    pub gpt_crc32: u32,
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
    let layout = Fat32Layout::compute(total_sectors)?;
    let last_lba = total_sectors - 1;
    let first_usable = 34u64;
    let last_usable = total_sectors - 34;
    let esp_last_lba = layout.esp_start + layout.esp_sectors - 1;

    progress(5, "Preparing Protective MBR and GPT tables...");

    // 1. Protective MBR (LBA 0)
    let mut mbr = [0u8; SECTOR_SIZE];
    let p_off = 446;
    mbr[p_off + 1] = 0x00;
    mbr[p_off + 2] = 0x02;
    mbr[p_off + 3] = 0x00;
    mbr[p_off + 4] = 0xEE; // GPT Protective
    mbr[p_off + 5] = 0xFF;
    mbr[p_off + 6] = 0xFF;
    mbr[p_off + 7] = 0xFF;
    put_u32(&mut mbr, p_off + 8, 1);
    let mbr_size = last_lba.min(0xFFFF_FFFF) as u32;
    put_u32(&mut mbr, p_off + 12, mbr_size);
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    dev.write_sector(0, &mbr)?;

    // 2. Partition Entry Array (128 entries * 128 bytes = 32 sectors)
    let mut part_sec0 = [0u8; SECTOR_SIZE];
    part_sec0[0..16].copy_from_slice(&ESP_TYPE_GUID);
    part_sec0[16..32].copy_from_slice(&ESP_PART_GUID);
    put_u64(&mut part_sec0, 32, layout.esp_start);
    put_u64(&mut part_sec0, 40, esp_last_lba);
    put_u64(&mut part_sec0, 48, 0);
    let name = "KRABOS ESP";
    for (i, ch) in name.bytes().enumerate() {
        put_u16(&mut part_sec0, 56 + i * 2, ch as u16);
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
    put_u32(&mut gpt_hdr, 8, 0x0001_0000); // Revision 1.0
    put_u32(&mut gpt_hdr, 12, 92); // Header size
    put_u32(&mut gpt_hdr, 16, 0); // CRC placeholder
    put_u64(&mut gpt_hdr, 24, 1); // MyLBA
    put_u64(&mut gpt_hdr, 32, last_lba); // AlternateLBA
    put_u64(&mut gpt_hdr, 40, first_usable);
    put_u64(&mut gpt_hdr, 48, last_usable);
    gpt_hdr[56..72].copy_from_slice(&DISK_GUID);
    put_u64(&mut gpt_hdr, 72, 2); // PartitionEntryLBA
    put_u32(&mut gpt_hdr, 80, 128); // NumberOfPartitionEntries
    put_u32(&mut gpt_hdr, 84, 128); // SizeOfPartitionEntry
    put_u32(&mut gpt_hdr, 88, arr_crc);
    let primary_crc = crc32(&gpt_hdr[..92]);
    put_u32(&mut gpt_hdr, 16, primary_crc);
    dev.write_sector(1, &gpt_hdr)?;

    // Backup GPT Header
    put_u32(&mut gpt_hdr, 16, 0);
    put_u64(&mut gpt_hdr, 24, last_lba);
    put_u64(&mut gpt_hdr, 32, 1);
    put_u64(&mut gpt_hdr, 72, total_sectors - 33);
    let backup_crc = crc32(&gpt_hdr[..92]);
    put_u32(&mut gpt_hdr, 16, backup_crc);
    dev.write_sector(last_lba, &gpt_hdr)?;

    progress(20, "Formatting EFI System Partition as FAT32...");

    // 4. Clear reserved sectors + both FATs
    for s in 0..RESERVED_SECTORS {
        dev.write_sector(layout.esp_start + s as u64, &zero_sec)?;
    }
    let total_fat_secs = layout.fat_sectors * NUM_FATS;
    for s in 0..total_fat_secs {
        dev.write_sector(layout.esp_start + RESERVED_SECTORS as u64 + s as u64, &zero_sec)?;
        if s % 256 == 0 {
            let p = 20 + (s as usize * 25) / (total_fat_secs as usize).max(1);
            progress(p, "Formatting FAT32 allocation tables...");
        }
    }

    // 5. FAT32 Boot Sector (VBR) & Backup Boot Sector
    let mut bpb = [0u8; SECTOR_SIZE];
    bpb[0] = 0xEB;
    bpb[1] = 0x58;
    bpb[2] = 0x90;
    bpb[3..11].copy_from_slice(b"KRABOS10");
    put_u16(&mut bpb, 11, SECTOR_SIZE as u16);
    bpb[13] = layout.sectors_per_cluster as u8;
    put_u16(&mut bpb, 14, RESERVED_SECTORS as u16);
    bpb[16] = NUM_FATS as u8;
    bpb[21] = 0xF8; // Fixed disk media
    put_u16(&mut bpb, 24, 63); // Sectors per track
    put_u16(&mut bpb, 26, 255); // Heads
    put_u32(&mut bpb, 28, layout.esp_start as u32); // Hidden sectors
    put_u32(&mut bpb, 32, layout.esp_sectors as u32); // Total sectors 32
    put_u32(&mut bpb, 36, layout.fat_sectors);
    put_u16(&mut bpb, 40, 0); // Ext flags
    put_u16(&mut bpb, 42, 0); // FS ver
    put_u32(&mut bpb, 44, 2); // Root cluster
    put_u16(&mut bpb, 48, 1); // FSInfo sector
    put_u16(&mut bpb, 50, 6); // Backup boot sector
    bpb[64] = 0x80; // Drive number
    bpb[66] = 0x29; // Extended boot sig
    put_u32(&mut bpb, 67, 0x4B52_4142); // Volume serial
    bpb[71..82].copy_from_slice(b"KRABOS_ESP ");
    bpb[82..90].copy_from_slice(b"FAT32   ");
    bpb[510] = 0x55;
    bpb[511] = 0xAA;
    dev.write_sector(layout.esp_start, &bpb)?;
    dev.write_sector(layout.esp_start + 6, &bpb)?;

    // 6. Write files & directory tree
    progress(50, "Installing custom KrabOS UEFI bootloader...");
    let mut cfg_buf = [0u8; 512];
    let cfg_len = payload.config.serialize(&mut cfg_buf);

    let mut next_cluster = 6u32; // 2=root, 3=EFI, 4=EFI/BOOT, 5=OS
    let boot_cluster = next_cluster;
    let boot_clusters = write_cluster_data(dev, &layout, boot_cluster, payload.bootloader_efi)?;
    next_cluster += boot_clusters;

    progress(70, "Installing bare-metal KrabOS kernel...");
    let kernel_cluster = next_cluster;
    let kernel_clusters = write_cluster_data(dev, &layout, kernel_cluster, payload.kernel_bin)?;
    next_cluster += kernel_clusters;

    progress(84, "Writing system config and readme...");
    let cfg_cluster = next_cluster;
    let cfg_clusters = write_cluster_data(dev, &layout, cfg_cluster, &cfg_buf[..cfg_len])?;
    next_cluster += cfg_clusters;

    let readme_cluster = next_cluster;
    let readme_clusters = write_cluster_data(dev, &layout, readme_cluster, payload.readme)?;
    next_cluster += readme_clusters;

    // Directories (1 cluster each is plenty for our small entries)
    let mut dir = [0u8; SECTOR_SIZE];

    // Root (cluster 2)
    dir.fill(0);
    write_dir_entry(&mut dir, 0, b"KRABOS_ESP ", 0x08, 0, 0); // Volume label
    write_dir_entry(&mut dir, 1, b"EFI        ", 0x10, 3, 0);
    write_dir_entry(&mut dir, 2, b"OS         ", 0x10, 5, 0);
    write_dir_entry(&mut dir, 3, b"README  TXT", 0x20, readme_cluster, payload.readme.len() as u32);
    write_cluster_data(dev, &layout, 2, &dir)?;

    // \EFI (cluster 3)
    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 3, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 0, 0);
    write_dir_entry(&mut dir, 2, b"BOOT       ", 0x10, 4, 0);
    write_cluster_data(dev, &layout, 3, &dir)?;

    // \EFI\BOOT (cluster 4)
    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 4, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 3, 0);
    write_dir_entry(&mut dir, 2, b"BOOTX64 EFI", 0x20, boot_cluster, payload.bootloader_efi.len() as u32);
    write_cluster_data(dev, &layout, 4, &dir)?;

    // \OS (cluster 5)
    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 5, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 0, 0);
    write_dir_entry(&mut dir, 2, b"KERNEL  BIN", 0x20, kernel_cluster, payload.kernel_bin.len() as u32);
    write_dir_entry(&mut dir, 3, b"OS      CFG", 0x20, cfg_cluster, cfg_len as u32);
    write_cluster_data(dev, &layout, 5, &dir)?;

    // 7. Populate FAT1 and FAT2 chains
    progress(90, "Finalizing FAT32 cluster chains...");
    let mut fat_cache = [0u8; SECTOR_SIZE];
    let mut cached_sec: Option<u32> = None;
    set_fat_entry(dev, &layout, &mut fat_cache, &mut cached_sec, 0, 0x0FFF_FFF8)?;
    set_fat_entry(dev, &layout, &mut fat_cache, &mut cached_sec, 1, 0x0FFF_FFFF)?;
    link_chain(dev, &layout, &mut fat_cache, &mut cached_sec, 2, 1)?;
    link_chain(dev, &layout, &mut fat_cache, &mut cached_sec, 3, 1)?;
    link_chain(dev, &layout, &mut fat_cache, &mut cached_sec, 4, 1)?;
    link_chain(dev, &layout, &mut fat_cache, &mut cached_sec, 5, 1)?;
    link_chain(dev, &layout, &mut fat_cache, &mut cached_sec, boot_cluster, boot_clusters)?;
    link_chain(dev, &layout, &mut fat_cache, &mut cached_sec, kernel_cluster, kernel_clusters)?;
    link_chain(dev, &layout, &mut fat_cache, &mut cached_sec, cfg_cluster, cfg_clusters)?;
    link_chain(dev, &layout, &mut fat_cache, &mut cached_sec, readme_cluster, readme_clusters)?;
    flush_fat_cache(dev, &layout, &mut fat_cache, &mut cached_sec)?;

    // 8. FSInfo sector & backup
    let used_clusters = next_cluster - 2;
    let mut fsinfo = [0u8; SECTOR_SIZE];
    put_u32(&mut fsinfo, 0, 0x4161_5252);
    put_u32(&mut fsinfo, 484, 0x6141_7272);
    put_u32(&mut fsinfo, 488, layout.total_clusters.saturating_sub(used_clusters));
    put_u32(&mut fsinfo, 492, next_cluster);
    put_u32(&mut fsinfo, 508, 0xAA55_0000);
    dev.write_sector(layout.esp_start + 1, &fsinfo)?;
    dev.write_sector(layout.esp_start + 7, &fsinfo)?;

    dev.flush()?;

    // 9. Read-back verification
    progress(96, "Verifying GPT, FAT32, and kernel sectors...");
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
    dev.read_sector(layout.esp_start, &mut verify)?;
    if verify[510] != 0x55 || verify[511] != 0xAA || &verify[82..90] != b"FAT32   " {
        return Err("Verify failed: FAT32 boot sector invalid");
    }
    dev.read_sector(layout.cluster_lba(kernel_cluster), &mut verify)?;
    let check_len = payload.kernel_bin.len().min(32);
    if verify[..check_len] != payload.kernel_bin[..check_len] {
        return Err("Verify failed: KERNEL.BIN data mismatch");
    }

    progress(100, "Installation complete and verified!");

    Ok(InstallStats {
        esp_mb: ((layout.esp_sectors * SECTOR_SIZE as u64) / (1024 * 1024)) as u32,
        clusters: layout.total_clusters,
        bootloader_bytes: payload.bootloader_efi.len(),
        kernel_bytes: payload.kernel_bin.len(),
        cfg_bytes: cfg_len,
        gpt_crc32: primary_crc,
    })
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use crate::config::AccentTheme;

    struct MemDisk {
        data: std::vec::Vec<u8>,
    }

    impl MemDisk {
        fn new_mb(mb: usize) -> Self {
            Self {
                data: std::vec![0u8; mb * 1024 * 1024],
            }
        }
    }

    impl BlockDevice for MemDisk {
        fn total_sectors(&self) -> u64 {
            (self.data.len() / SECTOR_SIZE) as u64
        }
        fn read_sector(&mut self, lba: u64, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str> {
            let off = lba as usize * SECTOR_SIZE;
            buf.copy_from_slice(&self.data[off..off + SECTOR_SIZE]);
            Ok(())
        }
        fn write_sector(&mut self, lba: u64, buf: &[u8; SECTOR_SIZE]) -> Result<(), &'static str> {
            let off = lba as usize * SECTOR_SIZE;
            self.data[off..off + SECTOR_SIZE].copy_from_slice(buf);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), &'static str> {
            Ok(())
        }
    }

    #[test]
    fn install_produces_valid_gpt_and_fat32() {
        let mut disk = MemDisk::new_mb(96);
        let mut cfg = OsConfig::default_config();
        cfg.set_hostname("test-vm");
        cfg.set_username("alice");
        cfg.theme = AccentTheme::Emerald;
        cfg.installed_disk_mb = 96;

        let boot_blob = b"MZ_FAKE_BOOTLOADER_EFI_DATA_1234567890";
        let kern_blob = b"\x7FELF_FAKE_KERNEL_BIN_0123456789ABCDEF";
        let readme = b"Hello from KrabOS!\n";

        let payload = InstallPayload {
            bootloader_efi: boot_blob,
            kernel_bin: kern_blob,
            config: &cfg,
            readme,
        };
        let mut last_pct = 0;
        let stats = install_krabos(&mut disk, &payload, |p, _| last_pct = p).unwrap();
        assert_eq!(last_pct, 100);
        assert!(stats.clusters >= 65_525);

        // Verify backup GPT header mirrors primary
        let total = disk.total_sectors();
        let backup_off = (total as usize - 1) * SECTOR_SIZE;
        assert_eq!(&disk.data[backup_off..backup_off + 8], b"EFI PART");
        let b_my = u64::from_le_bytes(disk.data[backup_off + 24..backup_off + 32].try_into().unwrap());
        assert_eq!(b_my, total - 1);

        // Verify BOOTX64.EFI exists in \EFI\BOOT directory and contents match
        let layout = Fat32Layout::compute(total).unwrap();
        let root_off = layout.cluster_lba(2) as usize * SECTOR_SIZE;
        assert_eq!(&disk.data[root_off + 32..root_off + 43], b"EFI        ");
        assert_eq!(&disk.data[root_off + 64..root_off + 75], b"OS         ");

        let efi_boot_off = layout.cluster_lba(4) as usize * SECTOR_SIZE;
        assert_eq!(&disk.data[efi_boot_off + 64..efi_boot_off + 75], b"BOOTX64 EFI");
        let boot_file_off = layout.cluster_lba(6) as usize * SECTOR_SIZE;
        assert_eq!(&disk.data[boot_file_off..boot_file_off + boot_blob.len()], boot_blob);

        let kern_file_off = layout.cluster_lba(7) as usize * SECTOR_SIZE;
        assert_eq!(&disk.data[kern_file_off..kern_file_off + kern_blob.len()], kern_blob);

        let cfg_file_off = layout.cluster_lba(8) as usize * SECTOR_SIZE;
        let cfg_str = core::str::from_utf8(&disk.data[cfg_file_off..cfg_file_off + stats.cfg_bytes]).unwrap();
        assert!(cfg_str.contains("hostname=test-vm"));
        assert!(cfg_str.contains("theme=emerald"));
    }

    #[test]
    fn crc32_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
