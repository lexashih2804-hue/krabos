//! Shared VMware `vmmouse` absolute pointer driver (backdoor I/O port 0x5658).
//! Reused by both the UEFI Installer and the bare-metal KrabOS kernel.

use core::arch::asm;

const VMWARE_MAGIC: u32 = 0x564D_5868;
const VMWARE_PORT: u16 = 0x5658;
const CMD_GETVERSION: u32 = 10;
const CMD_ABSPOINTER_DATA: u32 = 39;
const CMD_ABSPOINTER_STATUS: u32 = 40;
const CMD_ABSPOINTER_COMMAND: u32 = 41;
const VMMOUSE_READ_ID: u32 = 0x4541_4552;
const VMMOUSE_REQUEST_ABSOLUTE: u32 = 0x5342_4152;
const VMMOUSE_VERSION: u32 = 0x3442_554A;

pub const VMMOUSE_LEFT_BUTTON: u32 = 0x20;
pub const VMMOUSE_RIGHT_BUTTON: u32 = 0x10;

#[derive(Clone, Copy)]
pub struct VmMouseEvent {
    pub x: i32,
    pub y: i32,
    pub left: bool,
    pub right: bool,
}

#[inline]
unsafe fn vmware_cmd(cmd: u32, arg: u32) -> (u32, u32, u32, u32) {
    let mut eax: u32;
    let mut ebx: u32;
    let mut ecx: u32;
    let mut edx: u32;
    asm!(
        "push rbx",
        "mov ebx, {arg:e}",
        "in eax, dx",
        "mov {ebx_out:e}, ebx",
        "pop rbx",
        arg = in(reg) arg,
        ebx_out = out(reg) ebx,
        inout("eax") VMWARE_MAGIC => eax,
        inout("ecx") cmd => ecx,
        inout("edx") VMWARE_PORT as u32 => edx,
        options(nomem, preserves_flags)
    );
    (eax, ebx, ecx, edx)
}

/// Returns true if VMware backdoor is present and `vmmouse` switched to absolute mode.
pub unsafe fn init() -> bool {
    let (eax, ebx, _, _) = vmware_cmd(CMD_GETVERSION, 0);
    if eax == 0xFFFF_FFFF || ebx != VMWARE_MAGIC {
        return false;
    }
    let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_READ_ID);
    let (status, _, _, _) = vmware_cmd(CMD_ABSPOINTER_STATUS, 0);
    if (status & 0xFFFF_0000) == 0xFFFF_0000 || (status & 0xFFFF) == 0 {
        return false;
    }
    let (ver, _, _, _) = vmware_cmd(CMD_ABSPOINTER_DATA, 1);
    if ver != VMMOUSE_VERSION {
        return false;
    }
    let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_REQUEST_ABSOLUTE);
    true
}

/// Poll one absolute event (returns `Err(())` if device reported an error).
pub unsafe fn poll(max_x: i32, max_y: i32) -> Result<Option<VmMouseEvent>, ()> {
    let (status, _, _, _) = vmware_cmd(CMD_ABSPOINTER_STATUS, 0);
    if (status & 0xFFFF_0000) == 0xFFFF_0000 {
        return Err(());
    }
    if (status & 0xFFFF) < 4 {
        return Ok(None);
    }
    let (flags, abs_x, abs_y, _) = vmware_cmd(CMD_ABSPOINTER_DATA, 4);
    let mx = max_x.max(1) as u64;
    let my = max_y.max(1) as u64;
    let nx = (((abs_x as u64) * (mx + 1)) >> 16).min(mx) as i32;
    let ny = (((abs_y as u64) * (my + 1)) >> 16).min(my) as i32;
    Ok(Some(VmMouseEvent {
        x: nx,
        y: ny,
        left: (flags & VMMOUSE_LEFT_BUTTON) != 0,
        right: (flags & VMMOUSE_RIGHT_BUTTON) != 0,
    }))
}
