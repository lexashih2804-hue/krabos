//! GPT partition layout engine + FAT32 formatter, installer & verifier.
//!
//! Supports arbitrary multi-partition layouts (up to [`MAX_PARTITIONS`]):
//! an EFI System Partition, zero or more KRAB_DATA FAT32 partitions and an
//! optional KRAB_RECOVERY partition with backup copies of bootloader/kernel/config.
//! Every partition is 1 MiB aligned; GPT primary and backup headers are protected
//! by CRC32. Layout presets, validation and a partition editor API live here so
//! both the UEFI installer and host tests share the same rules.

use crate::config::{BufWriter, OsConfig};

pub const SECTOR_SIZE: usize = 512;
/// 1 MiB alignment for every partition (2048 sectors).
pub const ALIGN_SECTORS: u64 = 2048;
pub const ESP_START_LBA: u64 = ALIGN_SECTORS;
pub const GPT_FIRST_USABLE: u64 = 34;
pub const GPT_LAST_RESERVED: u64 = 34;
pub const GPT_ENTRY_COUNT: u32 = 128;
pub const GPT_ENTRY_SIZE: u32 = 128;
pub const GPT_ENTRY_SECTORS: u64 = 32;
pub const RESERVED_SECTORS: u32 = 32;
pub const NUM_FATS: u32 = 2;
pub const MIN_PART_MB: u32 = 44;
pub const MIN_FAT32_SECTORS: u64 = 81_920; // 40 MiB
pub const MAX_PARTITIONS: usize = 5;
/// Smallest disk accepted by the installer / layout engine: 2 MiB GPT overhead + 44 MiB ESP.
pub const MIN_DISK_MB: u32 = MIN_PART_MB + 2;

/// EFI System Partition Type GUID: C12A7328-F81F-11D2-BA4B-00A0C93EC93B
pub const ESP_TYPE_GUID: [u8; 16] = [
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
];

/// Microsoft Basic Data Partition Type GUID: EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
pub const BASIC_DATA_TYPE_GUID: [u8; 16] = [
    0xA2, 0xA0, 0xD0, 0xEB, 0xE5, 0xB9, 0x33, 0x44, 0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7,
];

/// Windows Recovery Environment Type GUID: DE94BBA4-06D1-4D40-A16A-BFD50179D6AC
pub const RECOVERY_TYPE_GUID: [u8; 16] = [
    0xA4, 0xBB, 0x94, 0xDE, 0xD1, 0x06, 0x40, 0x4D, 0xA1, 0x6A, 0xBF, 0xD5, 0x01, 0x79, 0xD6, 0xAC,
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

pub const RECOVERY_PART_GUID: [u8; 16] = [
    0x4B, 0x52, 0x41, 0x42, 0x52, 0x45, 0x43, 0x56, 0x9A, 0x11, 0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x04,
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

// ---------------------------------------------------------------------------
// Partition layout model
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PartitionKind {
    Esp,
    Data,
    Recovery,
}

impl PartitionKind {
    pub const ALL: [PartitionKind; 3] = [PartitionKind::Esp, PartitionKind::Data, PartitionKind::Recovery];

    pub fn name(self) -> &'static str {
        match self {
            PartitionKind::Esp => "ESP",
            PartitionKind::Data => "DATA",
            PartitionKind::Recovery => "RECOVERY",
        }
    }

    pub fn type_guid(self) -> &'static [u8; 16] {
        match self {
            PartitionKind::Esp => &ESP_TYPE_GUID,
            PartitionKind::Data => &BASIC_DATA_TYPE_GUID,
            PartitionKind::Recovery => &RECOVERY_TYPE_GUID,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayoutPreset {
    Single,
    Standard,
    Safe,
}

impl LayoutPreset {
    pub const ALL: [LayoutPreset; 3] = [LayoutPreset::Single, LayoutPreset::Standard, LayoutPreset::Safe];

    pub fn next(self) -> Self {
        match self {
            LayoutPreset::Single => LayoutPreset::Standard,
            LayoutPreset::Standard => LayoutPreset::Safe,
            LayoutPreset::Safe => LayoutPreset::Single,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            LayoutPreset::Single => LayoutPreset::Safe,
            LayoutPreset::Standard => LayoutPreset::Single,
            LayoutPreset::Safe => LayoutPreset::Standard,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PartitionSpec {
    pub kind: PartitionKind,
    pub size_mb: u32,
}

const EMPTY_PART: PartitionSpec = PartitionSpec { kind: PartitionKind::Data, size_mb: 0 };

/// Declarative partitioning plan edited by the installer before installation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DiskLayout {
    pub parts: [PartitionSpec; MAX_PARTITIONS],
    pub count: usize,
}

/// Usable space in whole MiB on a disk of `disk_mb` MiB: 1 MiB alignment gap at
/// the front plus the 34-sector backup GPT at the end cost 2 MiB.
pub fn usable_mb(disk_mb: u32) -> u32 {
    disk_mb.saturating_sub(2)
}

pub fn usable_mb_from_sectors(total_sectors: u64) -> u32 {
    ((total_sectors / ALIGN_SECTORS).min(u32::MAX as u64) as u32).saturating_sub(2)
}

impl DiskLayout {
    pub fn empty() -> Self {
        Self { parts: [EMPTY_PART; MAX_PARTITIONS], count: 0 }
    }

    /// Single EFI System Partition filling all usable space.
    pub fn single(disk_mb: u32) -> Self {
        let mut layout = Self::empty();
        layout.count = 1;
        layout.parts[0] = PartitionSpec { kind: PartitionKind::Esp, size_mb: usable_mb(disk_mb) };
        layout
    }

    /// Build a preset for a disk. Presets gracefully fall back on small disks.
    pub fn preset(preset: LayoutPreset, disk_mb: u32) -> Self {
        let usable = usable_mb(disk_mb);
        let mut layout = Self::single(disk_mb);
        match preset {
            LayoutPreset::Single => {}
            LayoutPreset::Standard => {
                if usable >= 64 + MIN_PART_MB {
                    layout.count = 2;
                    layout.parts[0] = PartitionSpec { kind: PartitionKind::Esp, size_mb: 64 };
                    layout.parts[1] = PartitionSpec { kind: PartitionKind::Data, size_mb: usable - 64 };
                }
            }
            LayoutPreset::Safe => {
                if usable >= 64 + 64 + MIN_PART_MB {
                    layout.count = 3;
                    layout.parts[0] = PartitionSpec { kind: PartitionKind::Esp, size_mb: 64 };
                    layout.parts[1] = PartitionSpec { kind: PartitionKind::Recovery, size_mb: 64 };
                    layout.parts[2] = PartitionSpec { kind: PartitionKind::Data, size_mb: usable - 128 };
                } else if usable >= 64 + MIN_PART_MB {
                    layout.count = 2;
                    layout.parts[0] = PartitionSpec { kind: PartitionKind::Esp, size_mb: 64 };
                    layout.parts[1] = PartitionSpec { kind: PartitionKind::Data, size_mb: usable - 64 };
                }
            }
        }
        layout
    }

    pub fn total_mb(&self) -> u32 {
        let mut sum = 0u32;
        for i in 0..self.count.min(MAX_PARTITIONS) {
            sum = sum.saturating_add(self.parts[i].size_mb);
        }
        sum
    }

    pub fn free_mb(&self, disk_mb: u32) -> u32 {
        usable_mb(disk_mb).saturating_sub(self.total_mb())
    }

    pub fn has_kind(&self, kind: PartitionKind) -> bool {
        self.parts[..self.count.min(MAX_PARTITIONS)].iter().any(|p| p.kind == kind)
    }

    /// 1-based ordinal of a DATA partition among all DATA partitions.
    pub fn data_ordinal(&self, idx: usize) -> u32 {
        let mut n = 0u32;
        for i in 0..idx.min(self.count) {
            if self.parts[i].kind == PartitionKind::Data {
                n += 1;
            }
        }
        n + 1
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.count == 0 || self.count > MAX_PARTITIONS {
            return Err("Invalid partition count");
        }
        if self.parts[0].kind != PartitionKind::Esp {
            return Err("First partition must be EFI System Partition");
        }
        let mut recovery = 0u32;
        for i in 0..self.count {
            let p = self.parts[i];
            if p.size_mb < MIN_PART_MB {
                return Err("Partition too small (minimum 44 MiB)");
            }
            if i > 0 && p.kind == PartitionKind::Esp {
                return Err("Only one EFI System Partition is allowed");
            }
            if p.kind == PartitionKind::Recovery {
                recovery += 1;
                if recovery > 1 {
                    return Err("Only one recovery partition is allowed");
                }
            }
        }
        Ok(())
    }

    /// Resize a partition; refuses to shrink below 44 MiB or grow past usable space.
    pub fn resize(&mut self, idx: usize, new_size_mb: u32, disk_mb: u32) -> bool {
        if idx >= self.count || new_size_mb < MIN_PART_MB {
            return false;
        }
        let others = self.total_mb().saturating_sub(self.parts[idx].size_mb);
        if others.saturating_add(new_size_mb) > usable_mb(disk_mb) {
            return false;
        }
        self.parts[idx].size_mb = new_size_mb;
        true
    }

    /// Add a DATA partition at the end or a RECOVERY partition right after ESP.
    pub fn add(&mut self, kind: PartitionKind, size_mb: u32, disk_mb: u32) -> Option<usize> {
        if kind == PartitionKind::Esp || self.count == 0 || self.count >= MAX_PARTITIONS {
            return None;
        }
        if size_mb < MIN_PART_MB || self.total_mb().saturating_add(size_mb) > usable_mb(disk_mb) {
            return None;
        }
        if kind == PartitionKind::Recovery && self.has_kind(PartitionKind::Recovery) {
            return None;
        }
        let idx = if kind == PartitionKind::Recovery { 1 } else { self.count };
        let mut i = self.count;
        while i > idx {
            self.parts[i] = self.parts[i - 1];
            i -= 1;
        }
        self.parts[idx] = PartitionSpec { kind, size_mb };
        self.count += 1;
        Some(idx)
    }

    /// Add a partition like [`Self::add`], first reclaiming space from the
    /// largest partitions (never below `MIN_PART_MB`) when the disk is full.
    /// Tries `preferred_mb`, then 44 MiB. Returns the index of the new entry.
    pub fn add_smart(&mut self, kind: PartitionKind, preferred_mb: u32, disk_mb: u32) -> Option<usize> {
        if kind == PartitionKind::Esp || self.count == 0 || self.count >= MAX_PARTITIONS {
            return None;
        }
        if kind == PartitionKind::Recovery && self.has_kind(PartitionKind::Recovery) {
            return None;
        }
        let usable = usable_mb(disk_mb);
        for want in [preferred_mb.max(MIN_PART_MB), MIN_PART_MB] {
            let mut trial = *self;
            let need = trial.total_mb().saturating_add(want);
            if need > usable {
                let mut excess = need - usable;
                while excess > 0 {
                    let mut best = usize::MAX;
                    let mut best_surplus = 0u32;
                    for i in 0..trial.count {
                        let surplus = trial.parts[i].size_mb.saturating_sub(MIN_PART_MB);
                        if surplus > best_surplus {
                            best_surplus = surplus;
                            best = i;
                        }
                    }
                    if best == usize::MAX {
                        break;
                    }
                    let take = excess.min(best_surplus);
                    trial.parts[best].size_mb -= take;
                    excess -= take;
                }
                if excess > 0 {
                    continue;
                }
            }
            if trial.add(kind, want, disk_mb).is_some() {
                *self = trial;
                return Some(if kind == PartitionKind::Recovery { 1 } else { self.count - 1 });
            }
        }
        None
    }

    /// Remove a non-ESP partition (ESP always stays).
    pub fn remove(&mut self, idx: usize) -> bool {
        if idx == 0 || idx >= self.count {
            return false;
        }
        for i in idx..self.count - 1 {
            self.parts[i] = self.parts[i + 1];
        }
        self.count -= 1;
        true
    }

    /// Shrink/drop trailing partitions until the layout fits a smaller disk.
    pub fn fit_to_disk(&mut self, disk_mb: u32) {
        let usable = usable_mb(disk_mb);
        if self.count == 0 || self.parts[0].kind != PartitionKind::Esp {
            *self = Self::single(disk_mb);
            return;
        }
        if self.count > MAX_PARTITIONS {
            self.count = MAX_PARTITIONS;
        }
        for i in 0..self.count {
            if self.parts[i].size_mb < MIN_PART_MB {
                self.parts[i].size_mb = MIN_PART_MB;
            }
        }
        loop {
            let total = self.total_mb();
            if total <= usable {
                break;
            }
            let last = self.count - 1;
            if self.count > 1 && self.parts[last].size_mb <= MIN_PART_MB {
                self.count -= 1;
            } else if self.parts[last].size_mb > MIN_PART_MB {
                let excess = total - usable;
                let reducible = self.parts[last].size_mb - MIN_PART_MB;
                self.parts[last].size_mb -= excess.min(reducible);
            } else {
                // Single ESP larger than the whole disk.
                self.parts[0].size_mb = usable;
                break;
            }
        }
        // Keep the layout valid if the original layout had duplicate ESP/RECOVERY entries.
        if self.validate().is_err() {
            *self = Self::single(disk_mb);
        }
    }

    /// Resolve the layout into exact LBA ranges and validated FAT32 geometries.
    pub fn resolve(&self, total_sectors: u64) -> Result<ResolvedLayout, &'static str> {
        self.validate()?;
        if total_sectors < ALIGN_SECTORS + MIN_FAT32_SECTORS + GPT_LAST_RESERVED {
            return Err("Disk too small for a FAT32 EFI System Partition");
        }
        let last_usable = total_sectors - GPT_LAST_RESERVED;
        let mut out = ResolvedLayout::empty();
        out.count = self.count;
        let mut cursor = ALIGN_SECTORS;
        let mut data_ord = 0u32;
        for i in 0..self.count {
            let p = self.parts[i];
            let start = cursor.div_ceil(ALIGN_SECTORS) * ALIGN_SECTORS;
            if start < GPT_FIRST_USABLE {
                return Err("GPT first usable LBA violated");
            }
            let sectors = p.size_mb as u64 * ALIGN_SECTORS;
            if sectors == 0 {
                return Err("Empty partition");
            }
            let end = start.checked_add(sectors - 1).ok_or("Partition size overflow")?;
            if end > last_usable {
                return Err("Partition layout does not fit on disk");
            }
            let layout = Fat32Layout::compute_region(start, sectors)?;
            if p.kind == PartitionKind::Data {
                data_ord += 1;
            }
            out.parts[i] = ResolvedPart {
                kind: p.kind,
                size_mb: p.size_mb,
                layout,
                data_ordinal: if p.kind == PartitionKind::Data { data_ord } else { 0 },
            };
            cursor = end + 1;
            out.used_mb = out.used_mb.saturating_add(p.size_mb);
            out.last_used_lba = end;
        }
        out.free_mb = usable_mb_from_sectors(total_sectors).saturating_sub(out.used_mb);
        Ok(out)
    }
}

#[derive(Clone, Copy)]
pub struct ResolvedPart {
    pub kind: PartitionKind,
    pub size_mb: u32,
    pub layout: Fat32Layout,
    pub data_ordinal: u32,
}

const EMPTY_RESOLVED_PART: ResolvedPart = ResolvedPart {
    kind: PartitionKind::Data,
    size_mb: 0,
    layout: Fat32Layout {
        esp_start: 0,
        esp_sectors: 0,
        sectors_per_cluster: 0,
        fat_sectors: 0,
        data_start_rel: 0,
        total_clusters: 0,
    },
    data_ordinal: 0,
};

#[derive(Clone, Copy)]
pub struct ResolvedLayout {
    pub parts: [ResolvedPart; MAX_PARTITIONS],
    pub count: usize,
    pub used_mb: u32,
    pub free_mb: u32,
    pub last_used_lba: u64,
}

impl ResolvedLayout {
    fn empty() -> Self {
        Self {
            parts: [EMPTY_RESOLVED_PART; MAX_PARTITIONS],
            count: 0,
            used_mb: 0,
            free_mb: 0,
            last_used_lba: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// GPT inspection helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GptHeader {
    pub first_usable_lba: u64,
    pub last_usable_lba: u64,
    pub entries_lba: u64,
    pub num_entries: u32,
    pub entry_size: u32,
}

fn le_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn le_u64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off], b[off + 1], b[off + 2], b[off + 3], b[off + 4], b[off + 5], b[off + 6], b[off + 7],
    ])
}

/// Parse and CRC-check a GPT header sector.
pub fn parse_gpt_header(sec: &[u8; SECTOR_SIZE]) -> Option<GptHeader> {
    if &sec[0..8] != b"EFI PART" {
        return None;
    }
    let hdr_size = le_u32(sec, 12) as usize;
    if !(92..=SECTOR_SIZE).contains(&hdr_size) {
        return None;
    }
    let stored = le_u32(sec, 16);
    let mut tmp = *sec;
    tmp[16..20].fill(0);
    if crc32(&tmp[..hdr_size]) != stored {
        return None;
    }
    let entries_lba = le_u64(sec, 72);
    let num_entries = le_u32(sec, 80);
    let entry_size = le_u32(sec, 84);
    if entries_lba == 0 || num_entries == 0 || num_entries > 1024 {
        return None;
    }
    if entry_size < 128 || 512 % entry_size != 0 {
        return None;
    }
    Some(GptHeader {
        first_usable_lba: le_u64(sec, 40),
        last_usable_lba: le_u64(sec, 48),
        entries_lba,
        num_entries,
        entry_size,
    })
}

#[derive(Clone, Copy, Debug)]
pub struct GptInfo {
    pub partition_count: u32,
    pub first_usable_lba: u64,
    pub last_usable_lba: u64,
}

/// Read + validate a GPT header and count used entries via a sector reader.
pub fn read_gpt_info(
    mut read: impl FnMut(u64, &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str>,
) -> Option<GptInfo> {
    let mut sec = [0u8; SECTOR_SIZE];
    read(1, &mut sec).ok()?;
    let hdr = parse_gpt_header(&sec)?;
    let per_sector = (SECTOR_SIZE as u32) / hdr.entry_size;
    let mut count = 0u32;
    let mut cached_lba = u64::MAX;
    let limit = hdr.num_entries.min(128);
    for idx in 0..limit {
        let lba = hdr.entries_lba + (idx / per_sector) as u64;
        if lba != cached_lba {
            read(lba, &mut sec).ok()?;
            cached_lba = lba;
        }
        let off = ((idx % per_sector) * hdr.entry_size) as usize;
        if sec[off..off + 16].iter().any(|&b| b != 0) {
            count += 1;
        }
    }
    Some(GptInfo {
        partition_count: count,
        first_usable_lba: hdr.first_usable_lba,
        last_usable_lba: hdr.last_usable_lba,
    })
}

// ---------------------------------------------------------------------------
// FAT32 geometry & low-level writer helpers
// ---------------------------------------------------------------------------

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
        if part_sectors < MIN_FAT32_SECTORS {
            return Err("Partition too small for FAT32 (need >= 40 MiB)");
        }
        if part_sectors > u32::MAX as u64 {
            return Err("Partition too large for FAT32 (max 2 TiB)");
        }
        let spc: u32 = if part_sectors < 262_144 {
            1
        } else if part_sectors < 524_288 {
            2
        } else if part_sectors < 1_048_576 {
            4
        } else if part_sectors < 2_097_152 {
            8
        } else if part_sectors < 4_194_304 {
            16
        } else if part_sectors < 8_388_608 {
            32
        } else {
            64
        };

        let mut fat_sectors = 1024u64;
        loop {
            let overhead = RESERVED_SECTORS as u64 + NUM_FATS as u64 * fat_sectors;
            if overhead >= part_sectors {
                return Err("FAT32 geometry invalid");
            }
            let data_sectors = part_sectors - overhead;
            let total_clusters = data_sectors / spc as u64;
            let needed = (total_clusters + 2).div_ceil(128);
            if needed <= fat_sectors && fat_sectors - needed <= 8 {
                if total_clusters < 65_525 {
                    return Err("Partition has fewer than 65525 clusters (not valid FAT32)");
                }
                if total_clusters > 0x0FFF_FFF5u64 {
                    return Err("Partition too large for FAT32 cluster table");
                }
                return Ok(Self {
                    esp_start: start_lba,
                    esp_sectors: part_sectors,
                    sectors_per_cluster: spc,
                    fat_sectors: fat_sectors as u32,
                    data_start_rel: (RESERVED_SECTORS as u64 + NUM_FATS as u64 * fat_sectors) as u32,
                    total_clusters: total_clusters as u32,
                });
            }
            fat_sectors = needed;
        }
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
    pub layout: &'a DiskLayout,
    pub full_verify: bool,
}

#[derive(Clone, Copy)]
pub struct InstalledPartition {
    pub kind: PartitionKind,
    pub start_lba: u64,
    pub end_lba: u64,
    pub size_mb: u32,
}

impl InstalledPartition {
    pub const fn empty() -> Self {
        Self { kind: PartitionKind::Esp, start_lba: 0, end_lba: 0, size_mb: 0 }
    }
}

pub struct InstallStats {
    pub esp_mb: u32,
    pub data_mb: u32,
    pub recovery_mb: u32,
    pub clusters: u32,
    pub bootloader_bytes: usize,
    pub kernel_bytes: usize,
    pub cfg_bytes: usize,
    pub gpt_crc32: u32,
    pub partition_count: u32,
    pub parts: [InstalledPartition; MAX_PARTITIONS],
    pub free_mb: u32,
}

impl InstallStats {
    pub fn empty() -> Self {
        Self {
            esp_mb: 0,
            data_mb: 0,
            recovery_mb: 0,
            clusters: 0,
            bootloader_bytes: 0,
            kernel_bytes: 0,
            cfg_bytes: 0,
            gpt_crc32: 0,
            partition_count: 0,
            parts: [InstalledPartition::empty(); MAX_PARTITIONS],
            free_mb: 0,
        }
    }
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
    dst: &mut [u8; SECTOR_SIZE],
    slot: usize,
    type_guid: &[u8; 16],
    part_guid: &[u8; 16],
    start: u64,
    end: u64,
    name: &str,
) {
    let off = slot * GPT_ENTRY_SIZE as usize;
    dst[off..off + 16].copy_from_slice(type_guid);
    dst[off + 16..off + 32].copy_from_slice(part_guid);
    put_u64(dst, off + 32, start);
    put_u64(dst, off + 40, end);
    put_u64(dst, off + 48, 0);
    for (i, ch) in name.chars().take(36).enumerate() {
        put_u16(dst, off + 56 + i * 2, ch as u16);
    }
}

fn partition_guid_for(kind: PartitionKind, data_ordinal: u32) -> [u8; 16] {
    match kind {
        PartitionKind::Esp => ESP_PART_GUID,
        PartitionKind::Recovery => RECOVERY_PART_GUID,
        PartitionKind::Data => {
            if data_ordinal <= 1 {
                DATA_PART_GUID
            } else {
                let mut g = DATA_PART_GUID;
                g[15] = 0x30u8.wrapping_add(data_ordinal as u8);
                g
            }
        }
    }
}

fn gpt_partition_name(kind: PartitionKind, data_ordinal: u32) -> [u8; 24] {
    let mut buf = [0u8; 24];
    let mut w = BufWriter::new(&mut buf);
    match kind {
        PartitionKind::Esp => w.str("KRABOS ESP"),
        PartitionKind::Recovery => w.str("KRAB RECOVERY"),
        PartitionKind::Data => {
            w.str("KRAB DATA");
            if data_ordinal > 1 {
                w.byte(b' ');
                w.u32(data_ordinal);
            }
        }
    }
    buf
}

fn fat_label(kind: PartitionKind, data_ordinal: u32) -> [u8; 11] {
    let mut label = [b' '; 11];
    match kind {
        PartitionKind::Esp => label.copy_from_slice(b"KRABOS_ESP "),
        PartitionKind::Recovery => label.copy_from_slice(b"KRAB_REC   "),
        PartitionKind::Data => {
            label[..9].copy_from_slice(b"KRAB_DATA");
            if data_ordinal > 1 {
                if data_ordinal < 10 {
                    label[9] = b'0' + data_ordinal as u8;
                } else {
                    label[9] = b'0' + (data_ordinal / 10) as u8;
                    label[10] = b'0' + (data_ordinal % 10) as u8;
                }
            }
        }
    }
    label
}

fn write_dir_entry(buf: &mut [u8], slot: usize, name83: &[u8; 11], attr: u8, cluster: u32, size: u32) {
    let off = slot * 32;
    buf[off..off + 11].copy_from_slice(name83);
    buf[off + 11] = attr;
    put_u16(buf, off + 20, (cluster >> 16) as u16);
    put_u16(buf, off + 26, (cluster & 0xFFFF) as u16);
    put_u32(buf, off + 28, size);
}

fn lfn_checksum(short83: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &b in short83 {
        sum = ((sum & 1) << 7).wrapping_add(sum >> 1).wrapping_add(b);
    }
    sum
}

/// Write one VFAT long-name entry at `slot` (ASCII names <= 12 chars) + its 8.3 entry at `slot + 1`.
fn write_lfn_dir_entry(
    buf: &mut [u8],
    slot: usize,
    long_name: &str,
    short83: &[u8; 11],
    attr: u8,
    cluster: u32,
    size: u32,
) {
    let mut chars = [0xFFFFu16; 13];
    let nb = long_name.as_bytes();
    let n = nb.len().min(12);
    for i in 0..n {
        chars[i] = nb[i] as u16;
    }
    chars[n] = 0;
    let off = slot * 32;
    buf[off..off + 32].fill(0);
    buf[off] = 0x41; // last and only LFN entry
    for j in 0..5 {
        buf[off + 1 + j * 2..off + 3 + j * 2].copy_from_slice(&chars[j].to_le_bytes());
    }
    buf[off + 11] = 0x0F;
    buf[off + 12] = 0;
    buf[off + 13] = lfn_checksum(short83);
    for j in 0..6 {
        buf[off + 14 + j * 2..off + 16 + j * 2].copy_from_slice(&chars[5 + j].to_le_bytes());
    }
    for j in 0..2 {
        buf[off + 28 + j * 2..off + 30 + j * 2].copy_from_slice(&chars[11 + j].to_le_bytes());
    }
    write_dir_entry(buf, slot + 1, short83, attr, cluster, size);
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

fn zero_fat32_tables(
    dev: &mut impl BlockDevice,
    layout: &Fat32Layout,
    zero_sec: &[u8; SECTOR_SIZE],
) -> Result<(), &'static str> {
    for s in 0..RESERVED_SECTORS {
        dev.write_sector(layout.esp_start + s as u64, zero_sec)?;
    }
    let fat_secs = layout.fat_sectors * NUM_FATS;
    for s in 0..fat_secs {
        dev.write_sector(layout.esp_start + RESERVED_SECTORS as u64 + s as u64, zero_sec)?;
    }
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

// ---------------------------------------------------------------------------
// Per-partition installers
// ---------------------------------------------------------------------------

fn install_esp_partition(
    dev: &mut impl BlockDevice,
    esp_layout: &Fat32Layout,
    payload: &InstallPayload<'_>,
    cfg_buf: &[u8],
    zero_sec: &[u8; SECTOR_SIZE],
    progress: &mut impl FnMut(usize, &'static str),
) -> Result<u32, &'static str> {
    // Format FAT32 tables
    for s in 0..RESERVED_SECTORS {
        dev.write_sector(esp_layout.esp_start + s as u64, zero_sec)?;
    }
    let esp_fat_secs = esp_layout.fat_sectors * NUM_FATS;
    for s in 0..esp_fat_secs {
        dev.write_sector(esp_layout.esp_start + RESERVED_SECTORS as u64 + s as u64, zero_sec)?;
        if s % 256 == 0 {
            let p = 20 + (s as usize * 8) / (esp_fat_secs as usize).max(1);
            progress(p, "Formatting FAT32 ESP tables...");
        }
    }

    progress(30, "Installing KrabOS UEFI bootloader...");
    // Fixed directory clusters: 2=\ (root), 3=\EFI, 4=\EFI\BOOT, 5=\System, 6=\ProgramFiles, 7=\User
    let mut next_cluster = 8u32;
    let boot_cluster = next_cluster;
    let boot_clusters = write_cluster_data(dev, esp_layout, boot_cluster, payload.bootloader_efi)?;
    next_cluster += boot_clusters;

    progress(42, "Installing KrabOS 0.6 Aurora kernel...");
    let kernel_cluster = next_cluster;
    let kernel_clusters = write_cluster_data(dev, esp_layout, kernel_cluster, payload.kernel_bin)?;
    next_cluster += kernel_clusters;

    let cfg_cluster = next_cluster;
    let cfg_clusters = write_cluster_data(dev, esp_layout, cfg_cluster, cfg_buf)?;
    next_cluster += cfg_clusters;

    let readme_cluster = next_cluster;
    let readme_clusters = write_cluster_data(dev, esp_layout, readme_cluster, payload.readme)?;
    next_cluster += readme_clusters;

    let mut demo_buf = [0u8; 512];
    let demo_len = crate::kbg::KbgGame::demo_platformer().serialize(&mut demo_buf)?;
    let demo_cluster = next_cluster;
    let demo_clusters = write_cluster_data(dev, esp_layout, demo_cluster, &demo_buf[..demo_len])?;
    next_cluster += demo_clusters;

    let mut vg_buf = [0u8; 512];
    let vg_len = crate::kbg::KbgGame::voltgrid_level().serialize(&mut vg_buf)?;
    let vg_cluster = next_cluster;
    let vg_clusters = write_cluster_data(dev, esp_layout, vg_cluster, &vg_buf[..vg_len])?;
    next_cluster += vg_clusters;

    let notes_data = b"Welcome to KrabOS 0.6 Aurora!\r\nC:\\User is your home folder - save your notes here.\r\n";
    let notes_cluster = next_cluster;
    let notes_clusters = write_cluster_data(dev, esp_layout, notes_cluster, notes_data)?;
    next_cluster += notes_clusters;

    // Directory entries
    let mut dir = [0u8; SECTOR_SIZE];
    write_dir_entry(&mut dir, 0, b"KRABOS_ESP ", 0x08, 0, 0);
    write_dir_entry(&mut dir, 1, b"EFI        ", 0x10, 3, 0);
    write_dir_entry(&mut dir, 2, b"SYSTEM     ", 0x10, 5, 0);
    write_lfn_dir_entry(&mut dir, 3, "ProgramFiles", b"PROGRA~1   ", 0x10, 6, 0);
    write_dir_entry(&mut dir, 5, b"USER       ", 0x10, 7, 0);
    write_cluster_data(dev, esp_layout, 2, &dir)?;

    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 3, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 0, 0);
    write_dir_entry(&mut dir, 2, b"BOOT       ", 0x10, 4, 0);
    write_cluster_data(dev, esp_layout, 3, &dir)?;

    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 4, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 3, 0);
    write_dir_entry(&mut dir, 2, b"BOOTX64 EFI", 0x20, boot_cluster, payload.bootloader_efi.len() as u32);
    write_cluster_data(dev, esp_layout, 4, &dir)?;

    // \System - OS core
    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 5, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 0, 0);
    write_dir_entry(&mut dir, 2, b"KERNEL  BIN", 0x20, kernel_cluster, payload.kernel_bin.len() as u32);
    write_dir_entry(&mut dir, 3, b"OS      CFG", 0x20, cfg_cluster, cfg_buf.len() as u32);
    write_cluster_data(dev, esp_layout, 5, &dir)?;

    // \ProgramFiles - readme + bundled apps/games
    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 6, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 0, 0);
    write_dir_entry(&mut dir, 2, b"README  TXT", 0x20, readme_cluster, payload.readme.len() as u32);
    write_dir_entry(&mut dir, 3, b"DEMO    KBG", 0x20, demo_cluster, demo_len as u32);
    write_dir_entry(&mut dir, 4, b"VOLTGRIDKBG", 0x20, vg_cluster, vg_len as u32);
    write_cluster_data(dev, esp_layout, 6, &dir)?;

    // \User - home folder
    dir.fill(0);
    write_dir_entry(&mut dir, 0, b".          ", 0x10, 7, 0);
    write_dir_entry(&mut dir, 1, b"..         ", 0x10, 0, 0);
    write_dir_entry(&mut dir, 2, b"NOTES   TXT", 0x20, notes_cluster, notes_data.len() as u32);
    write_cluster_data(dev, esp_layout, 7, &dir)?;

    let mut fat_cache = [0u8; SECTOR_SIZE];
    let mut cached_sec: Option<u32> = None;
    set_fat_entry(dev, esp_layout, &mut fat_cache, &mut cached_sec, 0, 0x0FFF_FFF8)?;
    set_fat_entry(dev, esp_layout, &mut fat_cache, &mut cached_sec, 1, 0x0FFF_FFFF)?;
    for c in 2..=7u32 {
        link_chain(dev, esp_layout, &mut fat_cache, &mut cached_sec, c, 1)?;
    }
    link_chain(dev, esp_layout, &mut fat_cache, &mut cached_sec, boot_cluster, boot_clusters)?;
    link_chain(dev, esp_layout, &mut fat_cache, &mut cached_sec, kernel_cluster, kernel_clusters)?;
    link_chain(dev, esp_layout, &mut fat_cache, &mut cached_sec, cfg_cluster, cfg_clusters)?;
    link_chain(dev, esp_layout, &mut fat_cache, &mut cached_sec, readme_cluster, readme_clusters)?;
    link_chain(dev, esp_layout, &mut fat_cache, &mut cached_sec, demo_cluster, demo_clusters)?;
    link_chain(dev, esp_layout, &mut fat_cache, &mut cached_sec, vg_cluster, vg_clusters)?;
    link_chain(dev, esp_layout, &mut fat_cache, &mut cached_sec, notes_cluster, notes_clusters)?;
    flush_fat_cache(dev, esp_layout, &mut fat_cache, &mut cached_sec)?;
    write_fat32_headers(dev, esp_layout, b"KRABOS_ESP ", 0x4B52_4142, next_cluster - 2, next_cluster)?;
    Ok(kernel_cluster)
}

fn install_data_partition(
    dev: &mut impl BlockDevice,
    layout: &Fat32Layout,
    ordinal: u32,
    zero_sec: &[u8; SECTOR_SIZE],
) -> Result<(), &'static str> {
    zero_fat32_tables(dev, layout, zero_sec)?;
    let welcome = b"KrabOS 0.6 Aurora user data partition (FAT32)\r\nCopy files here from Windows, Linux or KrabOS.\r\n";
    let welcome_cluster = 3u32;
    let wc = write_cluster_data(dev, layout, welcome_cluster, welcome)?;

    let label = fat_label(PartitionKind::Data, ordinal);
    let mut dir = [0u8; SECTOR_SIZE];
    write_dir_entry(&mut dir, 0, &label, 0x08, 0, 0);
    write_dir_entry(&mut dir, 1, b"WELCOME TXT", 0x20, welcome_cluster, welcome.len() as u32);
    write_cluster_data(dev, layout, 2, &dir)?;

    let mut fat_cache = [0u8; SECTOR_SIZE];
    let mut cached_sec: Option<u32> = None;
    set_fat_entry(dev, layout, &mut fat_cache, &mut cached_sec, 0, 0x0FFF_FFF8)?;
    set_fat_entry(dev, layout, &mut fat_cache, &mut cached_sec, 1, 0x0FFF_FFFF)?;
    link_chain(dev, layout, &mut fat_cache, &mut cached_sec, 2, 1)?;
    link_chain(dev, layout, &mut fat_cache, &mut cached_sec, welcome_cluster, wc)?;
    flush_fat_cache(dev, layout, &mut fat_cache, &mut cached_sec)?;
    let serial = 0x4B52_4400u32.wrapping_add(ordinal);
    write_fat32_headers(dev, layout, &label, serial, 1 + wc, 3 + wc)?;
    Ok(())
}

fn install_recovery_partition(
    dev: &mut impl BlockDevice,
    layout: &Fat32Layout,
    payload: &InstallPayload<'_>,
    cfg_buf: &[u8],
    zero_sec: &[u8; SECTOR_SIZE],
) -> Result<(), &'static str> {
    zero_fat32_tables(dev, layout, zero_sec)?;
    let recovery_txt = b"KrabOS 0.6 Aurora recovery partition\r\n\
Backup copies: BOOTX64.EFI, KERNEL.BIN, OS.CFG.\r\n\
Restore by copying them to \\EFI\\BOOT and \\System on the ESP (C:).\r\n";

    let mut next_cluster = 3u32;
    let boot_cluster = next_cluster;
    let boot_clusters = write_cluster_data(dev, layout, boot_cluster, payload.bootloader_efi)?;
    next_cluster += boot_clusters;

    let kernel_cluster = next_cluster;
    let kernel_clusters = write_cluster_data(dev, layout, kernel_cluster, payload.kernel_bin)?;
    next_cluster += kernel_clusters;

    let cfg_cluster = next_cluster;
    let cfg_clusters = write_cluster_data(dev, layout, cfg_cluster, cfg_buf)?;
    next_cluster += cfg_clusters;

    let text_cluster = next_cluster;
    let text_clusters = write_cluster_data(dev, layout, text_cluster, recovery_txt)?;
    next_cluster += text_clusters;

    let mut dir = [0u8; SECTOR_SIZE];
    write_dir_entry(&mut dir, 0, b"KRAB_REC   ", 0x08, 0, 0);
    write_dir_entry(&mut dir, 1, b"BOOTX64 EFI", 0x20, boot_cluster, payload.bootloader_efi.len() as u32);
    write_dir_entry(&mut dir, 2, b"KERNEL  BIN", 0x20, kernel_cluster, payload.kernel_bin.len() as u32);
    write_dir_entry(&mut dir, 3, b"OS      CFG", 0x20, cfg_cluster, cfg_buf.len() as u32);
    write_dir_entry(&mut dir, 4, b"RECOVERYTXT", 0x20, text_cluster, recovery_txt.len() as u32);
    write_cluster_data(dev, layout, 2, &dir)?;

    let mut fat_cache = [0u8; SECTOR_SIZE];
    let mut cached_sec: Option<u32> = None;
    set_fat_entry(dev, layout, &mut fat_cache, &mut cached_sec, 0, 0x0FFF_FFF8)?;
    set_fat_entry(dev, layout, &mut fat_cache, &mut cached_sec, 1, 0x0FFF_FFFF)?;
    link_chain(dev, layout, &mut fat_cache, &mut cached_sec, 2, 1)?;
    link_chain(dev, layout, &mut fat_cache, &mut cached_sec, boot_cluster, boot_clusters)?;
    link_chain(dev, layout, &mut fat_cache, &mut cached_sec, kernel_cluster, kernel_clusters)?;
    link_chain(dev, layout, &mut fat_cache, &mut cached_sec, cfg_cluster, cfg_clusters)?;
    link_chain(dev, layout, &mut fat_cache, &mut cached_sec, text_cluster, text_clusters)?;
    flush_fat_cache(dev, layout, &mut fat_cache, &mut cached_sec)?;
    write_fat32_headers(dev, layout, b"KRAB_REC   ", 0x4B52_5245, next_cluster - 2, next_cluster)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Installer
// ---------------------------------------------------------------------------

pub fn install_krabos(
    dev: &mut impl BlockDevice,
    payload: &InstallPayload<'_>,
    mut progress: impl FnMut(usize, &'static str),
) -> Result<InstallStats, &'static str> {
    let total_sectors = dev.total_sectors();
    let resolved = payload.layout.resolve(total_sectors)?;
    let last_lba = total_sectors - 1;
    let first_usable = GPT_FIRST_USABLE;
    let last_usable = total_sectors - GPT_LAST_RESERVED;

    let mut esp_mb = 0u32;
    let mut data_mb = 0u32;
    let mut recovery_mb = 0u32;
    for i in 0..resolved.count {
        let rp = resolved.parts[i];
        match rp.kind {
            PartitionKind::Esp => esp_mb = esp_mb.saturating_add(rp.size_mb),
            PartitionKind::Data => data_mb = data_mb.saturating_add(rp.size_mb),
            PartitionKind::Recovery => recovery_mb = recovery_mb.saturating_add(rp.size_mb),
        }
    }

    // Finalize config with the real disk layout
    let mut cfg_buf = [0u8; 512];
    let mut final_cfg = *payload.config;
    final_cfg.esp_mb = esp_mb;
    final_cfg.data_part_mb = data_mb;
    final_cfg.recovery_part_mb = recovery_mb;
    final_cfg.partition_count = resolved.count as u32;
    let cfg_len = final_cfg.serialize(&mut cfg_buf);
    let cfg_bytes = &cfg_buf[..cfg_len];

    progress(3, "Writing protective MBR and GPT tables...");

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

    // 2. Partition Entry Array: 128 entries x 128 bytes = 32 sectors, primary + backup
    let mut arr_crc = 0xFFFF_FFFFu32;
    let mut entry_sec = [0u8; SECTOR_SIZE];
    for s in 0..GPT_ENTRY_SECTORS {
        entry_sec.fill(0);
        for slot in 0..4usize {
            let idx = (s as usize) * 4 + slot;
            if idx >= resolved.count {
                break;
            }
            let rp = resolved.parts[idx];
            let name_bytes = gpt_partition_name(rp.kind, rp.data_ordinal);
            let name = core::str::from_utf8(&name_bytes)
                .unwrap_or("")
                .trim_end_matches('\0');
            let pguid = partition_guid_for(rp.kind, rp.data_ordinal);
            write_gpt_entry(
                &mut entry_sec,
                slot,
                rp.kind.type_guid(),
                &pguid,
                rp.layout.esp_start,
                rp.layout.esp_start + rp.layout.esp_sectors - 1,
                name,
            );
        }
        arr_crc = crc32_update(arr_crc, &entry_sec);
        dev.write_sector(2 + s, &entry_sec)?;
        dev.write_sector(total_sectors - 33 + s, &entry_sec)?;
    }
    let arr_crc = arr_crc ^ 0xFFFF_FFFF;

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
    put_u32(&mut gpt_hdr, 80, GPT_ENTRY_COUNT);
    put_u32(&mut gpt_hdr, 84, GPT_ENTRY_SIZE);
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

    progress(16, "GPT partition table written");

    // 4. EFI System Partition (always partition 0)
    let zero_sec = [0u8; SECTOR_SIZE];
    let esp_layout = resolved.parts[0].layout;
    progress(20, "Formatting EFI System Partition (FAT32)...");
    let kernel_cluster = install_esp_partition(dev, &esp_layout, payload, cfg_bytes, &zero_sec, &mut progress)?;
    progress(64, "EFI System Partition ready");

    // 5. Extra partitions: DATA / RECOVERY
    let extra = resolved.count.saturating_sub(1);
    for i in 1..resolved.count {
        let rp = resolved.parts[i];
        let start_pct = 64 + ((i - 1) * 29) / extra;
        let end_pct = 64 + (i * 29) / extra;
        match rp.kind {
            PartitionKind::Data => {
                progress(start_pct + 1, "Formatting KRAB_DATA partition (FAT32)...");
                install_data_partition(dev, &rp.layout, rp.data_ordinal, &zero_sec)?;
            }
            PartitionKind::Recovery => {
                progress(start_pct + 1, "Formatting KRAB_RECOVERY partition (FAT32)...");
                install_recovery_partition(dev, &rp.layout, payload, cfg_bytes, &zero_sec)?;
            }
            PartitionKind::Esp => {}
        }
        progress(end_pct, "Partition formatted");
    }
    progress(94, "All partitions formatted");

    dev.flush()?;

    // 6. Read-back verification
    progress(96, "Verifying GPT headers, CRC32 and kernel...");
    let mut verify = [0u8; SECTOR_SIZE];
    dev.read_sector(0, &mut verify)?;
    if verify[510] != 0x55 || verify[511] != 0xAA || verify[446 + 4] != 0xEE {
        return Err("Verify failed: Protective MBR invalid");
    }
    dev.read_sector(1, &mut verify)?;
    if &verify[0..8] != b"EFI PART" {
        return Err("Verify failed: GPT header missing");
    }
    let stored_crc = le_u32(&verify, 16);
    put_u32(&mut verify, 16, 0);
    if crc32(&verify[..92]) != stored_crc {
        return Err("Verify failed: GPT header CRC32 mismatch");
    }
    // Backup GPT header must be valid as well
    dev.read_sector(last_lba, &mut verify)?;
    if &verify[0..8] != b"EFI PART" {
        return Err("Verify failed: backup GPT header missing");
    }
    let backup_stored = le_u32(&verify, 16);
    put_u32(&mut verify, 16, 0);
    if crc32(&verify[..92]) != backup_stored || le_u64(&verify, 72) != total_sectors - 33 {
        return Err("Verify failed: backup GPT header CRC32 mismatch");
    }
    for i in 0..resolved.count {
        let rp = resolved.parts[i];
        dev.read_sector(rp.layout.esp_start, &mut verify)?;
        if verify[510] != 0x55 || verify[511] != 0xAA || &verify[82..90] != b"FAT32   " {
            return Err("Verify failed: FAT32 partition invalid");
        }
    }
    if payload.full_verify {
        // First bytes of KERNEL.BIN live at its first cluster on the ESP
        dev.read_sector(esp_layout.cluster_lba(kernel_cluster), &mut verify)?;
        let check_len = payload.kernel_bin.len().min(32);
        if verify[..check_len] != payload.kernel_bin[..check_len] {
            return Err("Verify failed: KERNEL.BIN data mismatch");
        }
    }

    progress(100, "Installation complete and verified!");

    let mut stats = InstallStats {
        esp_mb,
        data_mb,
        recovery_mb,
        clusters: esp_layout.total_clusters,
        bootloader_bytes: payload.bootloader_efi.len(),
        kernel_bytes: payload.kernel_bin.len(),
        cfg_bytes: cfg_len,
        gpt_crc32: primary_crc,
        partition_count: resolved.count as u32,
        parts: [InstalledPartition::empty(); MAX_PARTITIONS],
        free_mb: resolved.free_mb,
    };
    for i in 0..resolved.count {
        let rp = resolved.parts[i];
        stats.parts[i] = InstalledPartition {
            kind: rp.kind,
            start_lba: rp.layout.esp_start,
            end_lba: rp.layout.esp_start + rp.layout.esp_sectors - 1,
            size_mb: rp.size_mb,
        };
    }
    Ok(stats)
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use crate::config::AccentTheme;
    use crate::fat32::Fat32Fs;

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

    fn read_gpt_entries(disk: &MemDisk) -> std::vec::Vec<([u8; 16], u64, u64, std::string::String)> {
        let mut out = std::vec::Vec::new();
        for i in 0..MAX_PARTITIONS {
            let sec_off = (2 + i / 4) * SECTOR_SIZE;
            let off = i % 4 * 128;
            let ty: [u8; 16] = disk.0[sec_off + off..sec_off + off + 16].try_into().unwrap();
            if ty.iter().all(|&b| b == 0) {
                continue;
            }
            let start = u64::from_le_bytes(disk.0[sec_off + off + 32..sec_off + off + 40].try_into().unwrap());
            let end = u64::from_le_bytes(disk.0[sec_off + off + 40..sec_off + off + 48].try_into().unwrap());
            let mut name = std::string::String::new();
            for k in 0..36 {
                let ch = u16::from_le_bytes(
                    disk.0[sec_off + off + 56 + k * 2..sec_off + off + 58 + k * 2].try_into().unwrap(),
                );
                if ch == 0 {
                    break;
                }
                name.push(char::from_u32(ch as u32).unwrap());
            }
            out.push((ty, start, end, name));
        }
        out
    }

    fn test_payload<'a>(layout: &'a DiskLayout, cfg: &'a OsConfig) -> InstallPayload<'a> {
        InstallPayload {
            bootloader_efi: b"MZ_BOOT_EFI_PAYLOAD",
            kernel_bin: b"\x7FELF_KRABOS_KERNEL_PAYLOAD_0123456789",
            config: cfg,
            readme: b"Hello KrabOS 0.6!\n",
            layout,
            full_verify: true,
        }
    }

    #[test]
    fn presets_and_fit_rules() {
        let single = DiskLayout::preset(LayoutPreset::Single, 256);
        assert_eq!(single.count, 1);
        assert_eq!(single.parts[0].kind, PartitionKind::Esp);
        assert_eq!(single.parts[0].size_mb, 254);

        let std_layout = DiskLayout::preset(LayoutPreset::Standard, 256);
        assert_eq!(std_layout.count, 2);
        assert_eq!(std_layout.parts[0], PartitionSpec { kind: PartitionKind::Esp, size_mb: 64 });
        assert_eq!(std_layout.parts[1], PartitionSpec { kind: PartitionKind::Data, size_mb: 190 });
        assert_eq!(std_layout.free_mb(256), 0);

        let safe = DiskLayout::preset(LayoutPreset::Safe, 256);
        assert_eq!(safe.count, 3);
        assert_eq!(safe.parts[0].size_mb, 64);
        assert_eq!(safe.parts[1], PartitionSpec { kind: PartitionKind::Recovery, size_mb: 64 });
        assert_eq!(safe.parts[2], PartitionSpec { kind: PartitionKind::Data, size_mb: 126 });

        // Small disk: Standard/Safe fall back to fewer partitions
        let small = DiskLayout::preset(LayoutPreset::Standard, 96);
        assert_eq!(small.count, 1);
        assert_eq!(small.parts[0].size_mb, 94);
        let small_safe = DiskLayout::preset(LayoutPreset::Safe, 120);
        assert_eq!(small_safe.count, 2);
        assert_eq!(small_safe.parts[0].size_mb, 64);
        assert_eq!(small_safe.parts[1].size_mb, 54);

        // Edit API: shrink DATA, add RECOVERY + another DATA, remove
        let mut layout = std_layout;
        assert!(!layout.resize(1, 40, 256));
        assert!(layout.resize(1, 120, 256));
        assert_eq!(layout.free_mb(256), 70);
        let rec = layout.add(PartitionKind::Recovery, 64, 256).unwrap();
        assert_eq!(rec, 1);
        assert_eq!(layout.count, 3);
        assert_eq!(layout.parts[1].kind, PartitionKind::Recovery);
        assert!(layout.add(PartitionKind::Recovery, 44, 256).is_none());
        assert!(layout.add(PartitionKind::Data, 10, 256).is_none());
        assert!(layout.remove(0) == false);
        assert!(layout.remove(2) == true);

        // Fit to a smaller disk shrinks and drops trailing partitions
        let mut big = DiskLayout::preset(LayoutPreset::Safe, 1024);
        big.fit_to_disk(200);
        assert!(big.total_mb() <= usable_mb(200));
        assert!(big.resolve(200 * 2048).is_ok());

        // Smart add reclaims space from the largest partition
        let mut full = DiskLayout::preset(LayoutPreset::Standard, 256);
        assert_eq!(full.free_mb(256), 0);
        let idx = full.add_smart(PartitionKind::Recovery, 64, 256).unwrap();
        assert_eq!(idx, 1);
        assert_eq!(full.count, 3);
        assert_eq!(full.parts[0].size_mb, 64);
        assert_eq!(full.parts[1], PartitionSpec { kind: PartitionKind::Recovery, size_mb: 64 });
        assert_eq!(full.parts[2].size_mb, 126);
        assert!(full.add_smart(PartitionKind::Recovery, 64, 256).is_none());
        assert_eq!(full.add_smart(PartitionKind::Data, 64, 256), Some(3));
        assert_eq!(full.parts[2].size_mb, 62);
        assert_eq!(full.parts[3].size_mb, 64);
        // Fifth partition reclaims 64 MiB from every existing partition
        assert_eq!(full.add_smart(PartitionKind::Data, 64, 256), Some(4));
        assert_eq!(full.count, MAX_PARTITIONS);
        assert_eq!(full.total_mb(), usable_mb(256));
        assert!(full.parts.iter().take(full.count).all(|p| p.size_mb >= MIN_PART_MB));
        assert!(full.add_smart(PartitionKind::Data, 64, 256).is_none());
        // Tiny disk: single ESP 94 -> split into ESP 50 + DATA 44
        let mut tiny = DiskLayout::single(96);
        assert_eq!(tiny.add_smart(PartitionKind::Data, 64, 96), Some(1));
        assert_eq!(tiny.total_mb(), usable_mb(96));
        assert!(tiny.parts.iter().take(tiny.count).all(|p| p.size_mb >= MIN_PART_MB));
    }

    #[test]
    fn layout_validation_and_overflow() {
        let mut layout = DiskLayout::preset(LayoutPreset::Standard, 256);
        assert!(layout.resolve(256 * 2048).is_ok());
        layout.parts[1].size_mb = 200; // 64 + 200 = 264 > 254
        assert!(layout.resolve(256 * 2048).is_err());
        assert_eq!(layout.validate(), Ok(()));
        layout.parts[0].kind = PartitionKind::Data;
        assert!(layout.validate().is_err());
        let empty = DiskLayout::empty();
        assert!(empty.validate().is_err());
        let too_small = DiskLayout::preset(LayoutPreset::Single, 40);
        assert!(too_small.resolve(40 * 2048).is_err());
    }

    #[test]
    fn install_standard_two_partitions_valid() {
        let mut disk = MemDisk(std::vec![0u8; 256 * 1024 * 1024]);
        let mut cfg = OsConfig::default_config();
        cfg.set_hostname("split-vm");
        cfg.theme = AccentTheme::Sunset;
        let layout = DiskLayout::preset(LayoutPreset::Standard, 256);
        let payload = test_payload(&layout, &cfg);
        let stats = install_krabos(&mut disk, &payload, |_, _| {}).unwrap();
        assert_eq!(stats.partition_count, 2);
        assert_eq!(stats.esp_mb, 64);
        assert_eq!(stats.data_mb, 190);
        assert_eq!(stats.recovery_mb, 0);
        assert_eq!(stats.parts[0].kind, PartitionKind::Esp);
        assert_eq!(stats.parts[0].start_lba, 2048);
        assert_eq!(stats.parts[0].end_lba, 2048 + 64 * 2048 - 1);
        assert_eq!(stats.parts[1].kind, PartitionKind::Data);
        assert_eq!(stats.parts[1].start_lba, 133_120);
        assert_eq!(stats.parts[1].end_lba, 133_120 + 190 * 2048 - 1);
        assert_eq!(stats.free_mb, 0);

        // GPT entries: ESP + BASIC_DATA, names, 1 MiB alignment
        let entries = read_gpt_entries(&disk);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, ESP_TYPE_GUID);
        assert_eq!(entries[0].3, "KRABOS ESP");
        assert_eq!(entries[1].0, BASIC_DATA_TYPE_GUID);
        assert_eq!(entries[1].3, "KRAB DATA");
        assert_eq!(entries[1].1 % ALIGN_SECTORS, 0);

        // Both partitions are mountable FAT32 volumes
        let mut fs = Fat32Fs::mount_data(&mut disk).unwrap();
        let root = fs.root_cluster;
        let welcome = fs.find_entry(&mut disk, root, "WELCOME.TXT").unwrap().unwrap();
        let mut buf = [0u8; 128];
        let n = fs.read_file(&mut disk, &welcome, &mut buf).unwrap();
        assert!(core::str::from_utf8(&buf[..n]).unwrap().contains("user data partition"));

        // OS.CFG reflects the new layout
        let fs_esp = Fat32Fs::mount(&mut disk).unwrap();
        let sys = fs_esp.find_entry(&mut disk, fs_esp.root_cluster, "SYSTEM").unwrap().unwrap();
        let cfg_e = fs_esp.find_entry(&mut disk, sys.first_cluster, "OS.CFG").unwrap().unwrap();
        let mut cbuf = [0u8; 512];
        let n = fs_esp.read_file(&mut disk, &cfg_e, &mut cbuf).unwrap();
        let text = core::str::from_utf8(&cbuf[..n]).unwrap();
        assert!(text.contains("esp_mb=64"));
        assert!(text.contains("data_mb=190"));
        assert!(text.contains("parts=2"));

        // GPT read-back helper sees both entries
        let info = read_gpt_info(|lba, out| disk.read_sector(lba, out)).unwrap();
        assert_eq!(info.partition_count, 2);

        // Backup GPT header is valid and points at backup entries
        let mut hdr = [0u8; SECTOR_SIZE];
        disk.read_sector(disk.total_sectors() - 1, &mut hdr).unwrap();
        let parsed = parse_gpt_header(&hdr).unwrap();
        assert_eq!(parsed.last_usable_lba, disk.total_sectors() - 34);
    }

    #[test]
    fn install_custom_recovery_and_two_data_partitions() {
        let mut disk = MemDisk(std::vec![0u8; 256 * 1024 * 1024]);
        let cfg = OsConfig::default_config();
        let mut layout = DiskLayout::single(256);
        layout.parts[0].size_mb = 48;
        assert_eq!(layout.add(PartitionKind::Recovery, 48, 256), Some(1));
        assert_eq!(layout.add(PartitionKind::Data, 64, 256), Some(2));
        assert_eq!(layout.add(PartitionKind::Data, 44, 256), Some(3));
        assert_eq!(layout.count, 4);
        assert_eq!(layout.total_mb(), 204);
        assert_eq!(layout.free_mb(256), 50);

        let payload = test_payload(&layout, &cfg);
        let stats = install_krabos(&mut disk, &payload, |_, _| {}).unwrap();
        assert_eq!(stats.partition_count, 4);
        assert_eq!(stats.esp_mb, 48);
        assert_eq!(stats.recovery_mb, 48);
        assert_eq!(stats.data_mb, 108);
        assert_eq!(stats.free_mb, 50);

        let entries = read_gpt_entries(&disk);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].0, ESP_TYPE_GUID);
        assert_eq!(entries[1].0, RECOVERY_TYPE_GUID);
        assert_eq!(entries[1].3, "KRAB RECOVERY");
        assert_eq!(entries[2].0, BASIC_DATA_TYPE_GUID);
        assert_eq!(entries[2].3, "KRAB DATA");
        assert_eq!(entries[3].3, "KRAB DATA 2");
        for w in entries.windows(2) {
            assert!(w[0].2 < w[1].1);
            assert!(w[1].1 >= w[0].2 + 1);
            assert_eq!(w[1].1 % ALIGN_SECTORS, 0);
        }

        // Recovery partition holds backup copies of bootloader + kernel
        let rec = Fat32Fs::mount_by_guid(&mut disk, &RECOVERY_TYPE_GUID).unwrap();
        let root = rec.root_cluster;
        let boot = rec.find_entry(&mut disk, root, "BOOTX64.EFI").unwrap().unwrap();
        let mut buf = [0u8; 128];
        let n = rec.read_file(&mut disk, &boot, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"MZ_BOOT_EFI_PAYLOAD");
        let kern = rec.find_entry(&mut disk, root, "KERNEL.BIN").unwrap().unwrap();
        let n = rec.read_file(&mut disk, &kern, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"\x7FELF_KRABOS_KERNEL_PAYLOAD_0123456789");
        assert!(rec.find_entry(&mut disk, root, "RECOVERY.TXT").unwrap().is_some());
        assert!(rec.find_entry(&mut disk, root, "OS.CFG").unwrap().is_some());

        // First DATA partition is still what the kernel mounts as D:
        let d = Fat32Fs::mount_data(&mut disk).unwrap();
        assert!(d.find_entry(&mut disk, d.root_cluster, "WELCOME.TXT").unwrap().is_some());

        let info = read_gpt_info(|lba, out| disk.read_sector(lba, out)).unwrap();
        assert_eq!(info.partition_count, 4);
    }

    #[test]
    fn install_five_partitions_full_disk() {
        let mut disk = MemDisk(std::vec![0u8; 256 * 1024 * 1024]);
        let cfg = OsConfig::default_config();
        let mut layout = DiskLayout::preset(LayoutPreset::Standard, 256);
        layout.add_smart(PartitionKind::Recovery, 64, 256).unwrap();
        layout.add_smart(PartitionKind::Data, 64, 256).unwrap();
        layout.add_smart(PartitionKind::Data, 64, 256).unwrap();
        assert_eq!(layout.count, 5);
        assert_eq!(layout.total_mb(), 254);
        assert!(layout.resolve(256 * 2048).is_ok());

        let payload = test_payload(&layout, &cfg);
        let stats = install_krabos(&mut disk, &payload, |_, _| {}).unwrap();
        assert_eq!(stats.partition_count, 5);
        assert_eq!(stats.esp_mb, layout.parts[0].size_mb);
        assert_eq!(stats.recovery_mb, layout.parts[1].size_mb);
        assert_eq!(stats.free_mb, 0);

        let entries = read_gpt_entries(&disk);
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[4].0, BASIC_DATA_TYPE_GUID);
        assert_eq!(entries[4].3, "KRAB DATA 3");
        for i in 1..5 {
            assert_eq!(entries[i].1 % ALIGN_SECTORS, 0);
            assert_eq!(entries[i].1, entries[i - 1].2 + 1);
        }
        // Entry 4 is stored in the second GPT entry sector (4 x 128 B per sector)
        let gpt = read_gpt_info(|lba, out| disk.read_sector(lba, out)).unwrap();
        assert_eq!(gpt.partition_count, 5);

        // Every partition has a valid FAT32 VBR; the fifth carries ordinal 3
        for p in stats.parts.iter().take(5) {
            let mut vbr = [0u8; SECTOR_SIZE];
            disk.read_sector(p.start_lba, &mut vbr).unwrap();
            assert_eq!(&vbr[82..90], b"FAT32   ");
            assert_eq!(vbr[510], 0x55);
            assert_eq!(vbr[511], 0xAA);
        }
        let mut vbr = [0u8; SECTOR_SIZE];
        disk.read_sector(stats.parts[4].start_lba, &mut vbr).unwrap();
        assert_eq!(&vbr[71..82], b"KRAB_DATA3 ");

        // Recovery remains mountable and the fifth partition is not mistaken for it
        let rec = Fat32Fs::mount_by_guid(&mut disk, &RECOVERY_TYPE_GUID).unwrap();
        assert_eq!(rec.root_cluster, 2);
    }

    #[test]
    fn install_single_esp_valid() {
        let mut disk = MemDisk(std::vec![0u8; 96 * 1024 * 1024]);
        let cfg = OsConfig::default_config();
        let layout = DiskLayout::preset(LayoutPreset::Single, 96);
        let payload = test_payload(&layout, &cfg);
        let stats = install_krabos(&mut disk, &payload, |_, _| {}).unwrap();
        assert_eq!(stats.partition_count, 1);
        assert_eq!(stats.esp_mb, 94);
        assert!(stats.clusters >= 65_525);
        assert_eq!(read_gpt_entries(&disk).len(), 1);
    }

    #[test]
    fn crc32_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
