//! KrabOS Game Bundle (`.KBG`) binary format v1.
//! Exported by the Unity Editor plugin (`unity-plugin/com.krabos.exporter`)
//! and executed natively by the KrabPlay app inside KrabOS.
//!
//! Binary layout (little-endian):
//!   0..8   magic      = b"KRABGAM1"
//!   8..10  version    = u16 (1)
//!   10     mode       = u8 (0 = top-down, 1 = platformer)
//!   11     count      = u8 (0..=MAX_ENTITIES)
//!   12..16 bg_rgb     = u32 (0x00RRGGBB)
//!   16..48 title      = [u8; 32] (UTF-8, zero-padded)
//!   48..   entities   = count * 16 bytes each:
//!            0     kind  (0=Solid, 1=Player, 2=Coin, 3=Hazard, 4=Goal, 5=Decor)
//!            1     _pad
//!            2..4  x     (i16, playfield 0..384)
//!            4..6  y     (i16, playfield 0..240)
//!            6..8  w     (u16)
//!            8..10 h     (u16)
//!            10..12 _pad2
//!            12..16 rgb  (u32)

pub const KBG_MAGIC: &[u8; 8] = b"KRABGAM1";
pub const KBG_HEADER_LEN: usize = 48;
pub const KBG_ENTITY_LEN: usize = 16;
pub const MAX_ENTITIES: usize = 48;
pub const ARENA_W: i32 = 384;
pub const ARENA_H: i32 = 240;

pub const KIND_SOLID: u8 = 0;
pub const KIND_PLAYER: u8 = 1;
pub const KIND_COIN: u8 = 2;
pub const KIND_HAZARD: u8 = 3;
pub const KIND_GOAL: u8 = 4;
pub const KIND_DECOR: u8 = 5;

#[derive(Clone, Copy)]
pub struct KbgEntity {
    pub kind: u8,
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
    pub rgb: u32,
}

impl KbgEntity {
    pub const fn empty() -> Self {
        Self { kind: KIND_DECOR, x: 0, y: 0, w: 0, h: 0, rgb: 0 }
    }
}

#[derive(Clone, Copy)]
pub struct KbgGame {
    pub mode: u8, // 0 = top-down, 1 = platformer
    pub bg_rgb: u32,
    pub title: [u8; 32],
    pub title_len: usize,
    pub count: usize,
    pub entities: [KbgEntity; MAX_ENTITIES],
}

impl KbgGame {
    pub fn title_str(&self) -> &str {
        core::str::from_utf8(&self.title[..self.title_len]).unwrap_or("Game")
    }

    pub fn parse(data: &[u8]) -> Result<Self, &'static str> {
        if data.len() < KBG_HEADER_LEN || &data[0..8] != KBG_MAGIC {
            return Err("Invalid KBG header");
        }
        let ver = u16::from_le_bytes([data[8], data[9]]);
        if ver != 1 {
            return Err("Unsupported KBG version");
        }
        let mode = data[10];
        let count = (data[11] as usize).min(MAX_ENTITIES);
        if data.len() < KBG_HEADER_LEN + count * KBG_ENTITY_LEN {
            return Err("Truncated KBG entity list");
        }
        let bg_rgb = u32::from_le_bytes([data[12], data[13], data[14], data[15]]);
        let mut title = [0u8; 32];
        title.copy_from_slice(&data[16..48]);
        let mut title_len = 32;
        while title_len > 0 && title[title_len - 1] == 0 {
            title_len -= 1;
        }
        let mut entities = [KbgEntity::empty(); MAX_ENTITIES];
        for i in 0..count {
            let o = KBG_HEADER_LEN + i * KBG_ENTITY_LEN;
            entities[i] = KbgEntity {
                kind: data[o],
                x: i16::from_le_bytes([data[o + 2], data[o + 3]]),
                y: i16::from_le_bytes([data[o + 4], data[o + 5]]),
                w: u16::from_le_bytes([data[o + 6], data[o + 7]]),
                h: u16::from_le_bytes([data[o + 8], data[o + 9]]),
                rgb: u32::from_le_bytes([data[o + 12], data[o + 13], data[o + 14], data[o + 15]]),
            };
        }
        Ok(Self {
            mode,
            bg_rgb,
            title,
            title_len,
            count,
            entities,
        })
    }

    pub fn serialize(&self, out: &mut [u8]) -> Result<usize, &'static str> {
        let need = KBG_HEADER_LEN + self.count * KBG_ENTITY_LEN;
        if out.len() < need {
            return Err("Buffer too small");
        }
        out[0..8].copy_from_slice(KBG_MAGIC);
        out[8..10].copy_from_slice(&1u16.to_le_bytes());
        out[10] = self.mode;
        out[11] = self.count as u8;
        out[12..16].copy_from_slice(&self.bg_rgb.to_le_bytes());
        out[16..48].fill(0);
        let tl = self.title_len.min(32);
        out[16..16 + tl].copy_from_slice(&self.title[..tl]);
        for i in 0..self.count {
            let e = self.entities[i];
            let o = KBG_HEADER_LEN + i * KBG_ENTITY_LEN;
            out[o..o + 16].fill(0);
            out[o] = e.kind;
            out[o + 2..o + 4].copy_from_slice(&e.x.to_le_bytes());
            out[o + 4..o + 6].copy_from_slice(&e.y.to_le_bytes());
            out[o + 6..o + 8].copy_from_slice(&e.w.to_le_bytes());
            out[o + 8..o + 10].copy_from_slice(&e.h.to_le_bytes());
            out[o + 12..o + 16].copy_from_slice(&e.rgb.to_le_bytes());
        }
        Ok(need)
    }

    /// Built-in playable Unity-compatible sample platformer (`DEMO.KBG`).
    pub fn demo_platformer() -> Self {
        let mut g = Self {
            mode: 1,
            bg_rgb: 0x0B1530,
            title: [0; 32],
            title_len: 0,
            count: 0,
            entities: [KbgEntity::empty(); MAX_ENTITIES],
        };
        let t = b"Krab Jump (Unity KBG Demo)";
        g.title[..t.len()].copy_from_slice(t);
        g.title_len = t.len();
        let list = [
            // Ground + platforms
            KbgEntity { kind: KIND_SOLID, x: 0, y: 216, w: 384, h: 24, rgb: 0x263A59 },
            KbgEntity { kind: KIND_SOLID, x: 64, y: 170, w: 80, h: 12, rgb: 0x38BDF8 },
            KbgEntity { kind: KIND_SOLID, x: 176, y: 136, w: 86, h: 12, rgb: 0x38BDF8 },
            KbgEntity { kind: KIND_SOLID, x: 288, y: 98, w: 80, h: 12, rgb: 0x38BDF8 },
            KbgEntity { kind: KIND_SOLID, x: 14, y: 108, w: 54, h: 12, rgb: 0x38BDF8 },
            // Player
            KbgEntity { kind: KIND_PLAYER, x: 22, y: 194, w: 16, h: 18, rgb: 0xFF7B47 },
            // Coins
            KbgEntity { kind: KIND_COIN, x: 96, y: 148, w: 12, h: 12, rgb: 0xFBBF24 },
            KbgEntity { kind: KIND_COIN, x: 212, y: 114, w: 12, h: 12, rgb: 0xFBBF24 },
            KbgEntity { kind: KIND_COIN, x: 34, y: 86, w: 12, h: 12, rgb: 0xFBBF24 },
            KbgEntity { kind: KIND_COIN, x: 294, y: 194, w: 12, h: 12, rgb: 0xFBBF24 },
            // Hazards
            KbgEntity { kind: KIND_HAZARD, x: 162, y: 204, w: 36, h: 12, rgb: 0xEF4444 },
            KbgEntity { kind: KIND_HAZARD, x: 242, y: 204, w: 28, h: 12, rgb: 0xEF4444 },
            // Goal flag
            KbgEntity { kind: KIND_GOAL, x: 336, y: 66, w: 18, h: 32, rgb: 0x34D399 },
            // Decor stars
            KbgEntity { kind: KIND_DECOR, x: 40, y: 24, w: 4, h: 4, rgb: 0xE2E8F0 },
            KbgEntity { kind: KIND_DECOR, x: 180, y: 38, w: 3, h: 3, rgb: 0x93C5FD },
            KbgEntity { kind: KIND_DECOR, x: 260, y: 20, w: 4, h: 4, rgb: 0xE2E8F0 },
        ];
        g.count = list.len();
        g.entities[..list.len()].copy_from_slice(&list);
        g
    }

    /// VoltGrid-themed platformer level using `D:\voltgrid\код\Assets\Scripts\VoltGrid\GameConfig.cs` palette.
    pub fn voltgrid_level() -> Self {
        let mut g = Self {
            mode: 1,
            bg_rgb: 0x10141E, // GameConfig.UiPanel
            title: [0; 32],
            title_len: 0,
            count: 0,
            entities: [KbgEntity::empty(); MAX_ENTITIES],
        };
        let t = b"VoltGrid: Mines & Lift";
        g.title[..t.len()].copy_from_slice(t);
        g.title_len = t.len();
        let list = [
            // Mine floor & cyan gantry bridges
            KbgEntity { kind: KIND_SOLID, x: 0, y: 218, w: 384, h: 22, rgb: 0x1E2636 },
            KbgEntity { kind: KIND_SOLID, x: 34, y: 174, w: 72, h: 10, rgb: 0x5EE0FF },
            KbgEntity { kind: KIND_SOLID, x: 136, y: 142, w: 78, h: 10, rgb: 0x5EE0FF },
            KbgEntity { kind: KIND_SOLID, x: 244, y: 112, w: 76, h: 10, rgb: 0x5EE0FF },
            KbgEntity { kind: KIND_SOLID, x: 164, y: 80, w: 62, h: 10, rgb: 0x465C78 },
            KbgEntity { kind: KIND_SOLID, x: 312, y: 158, w: 58, h: 10, rgb: 0x5EE0FF },
            // Electrician player
            KbgEntity { kind: KIND_PLAYER, x: 16, y: 196, w: 16, h: 18, rgb: 0x5EE0FF },
            // Energy crystals (UiBattery = #FACE54)
            KbgEntity { kind: KIND_COIN, x: 64, y: 152, w: 12, h: 12, rgb: 0xFACE54 },
            KbgEntity { kind: KIND_COIN, x: 168, y: 120, w: 12, h: 12, rgb: 0xFACE54 },
            KbgEntity { kind: KIND_COIN, x: 188, y: 58, w: 12, h: 12, rgb: 0xFACE54 },
            KbgEntity { kind: KIND_COIN, x: 274, y: 90, w: 12, h: 12, rgb: 0xFACE54 },
            KbgEntity { kind: KIND_COIN, x: 334, y: 136, w: 12, h: 12, rgb: 0xFACE54 },
            // Spark hazards (UiWarn = #FF7860)
            KbgEntity { kind: KIND_HAZARD, x: 122, y: 206, w: 38, h: 12, rgb: 0xFF7860 },
            KbgEntity { kind: KIND_HAZARD, x: 224, y: 206, w: 42, h: 12, rgb: 0xFF7860 },
            // City Lift / Goal (UiGood = #78F0AA)
            KbgEntity { kind: KIND_GOAL, x: 338, y: 184, w: 24, h: 34, rgb: 0x78F0AA },
            // Lamp decor
            KbgEntity { kind: KIND_DECOR, x: 90, y: 42, w: 6, h: 6, rgb: 0xFACE54 },
            KbgEntity { kind: KIND_DECOR, x: 290, y: 34, w: 6, h: 6, rgb: 0x5EE0FF },
        ];
        g.count = list.len();
        g.entities[..list.len()].copy_from_slice(&list);
        g
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kbg_roundtrip() {
        let g = KbgGame::demo_platformer();
        let mut buf = [0u8; 1024];
        let len = g.serialize(&mut buf).unwrap();
        let parsed = KbgGame::parse(&buf[..len]).unwrap();
        assert_eq!(parsed.mode, 1);
        assert_eq!(parsed.count, g.count);
        assert_eq!(parsed.title_str(), g.title_str());
        assert_eq!(parsed.entities[0].w, 384);
        assert_eq!(parsed.entities[5].kind, KIND_PLAYER);
    }
}
