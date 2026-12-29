//! Minimal `no_std` ELF64 parser/validator for the KrabOS Linux compatibility layer.
//! Supports static x86_64 `ET_EXEC` and `ET_DYN` (PIE) binaries.

pub const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];
pub const ELFCLASS64: u8 = 2;
pub const ELFDATA2LSB: u8 = 1;
pub const ET_EXEC: u16 = 2;
pub const ET_DYN: u16 = 3;
pub const EM_X86_64: u16 = 62;

pub const PT_LOAD: u32 = 1;
pub const PT_INTERP: u32 = 3;

pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfError {
    TooShort,
    BadMagic,
    Not64Bit,
    NotLittleEndian,
    UnsupportedType,
    UnsupportedMachine,
    BadProgramHeader,
    DynamicLinkerRequired,
    NoLoadSegments,
    SegmentOutOfBounds,
    ImageTooLarge,
}

impl ElfError {
    pub fn as_str(self) -> &'static str {
        match self {
            ElfError::TooShort => "ELF too short",
            ElfError::BadMagic => "Not an ELF binary",
            ElfError::Not64Bit => "Only 64-bit ELF64 supported",
            ElfError::NotLittleEndian => "Only little-endian ELF supported",
            ElfError::UnsupportedType => "Only ET_EXEC/ET_DYN supported",
            ElfError::UnsupportedMachine => "Only x86_64 (EM_X86_64) supported",
            ElfError::BadProgramHeader => "Invalid program header table",
            ElfError::DynamicLinkerRequired => "Dynamic ELF (PT_INTERP) needs glibc/ld-linux; use -static",
            ElfError::NoLoadSegments => "No PT_LOAD segments",
            ElfError::SegmentOutOfBounds => "PT_LOAD segment out of file bounds",
            ElfError::ImageTooLarge => "ELF virtual span exceeds arena",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ProgramHeader {
    pub p_type: u32,
    pub p_flags: u32,
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_align: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElfInfo {
    pub elf_type: u16,
    pub machine: u16,
    pub entry: u64,
    pub min_vaddr: u64,
    pub max_vaddr: u64,
    pub load_count: usize,
    pub phoff: u64,
    pub phentsize: u16,
    pub phnum: u16,
}

impl ElfInfo {
    pub fn span(&self) -> u64 {
        self.max_vaddr.saturating_sub(self.min_vaddr)
    }
}

fn rd_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn rd_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn rd_u64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

pub fn parse_ph(data: &[u8], info: &ElfInfo, idx: usize) -> Option<ProgramHeader> {
    if idx >= info.phnum as usize {
        return None;
    }
    let off = (info.phoff as usize).checked_add(idx.checked_mul(info.phentsize as usize)?)?;
    if off.checked_add(56)? > data.len() {
        return None;
    }
    Some(ProgramHeader {
        p_type: rd_u32(data, off),
        p_flags: rd_u32(data, off + 4),
        p_offset: rd_u64(data, off + 8),
        p_vaddr: rd_u64(data, off + 16),
        p_filesz: rd_u64(data, off + 32),
        p_memsz: rd_u64(data, off + 40),
        p_align: rd_u64(data, off + 48),
    })
}

pub fn validate_elf64(data: &[u8], max_span: u64) -> Result<ElfInfo, ElfError> {
    if data.len() < 64 {
        return Err(ElfError::TooShort);
    }
    if data[0..4] != ELF_MAGIC {
        return Err(ElfError::BadMagic);
    }
    if data[4] != ELFCLASS64 {
        return Err(ElfError::Not64Bit);
    }
    if data[5] != ELFDATA2LSB {
        return Err(ElfError::NotLittleEndian);
    }
    let elf_type = rd_u16(data, 16);
    if elf_type != ET_EXEC && elf_type != ET_DYN {
        return Err(ElfError::UnsupportedType);
    }
    let machine = rd_u16(data, 18);
    if machine != EM_X86_64 {
        return Err(ElfError::UnsupportedMachine);
    }
    let entry = rd_u64(data, 24);
    let phoff = rd_u64(data, 32);
    let phentsize = rd_u16(data, 54);
    let phnum = rd_u16(data, 56);
    if phnum == 0 || phentsize < 56 {
        return Err(ElfError::BadProgramHeader);
    }
    let ph_end = (phoff as usize)
        .checked_add((phnum as usize).checked_mul(phentsize as usize).ok_or(ElfError::BadProgramHeader)?)
        .ok_or(ElfError::BadProgramHeader)?;
    if ph_end > data.len() {
        return Err(ElfError::BadProgramHeader);
    }

    let mut min_vaddr = u64::MAX;
    let mut max_vaddr = 0u64;
    let mut load_count = 0usize;

    let tmp = ElfInfo {
        elf_type,
        machine,
        entry,
        min_vaddr: 0,
        max_vaddr: 0,
        load_count: 0,
        phoff,
        phentsize,
        phnum,
    };

    for i in 0..phnum as usize {
        let ph = parse_ph(data, &tmp, i).ok_or(ElfError::BadProgramHeader)?;
        if ph.p_type == PT_INTERP {
            return Err(ElfError::DynamicLinkerRequired);
        }
        if ph.p_type == PT_LOAD {
            let f_end = ph.p_offset.checked_add(ph.p_filesz).ok_or(ElfError::SegmentOutOfBounds)?;
            if f_end > data.len() as u64 || ph.p_filesz > ph.p_memsz {
                return Err(ElfError::SegmentOutOfBounds);
            }
            let v_end = ph.p_vaddr.checked_add(ph.p_memsz).ok_or(ElfError::ImageTooLarge)?;
            if ph.p_vaddr < min_vaddr {
                min_vaddr = ph.p_vaddr;
            }
            if v_end > max_vaddr {
                max_vaddr = v_end;
            }
            load_count += 1;
        }
    }

    if load_count == 0 {
        return Err(ElfError::NoLoadSegments);
    }
    let span = max_vaddr.saturating_sub(min_vaddr);
    if span == 0 || span > max_span {
        return Err(ElfError::ImageTooLarge);
    }

    Ok(ElfInfo {
        elf_type,
        machine,
        entry,
        min_vaddr,
        max_vaddr,
        load_count,
        phoff,
        phentsize,
        phnum,
    })
}

/// Copy all `PT_LOAD` segments into `arena` shifted by `info.min_vaddr` and return entry offset.
pub fn load_into_arena(data: &[u8], info: &ElfInfo, arena: &mut [u8]) -> Result<usize, ElfError> {
    let span = info.span() as usize;
    if span > arena.len() {
        return Err(ElfError::ImageTooLarge);
    }
    for b in &mut arena[..span] {
        *b = 0;
    }
    for i in 0..info.phnum as usize {
        let ph = parse_ph(data, info, i).ok_or(ElfError::BadProgramHeader)?;
        if ph.p_type != PT_LOAD {
            continue;
        }
        let rel = (ph.p_vaddr - info.min_vaddr) as usize;
        let foff = ph.p_offset as usize;
        let fsz = ph.p_filesz as usize;
        let msz = ph.p_memsz as usize;
        if rel + msz > arena.len() || foff + fsz > data.len() {
            return Err(ElfError::SegmentOutOfBounds);
        }
        arena[rel..rel + fsz].copy_from_slice(&data[foff..foff + fsz]);
    }
    if info.entry < info.min_vaddr || info.entry >= info.max_vaddr {
        return Err(ElfError::BadProgramHeader);
    }
    Ok((info.entry - info.min_vaddr) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_minimal_elf(elf_type: u16, has_interp: bool) -> [u8; 256] {
        let mut buf = [0u8; 256];
        buf[0..4].copy_from_slice(&ELF_MAGIC);
        buf[4] = ELFCLASS64;
        buf[5] = ELFDATA2LSB;
        buf[6] = 1;
        buf[16..18].copy_from_slice(&elf_type.to_le_bytes());
        buf[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());
        buf[24..32].copy_from_slice(&0x1000u64.to_le_bytes()); // e_entry
        buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        buf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        let phnum: u16 = if has_interp { 2 } else { 1 };
        buf[56..58].copy_from_slice(&phnum.to_le_bytes());

        // PT_LOAD at offset 64
        buf[64..68].copy_from_slice(&PT_LOAD.to_le_bytes());
        buf[68..72].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        buf[72..80].copy_from_slice(&192u64.to_le_bytes()); // p_offset
        buf[80..88].copy_from_slice(&0x1000u64.to_le_bytes()); // p_vaddr
        buf[96..104].copy_from_slice(&16u64.to_le_bytes()); // p_filesz
        buf[104..112].copy_from_slice(&32u64.to_le_bytes()); // p_memsz (16B BSS)
        buf[192] = 0xC3; // ret

        if has_interp {
            buf[120..124].copy_from_slice(&PT_INTERP.to_le_bytes());
        }
        buf
    }

    #[test]
    fn valid_static_pie_loads_and_zeroes_bss() {
        let elf = make_minimal_elf(ET_DYN, false);
        let info = validate_elf64(&elf, 4096).unwrap();
        assert_eq!(info.load_count, 1);
        assert_eq!(info.span(), 32);
        let mut arena = [0xAAu8; 64];
        let entry_off = load_into_arena(&elf, &info, &mut arena).unwrap();
        assert_eq!(entry_off, 0);
        assert_eq!(arena[0], 0xC3);
        assert_eq!(arena[20], 0x00); // zeroed BSS
    }

    #[test]
    fn rejects_dynamic_interp() {
        let elf = make_minimal_elf(ET_DYN, true);
        assert_eq!(validate_elf64(&elf, 4096), Err(ElfError::DynamicLinkerRequired));
    }

    #[test]
    fn rejects_non_elf() {
        let buf = [0u8; 64];
        assert_eq!(validate_elf64(&buf, 4096), Err(ElfError::BadMagic));
    }
}
