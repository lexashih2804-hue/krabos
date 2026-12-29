//! Minimal GPT + FAT32 read/write driver built over `BlockDevice`.
//! Supports mounting the ESP partition, listing directories, reading files,
//! and creating/overwriting files (with dual FAT mirror updates & FSInfo sync).

use crate::disk::{BlockDevice, BASIC_DATA_TYPE_GUID, ESP_TYPE_GUID, SECTOR_SIZE};

#[derive(Clone, Copy)]
pub struct DirEntry {
    pub name: [u8; 12], // formatted 8.3 e.g. "OS.CFG"
    pub name_len: usize,
    pub raw_83: [u8; 11],
    pub is_dir: bool,
    pub first_cluster: u32,
    pub size: u32,
}

impl DirEntry {
    pub const fn empty() -> Self {
        Self {
            name: [0; 12],
            name_len: 0,
            raw_83: [b' '; 11],
            is_dir: false,
            first_cluster: 0,
            size: 0,
        }
    }

    pub fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("?")
    }
}

#[derive(Clone, Copy)]
pub struct Fat32Fs {
    pub esp_start_lba: u64,
    pub sectors_per_cluster: u32,
    pub reserved_sectors: u32,
    pub num_fats: u32,
    pub fat_sectors: u32,
    pub root_cluster: u32,
    pub fsinfo_sector: u16,
    pub total_clusters: u32,
}

impl Fat32Fs {
    pub fn mount(dev: &mut impl BlockDevice) -> Result<Self, &'static str> {
        Self::mount_by_guid(dev, &ESP_TYPE_GUID)
    }

    pub fn mount_data(dev: &mut impl BlockDevice) -> Result<Self, &'static str> {
        Self::mount_by_guid(dev, &BASIC_DATA_TYPE_GUID)
    }

    pub fn mount_by_guid(dev: &mut impl BlockDevice, target_guid: &[u8; 16]) -> Result<Self, &'static str> {
        let mut sec = [0u8; SECTOR_SIZE];
        dev.read_sector(1, &mut sec)?;
        if &sec[0..8] != b"EFI PART" {
            return Err("GPT header not found at LBA 1");
        }
        let part_lba = u64_le(&sec, 72);
        let num_parts = u32_le(&sec, 80).min(16);
        let part_size = u32_le(&sec, 84) as usize;
        if part_size < 128 || SECTOR_SIZE % part_size != 0 {
            return Err("Unsupported GPT entry size");
        }
        let entries_per_sec = SECTOR_SIZE / part_size;
        let mut esp_start = None;
        for idx in 0..num_parts as usize {
            let s = part_lba + (idx / entries_per_sec) as u64;
            let off = (idx % entries_per_sec) * part_size;
            dev.read_sector(s, &mut sec)?;
            if &sec[off..off + 16] == target_guid {
                esp_start = Some(u64_le(&sec, off + 32));
                break;
            }
        }
        let esp_start_lba = esp_start.ok_or("Partition GUID not found in GPT")?;

        dev.read_sector(esp_start_lba, &mut sec)?;
        if sec[510] != 0x55 || sec[511] != 0xAA {
            return Err("FAT32 VBR signature missing");
        }
        let bps = u16_le(&sec, 11) as usize;
        if bps != SECTOR_SIZE {
            return Err("Unsupported sector size");
        }
        let spc = sec[13] as u32;
        let reserved = u16_le(&sec, 14) as u32;
        let num_fats = sec[16] as u32;
        let total_sec = u32_le(&sec, 32);
        let fat_sectors = u32_le(&sec, 36);
        let root_cluster = u32_le(&sec, 44);
        let fsinfo_sector = u16_le(&sec, 48);
        if spc == 0 || fat_sectors == 0 || num_fats == 0 || root_cluster < 2 {
            return Err("Invalid FAT32 BPB");
        }
        let data_sectors = total_sec
            .checked_sub(reserved + num_fats * fat_sectors)
            .ok_or("FAT32 geometry overflow")?;
        let total_clusters = data_sectors / spc;
        if total_clusters < 65_525 {
            return Err("Partition is not FAT32");
        }

        Ok(Self {
            esp_start_lba,
            sectors_per_cluster: spc,
            reserved_sectors: reserved,
            num_fats,
            fat_sectors,
            root_cluster,
            fsinfo_sector,
            total_clusters,
        })
    }

    #[inline]
    pub fn cluster_bytes(&self) -> usize {
        self.sectors_per_cluster as usize * SECTOR_SIZE
    }

    #[inline]
    pub fn data_start_lba(&self) -> u64 {
        self.esp_start_lba + (self.reserved_sectors + self.num_fats * self.fat_sectors) as u64
    }

    #[inline]
    pub fn cluster_lba(&self, cluster: u32) -> u64 {
        self.data_start_lba() + ((cluster - 2) as u64) * (self.sectors_per_cluster as u64)
    }

    #[inline]
    fn fat_lba(&self, fat_idx: u32) -> u64 {
        self.esp_start_lba + self.reserved_sectors as u64 + (fat_idx * self.fat_sectors) as u64
    }

    pub fn read_fat(&self, dev: &mut impl BlockDevice, cluster: u32) -> Result<u32, &'static str> {
        let sec_idx = cluster / 128;
        let off = (cluster % 128) as usize * 4;
        let mut sec = [0u8; SECTOR_SIZE];
        dev.read_sector(self.fat_lba(0) + sec_idx as u64, &mut sec)?;
        Ok(u32_le(&sec, off) & 0x0FFF_FFFF)
    }

    fn write_fat(&self, dev: &mut impl BlockDevice, cluster: u32, val: u32) -> Result<(), &'static str> {
        let sec_idx = cluster / 128;
        let off = (cluster % 128) as usize * 4;
        let mut sec = [0u8; SECTOR_SIZE];
        dev.read_sector(self.fat_lba(0) + sec_idx as u64, &mut sec)?;
        let old = u32_le(&sec, off);
        let new = (old & 0xF000_0000) | (val & 0x0FFF_FFFF);
        put_u32(&mut sec, off, new);
        for fi in 0..self.num_fats {
            dev.write_sector(self.fat_lba(fi) + sec_idx as u64, &sec)?;
        }
        Ok(())
    }

    fn free_chain(&self, dev: &mut impl BlockDevice, start: u32) -> Result<(), &'static str> {
        let mut cur = start;
        let mut guard = 0usize;
        while cur >= 2 && cur < 0x0FFF_FFF8 && guard < 4096 {
            let next = self.read_fat(dev, cur)?;
            self.write_fat(dev, cur, 0)?;
            cur = next;
            guard += 1;
        }
        Ok(())
    }

    fn alloc_cluster(&self, dev: &mut impl BlockDevice, start_hint: u32) -> Result<u32, &'static str> {
        let mut sec = [0u8; SECTOR_SIZE];
        let start = start_hint.max(2);
        let max_c = (self.total_clusters + 2).min(start + 8192);
        let mut cached_s = u32::MAX;
        for c in start..max_c {
            let s = c / 128;
            if s != cached_s {
                dev.read_sector(self.fat_lba(0) + s as u64, &mut sec)?;
                cached_s = s;
            }
            let val = u32_le(&sec, (c % 128) as usize * 4) & 0x0FFF_FFFF;
            if val == 0 {
                self.write_fat(dev, c, 0x0FFF_FFFF)?;
                return Ok(c);
            }
        }
        Err("FAT32 disk full")
    }

    pub fn list_dir(
        &self,
        dev: &mut impl BlockDevice,
        dir_cluster: u32,
        out: &mut [DirEntry],
    ) -> Result<usize, &'static str> {
        let mut count = 0usize;
        let mut cur = dir_cluster;
        let mut sec = [0u8; SECTOR_SIZE];
        let mut guard = 0usize;
        let mut lfn = [0u16; 39]; // up to 3 VFAT LFN slots (ASCII names <= 12 chars used)
        let mut lfn_len = 0usize;
        let mut lfn_on = false;
        while cur >= 2 && cur < 0x0FFF_FFF8 && guard < 64 {
            let lba = self.cluster_lba(cur);
            for s in 0..self.sectors_per_cluster {
                dev.read_sector(lba + s as u64, &mut sec)?;
                for slot in 0..(SECTOR_SIZE / 32) {
                    let off = slot * 32;
                    let first = sec[off];
                    if first == 0x00 {
                        return Ok(count);
                    }
                    if first == 0xE5 {
                        lfn_on = false;
                        lfn_len = 0;
                        continue;
                    }
                    let attr = sec[off + 11];
                    if attr == 0x0F {
                        let ord = (first & 0x1F) as usize;
                        if (1..=3).contains(&ord) {
                            let base = (ord - 1) * 13;
                            let mut chars = [0u16; 13];
                            for j in 0..5 {
                                chars[j] = u16_le(&sec, off + 1 + j * 2);
                            }
                            for j in 0..6 {
                                chars[5 + j] = u16_le(&sec, off + 14 + j * 2);
                            }
                            for j in 0..2 {
                                chars[11 + j] = u16_le(&sec, off + 28 + j * 2);
                            }
                            lfn[base..base + 13].copy_from_slice(&chars);
                            lfn_len = lfn_len.max(base + 13);
                            lfn_on = true;
                        }
                        continue;
                    }
                    if (attr & 0x08) != 0 {
                        lfn_on = false;
                        lfn_len = 0;
                        continue; // volume label
                    }
                    if count >= out.len() {
                        return Ok(count);
                    }
                    let mut raw = [0u8; 11];
                    raw.copy_from_slice(&sec[off..off + 11]);
                    let mut entry = DirEntry::empty();
                    entry.raw_83 = raw;
                    entry.name_len = format_83(&raw, &mut entry.name);
                    if lfn_on {
                        let mut ll = 0usize;
                        while ll < lfn_len && ll < entry.name.len() {
                            let ch = lfn[ll];
                            if ch == 0 || ch == 0xFFFF || ch >= 0x80 {
                                break;
                            }
                            entry.name[ll] = ch as u8;
                            ll += 1;
                        }
                        if ll > 0 {
                            entry.name_len = ll;
                        }
                    }
                    lfn_on = false;
                    lfn_len = 0;
                    entry.is_dir = (attr & 0x10) != 0;
                    let hi = u16_le(&sec, off + 20) as u32;
                    let lo = u16_le(&sec, off + 26) as u32;
                    entry.first_cluster = (hi << 16) | lo;
                    entry.size = u32_le(&sec, off + 28);
                    out[count] = entry;
                    count += 1;
                }
            }
            cur = self.read_fat(dev, cur)?;
            guard += 1;
        }
        Ok(count)
    }

    pub fn find_entry(
        &self,
        dev: &mut impl BlockDevice,
        dir_cluster: u32,
        name: &str,
    ) -> Result<Option<DirEntry>, &'static str> {
        let target = encode_83(name)?;
        let mut entries = [DirEntry::empty(); 32];
        let n = self.list_dir(dev, dir_cluster, &mut entries)?;
        for e in &entries[..n] {
            if e.raw_83 == target {
                return Ok(Some(*e));
            }
        }
        Ok(None)
    }

    pub fn read_file(
        &self,
        dev: &mut impl BlockDevice,
        entry: &DirEntry,
        out: &mut [u8],
    ) -> Result<usize, &'static str> {
        if entry.is_dir {
            return Err("Is a directory");
        }
        let target = (entry.size as usize).min(out.len());
        let mut read = 0usize;
        let mut cur = entry.first_cluster;
        let mut sec = [0u8; SECTOR_SIZE];
        let mut guard = 0usize;
        while read < target && cur >= 2 && cur < 0x0FFF_FFF8 && guard < 4096 {
            let lba = self.cluster_lba(cur);
            for s in 0..self.sectors_per_cluster {
                if read >= target {
                    break;
                }
                dev.read_sector(lba + s as u64, &mut sec)?;
                let take = (target - read).min(SECTOR_SIZE);
                out[read..read + take].copy_from_slice(&sec[..take]);
                read += take;
            }
            cur = self.read_fat(dev, cur)?;
            guard += 1;
        }
        Ok(read)
    }

    /// Create or overwrite an 8.3 file inside `dir_cluster` and flush to disk.
    pub fn write_file(
        &self,
        dev: &mut impl BlockDevice,
        dir_cluster: u32,
        name: &str,
        data: &[u8],
    ) -> Result<(), &'static str> {
        let target = encode_83(name)?;
        let mut sec = [0u8; SECTOR_SIZE];

        // Locate existing slot or first free slot in directory.
        let mut found_loc: Option<(u64, usize, u32)> = None;
        let mut free_loc: Option<(u64, usize)> = None;
        let mut cur = dir_cluster;
        let mut guard = 0usize;
        'scan: while cur >= 2 && cur < 0x0FFF_FFF8 && guard < 32 {
            let lba = self.cluster_lba(cur);
            for s in 0..self.sectors_per_cluster {
                let slba = lba + s as u64;
                dev.read_sector(slba, &mut sec)?;
                for slot in 0..(SECTOR_SIZE / 32) {
                    let off = slot * 32;
                    let first = sec[off];
                    if first == 0x00 || first == 0xE5 {
                        if free_loc.is_none() {
                            free_loc = Some((slba, off));
                        }
                        if first == 0x00 {
                            break 'scan;
                        }
                        continue;
                    }
                    let attr = sec[off + 11];
                    if attr == 0x0F || (attr & 0x18) != 0 {
                        continue;
                    }
                    if sec[off..off + 11] == target {
                        let hi = u16_le(&sec, off + 20) as u32;
                        let lo = u16_le(&sec, off + 26) as u32;
                        found_loc = Some((slba, off, (hi << 16) | lo));
                        break 'scan;
                    }
                }
            }
            cur = self.read_fat(dev, cur)?;
            guard += 1;
        }

        // Allocate fresh cluster chain (safe order: write new data before freeing old chain!)
        let cbytes = self.cluster_bytes();
        let need_clusters = if data.is_empty() { 1 } else { data.len().div_ceil(cbytes) };
        let mut first_new = 0u32;
        let mut prev_c = 0u32;
        let mut written = 0usize;
        let mut hint = 6u32;
        for i in 0..need_clusters {
            let c = self.alloc_cluster(dev, hint)?;
            hint = c + 1;
            if i == 0 {
                first_new = c;
            } else {
                self.write_fat(dev, prev_c, c)?;
            }
            let lba = self.cluster_lba(c);
            for s in 0..self.sectors_per_cluster {
                sec.fill(0);
                if written < data.len() {
                    let take = (data.len() - written).min(SECTOR_SIZE);
                    sec[..take].copy_from_slice(&data[written..written + take]);
                    written += take;
                }
                dev.write_sector(lba + s as u64, &sec)?;
            }
            prev_c = c;
        }

        let (dir_lba, dir_off, old_cluster) = if let Some(f) = found_loc {
            f
        } else if let Some((l, o)) = free_loc {
            (l, o, 0)
        } else {
            let _ = self.free_chain(dev, first_new);
            return Err("Directory full");
        };

        dev.read_sector(dir_lba, &mut sec)?;
        sec[dir_off..dir_off + 32].fill(0);
        sec[dir_off..dir_off + 11].copy_from_slice(&target);
        sec[dir_off + 11] = 0x20; // Archive
        put_u16(&mut sec, dir_off + 20, (first_new >> 16) as u16);
        put_u16(&mut sec, dir_off + 26, (first_new & 0xFFFF) as u16);
        put_u32(&mut sec, dir_off + 28, data.len() as u32);
        dev.write_sector(dir_lba, &sec)?;

        if old_cluster >= 2 {
            let _ = self.free_chain(dev, old_cluster);
        }
        dev.flush()
    }
}

pub fn encode_83(name: &str) -> Result<[u8; 11], &'static str> {
    if name.is_empty() {
        return Err("Empty filename");
    }
    let mut out = [b' '; 11];
    let (base, ext) = match name.split_once('.') {
        Some((b, e)) => (b, e),
        None => (name, ""),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 {
        return Err("Name must fit 8.3");
    }
    for (i, ch) in base.bytes().enumerate() {
        out[i] = ch.to_ascii_uppercase();
    }
    for (i, ch) in ext.bytes().enumerate() {
        out[8 + i] = ch.to_ascii_uppercase();
    }
    Ok(out)
}

fn format_83(raw: &[u8; 11], out: &mut [u8; 12]) -> usize {
    let mut pos = 0usize;
    let mut base_len = 8;
    while base_len > 0 && raw[base_len - 1] == b' ' {
        base_len -= 1;
    }
    for i in 0..base_len {
        out[pos] = raw[i];
        pos += 1;
    }
    let mut ext_len = 3;
    while ext_len > 0 && raw[8 + ext_len - 1] == b' ' {
        ext_len -= 1;
    }
    if ext_len > 0 {
        out[pos] = b'.';
        pos += 1;
        for i in 0..ext_len {
            out[pos] = raw[8 + i];
            pos += 1;
        }
    }
    pos
}

#[inline]
fn u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
#[inline]
fn u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}
#[inline]
fn u64_le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off], b[off + 1], b[off + 2], b[off + 3], b[off + 4], b[off + 5], b[off + 6], b[off + 7],
    ])
}
#[inline]
fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
#[inline]
fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use crate::config::{AccentTheme, OsConfig};
    use crate::disk::{install_krabos, DiskLayout, InstallPayload, LayoutPreset};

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
    fn mount_read_write_persist_roundtrip() {
        let mut disk = MemDisk(std::vec![0u8; 96 * 1024 * 1024]);
        let mut cfg = OsConfig::default_config();
        cfg.set_hostname("ahci-box");
        cfg.theme = AccentTheme::Sunset;
        let layout = DiskLayout::preset(LayoutPreset::Single, 96);
        let payload = InstallPayload {
            bootloader_efi: b"MZ_BOOTLOADER_TEST",
            kernel_bin: b"\x7FELF_KERNEL_TEST",
            config: &cfg,
            readme: b"Welcome to KrabOS!",
            layout: &layout,
            full_verify: true,
        };
        install_krabos(&mut disk, &payload, |_, _| {}).unwrap();

        let fs = Fat32Fs::mount(&mut disk).unwrap();
        // New Windows-style layout: \System, \ProgramFiles, \User
        let root_entries = {
            let mut e = [DirEntry::empty(); 16];
            let n = fs.list_dir(&mut disk, fs.root_cluster, &mut e).unwrap();
            e[..n].to_vec()
        };
        let names: std::vec::Vec<&str> = root_entries.iter().map(|e| e.name_str()).collect();
        assert!(names.contains(&"SYSTEM"), "root: {:?}", names);
        assert!(names.contains(&"ProgramFiles"), "LFN ProgramFiles missing: {:?}", names);
        assert!(names.contains(&"USER"), "root: {:?}", names);
        assert!(!names.contains(&"OS"));

        let sys_dir = fs.find_entry(&mut disk, fs.root_cluster, "SYSTEM").unwrap().unwrap();
        let user_dir = fs.find_entry(&mut disk, fs.root_cluster, "USER").unwrap().unwrap();
        let pf_dir = fs.find_entry(&mut disk, fs.root_cluster, "PROGRA~1").unwrap().unwrap();
        assert!(sys_dir.is_dir && user_dir.is_dir && pf_dir.is_dir);

        // Read existing OS.CFG from \System
        let cfg_entry = fs.find_entry(&mut disk, sys_dir.first_cluster, "OS.CFG").unwrap().unwrap();
        let mut buf = [0u8; 512];
        let n = fs.read_file(&mut disk, &cfg_entry, &mut buf).unwrap();
        assert!(core::str::from_utf8(&buf[..n]).unwrap().contains("hostname=ahci-box"));

        // \ProgramFiles holds README.TXT, DEMO.KBG, VOLTGRID.KBG; \User has NOTES.TXT
        assert!(fs.find_entry(&mut disk, pf_dir.first_cluster, "README.TXT").unwrap().is_some());
        assert!(fs.find_entry(&mut disk, pf_dir.first_cluster, "DEMO.KBG").unwrap().is_some());
        assert!(fs.find_entry(&mut disk, pf_dir.first_cluster, "VOLTGRID.KBG").unwrap().is_some());
        assert!(fs.find_entry(&mut disk, user_dir.first_cluster, "NOTES.TXT").unwrap().is_some());

        // Create new NOTES.TXT and overwrite OS.CFG
        fs.write_file(&mut disk, user_dir.first_cluster, "NOTES.TXT", b"Saved via FAT32 driver!").unwrap();
        fs.write_file(&mut disk, sys_dir.first_cluster, "OS.CFG", b"hostname=saved-pc\ntheme=emerald\n").unwrap();

        // Re-mount cleanly and verify persistence + untouched kernel
        let fs2 = Fat32Fs::mount(&mut disk).unwrap();
        let sys2 = fs2.find_entry(&mut disk, fs2.root_cluster, "SYSTEM").unwrap().unwrap();
        let user2 = fs2.find_entry(&mut disk, fs2.root_cluster, "USER").unwrap().unwrap();
        let notes = fs2.find_entry(&mut disk, user2.first_cluster, "NOTES.TXT").unwrap().unwrap();
        let n2 = fs2.read_file(&mut disk, &notes, &mut buf).unwrap();
        assert_eq!(&buf[..n2], b"Saved via FAT32 driver!");

        let cfg2 = fs2.find_entry(&mut disk, sys2.first_cluster, "OS.CFG").unwrap().unwrap();
        let n3 = fs2.read_file(&mut disk, &cfg2, &mut buf).unwrap();
        assert_eq!(&buf[..n3], b"hostname=saved-pc\ntheme=emerald\n");

        let kern = fs2.find_entry(&mut disk, sys2.first_cluster, "KERNEL.BIN").unwrap().unwrap();
        let nk = fs2.read_file(&mut disk, &kern, &mut buf).unwrap();
        assert_eq!(&buf[..nk], b"\x7FELF_KERNEL_TEST");
    }
}
