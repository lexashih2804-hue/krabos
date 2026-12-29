#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    En,
    Ru,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Ru => "ru",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Ru => "Русский",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "ru" | "RU" | "russian" => Language::Ru,
            _ => Language::En,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Language::En => Language::Ru,
            Language::Ru => Language::En,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AccentTheme {
    Rust,
    Sapphire,
    Emerald,
    Sunset,
}

impl AccentTheme {
    pub const ALL: [AccentTheme; 4] = [
        AccentTheme::Sapphire,
        AccentTheme::Rust,
        AccentTheme::Emerald,
        AccentTheme::Sunset,
    ];

    pub fn name(self) -> &'static str {
        match self {
            AccentTheme::Rust => "rust",
            AccentTheme::Sapphire => "sapphire",
            AccentTheme::Emerald => "emerald",
            AccentTheme::Sunset => "sunset",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AccentTheme::Rust => "Rust Nebula",
            AccentTheme::Sapphire => "Sapphire Bloom",
            AccentTheme::Emerald => "Emerald Aurora",
            AccentTheme::Sunset => "Sunset Violet",
        }
    }

    pub fn rgb(self) -> u32 {
        match self {
            AccentTheme::Rust => 0xFF7B47,
            AccentTheme::Sapphire => 0x5CC8FF,
            AccentTheme::Emerald => 0x3DE0A0,
            AccentTheme::Sunset => 0xC084FC,
        }
    }

    /// Secondary aurora orb RGB for procedural wallpaper gradients.
    pub fn secondary_rgb(self) -> u32 {
        match self {
            AccentTheme::Rust => 0xA855F7,
            AccentTheme::Sapphire => 0x4F46E5,
            AccentTheme::Emerald => 0x0EA5E9,
            AccentTheme::Sunset => 0xF43F5E,
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "cyan" | "sapphire" => AccentTheme::Sapphire,
            "emerald" | "green" => AccentTheme::Emerald,
            "amber" | "gold" | "sunset" | "violet" => AccentTheme::Sunset,
            _ => AccentTheme::Rust,
        }
    }

    pub fn next(self) -> Self {
        match self {
            AccentTheme::Sapphire => AccentTheme::Rust,
            AccentTheme::Rust => AccentTheme::Emerald,
            AccentTheme::Emerald => AccentTheme::Sunset,
            AccentTheme::Sunset => AccentTheme::Sapphire,
        }
    }
}

#[derive(Clone, Copy)]
pub struct OsConfig {
    pub lang: Language,
    pub tz_offset_hours: i8, // -12..=+14
    pub hostname: [u8; 32],
    pub hostname_len: usize,
    pub username: [u8; 32],
    pub username_len: usize,
    pub theme: AccentTheme,
    pub boot_timeout_secs: u8,
    pub minimal_preset: bool,
    pub installed_disk_mb: u32,
    pub esp_mb: u32,
    pub data_part_mb: u32,
    pub recovery_part_mb: u32,
    pub partition_count: u32,
}

impl OsConfig {
    pub fn default_config() -> Self {
        let mut cfg = Self {
            lang: Language::Ru,
            tz_offset_hours: 3,
            hostname: [0; 32],
            hostname_len: 0,
            username: [0; 32],
            username_len: 0,
            theme: AccentTheme::Sapphire,
            boot_timeout_secs: 5,
            minimal_preset: false,
            installed_disk_mb: 0,
            esp_mb: 64,
            data_part_mb: 0,
            recovery_part_mb: 0,
            partition_count: 0,
        };
        cfg.set_hostname("krab-pc");
        cfg.set_username("vlad");
        cfg
    }

    pub fn set_hostname(&mut self, s: &str) {
        self.hostname_len = copy_sanitized(&mut self.hostname, s);
    }

    pub fn set_username(&mut self, s: &str) {
        self.username_len = copy_sanitized(&mut self.username, s);
    }

    pub fn hostname(&self) -> &str {
        core::str::from_utf8(&self.hostname[..self.hostname_len]).unwrap_or("krab-pc")
    }

    pub fn username(&self) -> &str {
        core::str::from_utf8(&self.username[..self.username_len]).unwrap_or("user")
    }

    pub fn parse(text: &str) -> Self {
        let mut cfg = Self::default_config();
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                match k {
                    "lang" => cfg.lang = Language::from_str(v),
                    "tz_offset" => {
                        if let Some(n) = parse_i32(v) {
                            cfg.tz_offset_hours = n.clamp(-12, 14) as i8;
                        }
                    }
                    "hostname" if !v.is_empty() => cfg.set_hostname(v),
                    "username" if !v.is_empty() => cfg.set_username(v),
                    "theme" => cfg.theme = AccentTheme::from_str(v),
                    "boot_timeout" => {
                        if let Some(n) = parse_u32(v) {
                            cfg.boot_timeout_secs = n.clamp(1, 30) as u8;
                        }
                    }
                    "preset" => cfg.minimal_preset = v == "minimal",
                    "disk_mb" => {
                        if let Some(n) = parse_u32(v) {
                            cfg.installed_disk_mb = n;
                        }
                    }
                    "esp_mb" => {
                        if let Some(n) = parse_u32(v) {
                            cfg.esp_mb = n;
                        }
                    }
                    "data_mb" => {
                        if let Some(n) = parse_u32(v) {
                            cfg.data_part_mb = n;
                        }
                    }
                    "recovery_mb" => {
                        if let Some(n) = parse_u32(v) {
                            cfg.recovery_part_mb = n;
                        }
                    }
                    "parts" => {
                        if let Some(n) = parse_u32(v) {
                            cfg.partition_count = n;
                        }
                    }
                    _ => {}
                }
            }
        }
        cfg
    }

    pub fn serialize(&self, out: &mut [u8]) -> usize {
        let mut w = BufWriter::new(out);
        w.str("# KrabOS 0.6 configuration\nlang=");
        w.str(self.lang.code());
        w.str("\ntz_offset=");
        if self.tz_offset_hours < 0 {
            w.byte(b'-');
            w.u32((-self.tz_offset_hours) as u32);
        } else {
            w.u32(self.tz_offset_hours as u32);
        }
        w.str("\nhostname=");
        w.str(self.hostname());
        w.str("\nusername=");
        w.str(self.username());
        w.str("\ntheme=");
        w.str(self.theme.name());
        w.str("\nboot_timeout=");
        w.u32(self.boot_timeout_secs as u32);
        w.str("\npreset=");
        w.str(if self.minimal_preset { "minimal" } else { "desktop" });
        w.str("\ndisk_mb=");
        w.u32(self.installed_disk_mb);
        w.str("\nesp_mb=");
        w.u32(self.esp_mb);
        w.str("\ndata_mb=");
        w.u32(self.data_part_mb);
        w.str("\nrecovery_mb=");
        w.u32(self.recovery_part_mb);
        w.str("\nparts=");
        w.u32(self.partition_count);
        w.str("\n");
        w.pos
    }
}

fn copy_sanitized(dst: &mut [u8; 32], s: &str) -> usize {
    let mut n = 0;
    for b in s.bytes() {
        if n >= 24 {
            break;
        }
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            dst[n] = b;
            n += 1;
        }
    }
    n
}

pub fn parse_u32(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let mut val = 0u32;
    for b in s.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val.checked_mul(10)?.checked_add((b - b'0') as u32)?;
    }
    Some(val)
}

pub fn parse_i32(s: &str) -> Option<i32> {
    if let Some(rest) = s.strip_prefix('-') {
        Some(-(parse_u32(rest)? as i32))
    } else if let Some(rest) = s.strip_prefix('+') {
        Some(parse_u32(rest)? as i32)
    } else {
        Some(parse_u32(s)? as i32)
    }
}

pub struct BufWriter<'a> {
    pub buf: &'a mut [u8],
    pub pos: usize,
}

impl<'a> BufWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn byte(&mut self, b: u8) {
        if self.pos < self.buf.len() {
            self.buf[self.pos] = b;
            self.pos += 1;
        }
    }

    pub fn str(&mut self, s: &str) {
        for b in s.bytes() {
            self.byte(b);
        }
    }

    pub fn u32(&mut self, mut n: u32) {
        if n == 0 {
            self.byte(b'0');
            return;
        }
        let mut tmp = [0u8; 10];
        let mut i = 0;
        while n > 0 {
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            i += 1;
        }
        while i > 0 {
            i -= 1;
            self.byte(tmp[i]);
        }
    }

    pub fn u64(&mut self, mut n: u64) {
        if n == 0 {
            self.byte(b'0');
            return;
        }
        let mut tmp = [0u8; 20];
        let mut i = 0;
        while n > 0 {
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            i += 1;
        }
        while i > 0 {
            i -= 1;
            self.byte(tmp[i]);
        }
    }

    pub fn hex64(&mut self, n: u64, width: usize) {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let start = if width == 0 { 1 } else { width.min(16) };
        let mut started = false;
        for shift in (0..16).rev() {
            let nibble = ((n >> (shift * 4)) & 0xF) as usize;
            if nibble != 0 || shift < start || started {
                started = true;
                self.byte(HEX[nibble]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip() {
        let mut cfg = OsConfig::default_config();
        cfg.lang = Language::Ru;
        cfg.tz_offset_hours = 3;
        cfg.set_hostname("my-box");
        cfg.set_username("sergey");
        cfg.theme = AccentTheme::Sapphire;
        cfg.boot_timeout_secs = 8;
        cfg.minimal_preset = true;
        cfg.installed_disk_mb = 256;
        cfg.esp_mb = 64;
        cfg.data_part_mb = 128;
        cfg.recovery_part_mb = 64;
        cfg.partition_count = 3;
        let mut buf = [0u8; 320];
        let len = cfg.serialize(&mut buf);
        let text = core::str::from_utf8(&buf[..len]).unwrap();
        let parsed = OsConfig::parse(text);
        assert_eq!(parsed.lang, Language::Ru);
        assert_eq!(parsed.tz_offset_hours, 3);
        assert_eq!(parsed.hostname(), "my-box");
        assert_eq!(parsed.username(), "sergey");
        assert_eq!(parsed.theme, AccentTheme::Sapphire);
        assert_eq!(parsed.boot_timeout_secs, 8);
        assert!(parsed.minimal_preset);
        assert_eq!(parsed.esp_mb, 64);
        assert_eq!(parsed.data_part_mb, 128);
        assert_eq!(parsed.recovery_part_mb, 64);
        assert_eq!(parsed.partition_count, 3);
    }
}
