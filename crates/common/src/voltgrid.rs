//! Native bare-metal Rust port of the 3x3 Wire Puzzle from `D:\voltgrid\код\Assets\Scripts\VoltGrid\MiniGame.cs`.
//! Uses the exact 4 solvable presets, bitmasks (1=Up, 2=Right, 4=Down, 8=Left), and BFS power propagation.

pub const PRESETS: [[u8; 9]; 4] = [
    // Straight & detour loop
    [6, 10, 12, 11, 10, 14, 3, 10, 9],
    // Top arch path
    [6, 10, 12, 9, 6, 11, 3, 9, 3],
    // Bottom S-curve path
    [6, 10, 12, 12, 6, 11, 3, 9, 9],
    // Cross center hub
    [6, 14, 12, 11, 15, 14, 3, 11, 9],
];

#[derive(Clone, Copy)]
pub struct VoltGridPuzzle {
    pub level: usize,
    pub mask: [u8; 9],
    pub powered: [bool; 9],
    pub solved: bool,
    pub moves: u32,
    pub wins: u32,
}

impl VoltGridPuzzle {
    pub fn new(level: usize, seed: u64) -> Self {
        let mut p = Self {
            level: level % PRESETS.len(),
            mask: [0; 9],
            powered: [false; 9],
            solved: false,
            moves: 0,
            wins: 0,
        };
        p.load_level(level, seed);
        p
    }

    pub fn load_level(&mut self, level: usize, mut seed: u64) {
        self.level = level % PRESETS.len();
        self.mask = PRESETS[self.level];
        self.moves = 0;
        for i in 0..9 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let turns = ((seed >> 24) % 4) as usize;
            for _ in 0..turns {
                self.mask[i] = rotate_cw(self.mask[i]);
            }
        }
        self.recompute_power();
        if self.solved {
            self.mask[4] = rotate_cw(self.mask[4]);
            self.recompute_power();
        }
        if self.solved {
            self.mask[3] = rotate_cw(self.mask[3]);
            self.recompute_power();
        }
    }

    pub fn rotate(&mut self, idx: usize) -> bool {
        if idx >= 9 {
            return false;
        }
        self.moves += 1;
        self.mask[idx] = rotate_cw(self.mask[idx]);
        let was = self.solved;
        self.recompute_power();
        if self.solved && !was {
            self.wins += 1;
            return true;
        }
        false
    }

    pub fn recompute_power(&mut self) {
        self.powered = [false; 9];
        self.solved = false;
        // Power enters cell (0,1) [idx 3] from LEFT (bit 8)
        if (self.mask[3] & 8) == 0 {
            return;
        }
        let mut queue = [0usize; 9];
        let mut head = 0usize;
        let mut tail = 0usize;
        self.powered[3] = true;
        queue[tail] = 3;
        tail += 1;

        while head < tail {
            let idx = queue[head];
            head += 1;
            let cx = idx % 3;
            let cy = idx / 3;
            let m = self.mask[idx];
            if (m & 1) != 0 && cy > 0 {
                let n = (cy - 1) * 3 + cx;
                if !self.powered[n] && (self.mask[n] & 4) != 0 {
                    self.powered[n] = true;
                    queue[tail] = n;
                    tail += 1;
                }
            }
            if (m & 2) != 0 && cx < 2 {
                let n = cy * 3 + (cx + 1);
                if !self.powered[n] && (self.mask[n] & 8) != 0 {
                    self.powered[n] = true;
                    queue[tail] = n;
                    tail += 1;
                }
            }
            if (m & 4) != 0 && cy < 2 {
                let n = (cy + 1) * 3 + cx;
                if !self.powered[n] && (self.mask[n] & 1) != 0 {
                    self.powered[n] = true;
                    queue[tail] = n;
                    tail += 1;
                }
            }
            if (m & 8) != 0 && cx > 0 {
                let n = cy * 3 + (cx - 1);
                if !self.powered[n] && (self.mask[n] & 2) != 0 {
                    self.powered[n] = true;
                    queue[tail] = n;
                    tail += 1;
                }
            }
        }
        // Lamp sits at RIGHT of cell (2,1) [idx 5] (bit 2)
        self.solved = self.powered[5] && (self.mask[5] & 2) != 0;
    }
}

#[inline]
pub fn rotate_cw(m: u8) -> u8 {
    ((m << 1) & 15) | ((m & 8) >> 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_voltgrid_presets_are_solvable() {
        for (i, &preset) in PRESETS.iter().enumerate() {
            let mut p = VoltGridPuzzle {
                level: i,
                mask: preset,
                powered: [false; 9],
                solved: false,
                moves: 0,
                wins: 0,
            };
            p.recompute_power();
            assert!(p.solved, "preset {i} should be solved");
        }
        let scrambled = VoltGridPuzzle::new(0, 12345);
        assert!(!scrambled.solved);
    }
}
