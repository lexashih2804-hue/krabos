//! CMOS Real-Time Clock (RTC) driver reading wall-clock date/time from ports 0x70/0x71.

use crate::arch::{inb, outb};

#[derive(Clone, Copy)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub min: u8,
    pub sec: u8,
}

unsafe fn read_cmos(reg: u8) -> u8 {
    outb(0x70, reg);
    inb(0x71)
}

unsafe fn is_updating() -> bool {
    outb(0x70, 0x0A);
    (inb(0x71) & 0x80) != 0
}

fn bcd_to_bin(val: u8) -> u8 {
    ((val >> 4) * 10) + (val & 0x0F)
}

pub fn read_datetime() -> DateTime {
    unsafe {
        for _ in 0..10_000 {
            if !is_updating() {
                break;
            }
        }
        let mut sec = read_cmos(0x00);
        let mut min = read_cmos(0x02);
        let mut hour = read_cmos(0x04);
        let mut day = read_cmos(0x07);
        let mut month = read_cmos(0x08);
        let mut year = read_cmos(0x09) as u16;
        let reg_b = read_cmos(0x0B);

        if (reg_b & 0x04) == 0 {
            sec = bcd_to_bin(sec);
            min = bcd_to_bin(min);
            let pm = (hour & 0x80) != 0;
            hour = bcd_to_bin(hour & 0x7F);
            if (reg_b & 0x02) == 0 && pm {
                hour = (hour % 12) + 12;
            }
            day = bcd_to_bin(day);
            month = bcd_to_bin(month);
            year = bcd_to_bin(year as u8) as u16;
        }
        DateTime {
            year: 2000 + year,
            month: month.clamp(1, 12),
            day: day.clamp(1, 31),
            hour: hour.min(23),
            min: min.min(59),
            sec: sec.min(59),
        }
    }
}
