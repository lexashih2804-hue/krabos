//! Minimal raw UEFI 2.x ABI bindings (x86_64) — zero external crates.
//! Table offsets match the UEFI Specification exactly.

use core::ffi::c_void;

pub type Handle = *mut c_void;
pub type Status = usize;

pub const EFI_SUCCESS: Status = 0;
pub const EFI_NOT_READY: Status = 0x8000_0000_0000_0006;
pub const EFI_BUFFER_TOO_SMALL: Status = 0x8000_0000_0000_0005;

pub const EFI_OPEN_PROTOCOL_BY_HANDLE_PROTOCOL: u32 = 0x0000_0001;
pub const BY_PROTOCOL: usize = 2;

// Memory allocation types
pub const ALLOCATE_ANY_PAGES: usize = 0;
pub const EFI_LOADER_CODE: usize = 1;
pub const EFI_LOADER_DATA: usize = 2;
pub const EFI_CONVENTIONAL_MEMORY: u32 = 7;

// Reset types
pub const RESET_COLD: usize = 0;
pub const RESET_SHUTDOWN: usize = 2;

// File modes
pub const EFI_FILE_MODE_READ: u64 = 0x0000_0000_0000_0001;

// Scan codes (SimpleTextInput)
pub const SCAN_UP: u16 = 0x01;
pub const SCAN_DOWN: u16 = 0x02;
pub const SCAN_RIGHT: u16 = 0x03;
pub const SCAN_LEFT: u16 = 0x04;
pub const SCAN_ESC: u16 = 0x17;
pub const SCAN_F1: u16 = 0x0B;
pub const SCAN_F2: u16 = 0x0C;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

pub const GRAPHICS_OUTPUT_PROTOCOL_GUID: Guid = Guid {
    data1: 0x9042_A9DE,
    data2: 0x23DC,
    data3: 0x4A38,
    data4: [0x96, 0xFB, 0x7A, 0xDE, 0xD0, 0x80, 0x51, 0x6A],
};

pub const SIMPLE_FILE_SYSTEM_PROTOCOL_GUID: Guid = Guid {
    data1: 0x964E_5B22,
    data2: 0x6459,
    data3: 0x11D2,
    data4: [0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B],
};

pub const LOADED_IMAGE_PROTOCOL_GUID: Guid = Guid {
    data1: 0x5B1B_31A1,
    data2: 0x9562,
    data3: 0x11D2,
    data4: [0x8E, 0x3F, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B],
};

pub const BLOCK_IO_PROTOCOL_GUID: Guid = Guid {
    data1: 0x964E_5B21,
    data2: 0x6459,
    data3: 0x11D2,
    data4: [0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B],
};

pub const ACPI_20_TABLE_GUID: Guid = Guid {
    data1: 0x8868_E871,
    data2: 0xE4F1,
    data3: 0x11D3,
    data4: [0xBC, 0x22, 0x00, 0x80, 0xC7, 0x3C, 0x88, 0x81],
};

pub const ACPI_10_TABLE_GUID: Guid = Guid {
    data1: 0xEB9D_2D30,
    data2: 0x2D88,
    data3: 0x11D3,
    data4: [0x9A, 0x16, 0x00, 0x90, 0x27, 0x3F, 0xC1, 0x4D],
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct TableHeader {
    pub signature: u64,
    pub revision: u32,
    pub header_size: u32,
    pub crc32: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct InputKey {
    pub scan_code: u16,
    pub unicode_char: u16,
}

#[repr(C)]
pub struct SimpleTextInput {
    pub reset: extern "efiapi" fn(*mut SimpleTextInput, bool) -> Status,
    pub read_key_stroke: extern "efiapi" fn(*mut SimpleTextInput, *mut InputKey) -> Status,
    pub wait_for_key: *mut c_void,
}

#[repr(C)]
pub struct SimpleTextOutput {
    pub reset: extern "efiapi" fn(*mut SimpleTextOutput, bool) -> Status,
    pub output_string: extern "efiapi" fn(*mut SimpleTextOutput, *const u16) -> Status,
    _test_string: *const c_void,
    _query_mode: *const c_void,
    _set_mode: *const c_void,
    _set_attribute: *const c_void,
    pub clear_screen: extern "efiapi" fn(*mut SimpleTextOutput) -> Status,
    _set_cursor_position: *const c_void,
    _enable_cursor: *const c_void,
    _mode: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryDescriptor {
    pub typ: u32,
    pub _pad: u32,
    pub physical_start: u64,
    pub virtual_start: u64,
    pub number_of_pages: u64,
    pub attribute: u64,
}

#[repr(C)]
pub struct BootServices {
    pub hdr: TableHeader,
    // Task Priority Services (2)
    _raise_tpl: *const c_void,
    _restore_tpl: *const c_void,
    // Memory Services (5)
    pub allocate_pages: extern "efiapi" fn(usize, usize, usize, *mut u64) -> Status,
    pub free_pages: extern "efiapi" fn(u64, usize) -> Status,
    pub get_memory_map: extern "efiapi" fn(
        *mut usize,
        *mut MemoryDescriptor,
        *mut usize,
        *mut usize,
        *mut u32,
    ) -> Status,
    pub allocate_pool: extern "efiapi" fn(usize, usize, *mut *mut c_void) -> Status,
    pub free_pool: extern "efiapi" fn(*mut c_void) -> Status,
    // Event & Timer Services (6)
    _create_event: *const c_void,
    _set_timer: *const c_void,
    pub wait_for_event: extern "efiapi" fn(usize, *const *mut c_void, *mut usize) -> Status,
    _signal_event: *const c_void,
    _close_event: *const c_void,
    _check_event: *const c_void,
    // Protocol Handler Services (9)
    _install_protocol_interface: *const c_void,
    _reinstall_protocol_interface: *const c_void,
    _uninstall_protocol_interface: *const c_void,
    pub handle_protocol: extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void) -> Status,
    _reserved: *const c_void,
    _register_protocol_notify: *const c_void,
    _locate_handle: *const c_void,
    _locate_device_path: *const c_void,
    _install_configuration_table: *const c_void,
    // Image Services (5)
    _load_image: *const c_void,
    _start_image: *const c_void,
    pub exit: extern "efiapi" fn(Handle, Status, usize, *const u16) -> Status,
    _unload_image: *const c_void,
    pub exit_boot_services: extern "efiapi" fn(Handle, usize) -> Status,
    // Misc Services (4)
    _get_next_monotonic_count: *const c_void,
    pub stall: extern "efiapi" fn(usize) -> Status,
    pub set_watchdog_timer: extern "efiapi" fn(usize, u64, usize, *const u16) -> Status,
    // DriverSupport Services (2)
    pub connect_controller: *const c_void,
    _disconnect_controller: *const c_void,
    // Open and Close Protocol Services (3)
    pub open_protocol:
        extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void, Handle, Handle, u32) -> Status,
    _close_protocol: *const c_void,
    _open_protocol_information: *const c_void,
    // Library Services (3)
    _protocols_per_handle: *const c_void,
    pub locate_handle_buffer:
        extern "efiapi" fn(usize, *const Guid, *const c_void, *mut usize, *mut *mut Handle) -> Status,
    pub locate_protocol: extern "efiapi" fn(*const Guid, *const c_void, *mut *mut c_void) -> Status,
}

#[repr(C)]
pub struct RuntimeServices {
    pub hdr: TableHeader,
    _get_time: *const c_void,
    _set_time: *const c_void,
    _get_wakeup_time: *const c_void,
    _set_wakeup_time: *const c_void,
    _set_virtual_address_map: *const c_void,
    _convert_pointer: *const c_void,
    _get_variable: *const c_void,
    _get_next_variable_name: *const c_void,
    _set_variable: *const c_void,
    _get_next_high_monotonic_count: *const c_void,
    pub reset_system: extern "efiapi" fn(usize, Status, usize, *const c_void) -> !,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ConfigurationTable {
    pub vendor_guid: Guid,
    pub vendor_table: *mut c_void,
}

#[repr(C)]
pub struct SystemTable {
    pub hdr: TableHeader,
    pub firmware_vendor: *const u16,
    pub firmware_revision: u32,
    pub _pad: u32,
    pub console_in_handle: Handle,
    pub con_in: *mut SimpleTextInput,
    pub console_out_handle: Handle,
    pub con_out: *mut SimpleTextOutput,
    pub standard_error_handle: Handle,
    pub std_err: *mut SimpleTextOutput,
    pub runtime_services: *mut RuntimeServices,
    pub boot_services: *mut BootServices,
    pub number_of_table_entries: usize,
    pub configuration_table: *mut ConfigurationTable,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PixelBitmask {
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
    pub reserved_mask: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GraphicsOutputModeInfo {
    pub version: u32,
    pub horizontal_resolution: u32,
    pub vertical_resolution: u32,
    pub pixel_format: u32, // 0 = RGBX, 1 = BGRX
    pub pixel_information: PixelBitmask,
    pub pixels_per_scan_line: u32,
}

#[repr(C)]
pub struct GraphicsOutputMode {
    pub max_mode: u32,
    pub mode: u32,
    pub info: *mut GraphicsOutputModeInfo,
    pub size_of_info: usize,
    pub frame_buffer_base: u64,
    pub frame_buffer_size: usize,
}

#[repr(C)]
pub struct GraphicsOutputProtocol {
    pub query_mode: extern "efiapi" fn(
        *mut GraphicsOutputProtocol,
        u32,
        *mut usize,
        *mut *mut GraphicsOutputModeInfo,
    ) -> Status,
    pub set_mode: extern "efiapi" fn(*mut GraphicsOutputProtocol, u32) -> Status,
    _blt: *const c_void,
    pub mode: *mut GraphicsOutputMode,
}

#[repr(C)]
pub struct LoadedImageProtocol {
    pub revision: u32,
    pub _pad: u32,
    pub parent_handle: Handle,
    pub system_table: *mut SystemTable,
    pub device_handle: Handle,
    _file_path: *const c_void,
    _reserved: *const c_void,
    pub load_options_size: u32,
    _pad2: u32,
    pub load_options: *const c_void,
    pub image_base: *mut c_void,
    pub image_size: u64,
}

#[repr(C)]
pub struct SimpleFileSystemProtocol {
    pub revision: u64,
    pub open_volume: extern "efiapi" fn(*mut SimpleFileSystemProtocol, *mut *mut FileProtocol) -> Status,
}

#[repr(C)]
pub struct FileProtocol {
    pub revision: u64,
    pub open: extern "efiapi" fn(*mut FileProtocol, *mut *mut FileProtocol, *const u16, u64, u64) -> Status,
    pub close: extern "efiapi" fn(*mut FileProtocol) -> Status,
    _delete: *const c_void,
    pub read: extern "efiapi" fn(*mut FileProtocol, *mut usize, *mut c_void) -> Status,
    pub write: extern "efiapi" fn(*mut FileProtocol, *mut usize, *const c_void) -> Status,
    pub get_position: extern "efiapi" fn(*mut FileProtocol, *mut u64) -> Status,
    pub set_position: extern "efiapi" fn(*mut FileProtocol, u64) -> Status,
    pub get_info: extern "efiapi" fn(*mut FileProtocol, *const Guid, *mut usize, *mut c_void) -> Status,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BlockIoMedia {
    pub media_id: u32,
    pub removable_media: bool,
    pub media_present: bool,
    pub logical_partition: bool,
    pub read_only: bool,
    pub write_caching: bool,
    pub _pad: [u8; 3],
    pub block_size: u32,
    pub io_align: u32,
    pub _pad2: u32,
    pub last_block: u64,
}

#[repr(C)]
pub struct BlockIoProtocol {
    pub revision: u64,
    pub media: *mut BlockIoMedia,
    pub reset: extern "efiapi" fn(*mut BlockIoProtocol, bool) -> Status,
    pub read_blocks:
        extern "efiapi" fn(*mut BlockIoProtocol, u32, u64, usize, *mut c_void) -> Status,
    pub write_blocks:
        extern "efiapi" fn(*mut BlockIoProtocol, u32, u64, usize, *const c_void) -> Status,
    pub flush_blocks: extern "efiapi" fn(*mut BlockIoProtocol) -> Status,
}

/// Write a byte to COM1 serial port (0x3F8) for clean VMware serial logging.
#[cfg(target_arch = "x86_64")]
#[inline]
pub fn serial_init() {
    unsafe {
        outb(0x3F8 + 1, 0x00); // disable interrupts
        outb(0x3F8 + 3, 0x80); // DLAB
        outb(0x3F8 + 0, 0x01); // 115200 baud
        outb(0x3F8 + 1, 0x00);
        outb(0x3F8 + 3, 0x03); // 8N1
        outb(0x3F8 + 2, 0xC7); // FIFO
        outb(0x3F8 + 4, 0x0B); // IRQs/RTS/DSR
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
pub fn serial_write_byte(b: u8) {
    unsafe {
        for _ in 0..10_000 {
            if inb(0x3F8 + 5) & 0x20 != 0 {
                break;
            }
        }
        outb(0x3F8, b);
    }
}

#[cfg(target_arch = "x86_64")]
pub fn serial_write_str(s: &str) {
    for b in s.bytes() {
        if b == b'\n' {
            serial_write_byte(b'\r');
        }
        serial_write_byte(b);
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn outb(port: u16, val: u8) {
    core::arch::asm!("out dx, al", in("dx") port, in("al") val, options(nomem, nostack, preserves_flags));
}

#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn inb(port: u16) -> u8 {
    let val: u8;
    core::arch::asm!("in al, dx", in("dx") port, out("al") val, options(nomem, nostack, preserves_flags));
    val
}

pub fn find_rsdp(st: &SystemTable) -> u64 {
    if st.configuration_table.is_null() {
        return 0;
    }
    let mut fallback = 0u64;
    for i in 0..st.number_of_table_entries {
        let entry = unsafe { *st.configuration_table.add(i) };
        if entry.vendor_guid == ACPI_20_TABLE_GUID {
            return entry.vendor_table as u64;
        }
        if entry.vendor_guid == ACPI_10_TABLE_GUID {
            fallback = entry.vendor_table as u64;
        }
    }
    fallback
}

/// Set up GOP preferring 1024x768 (or 1280x720) 32bpp RGBX/BGRX, else keep current mode.
pub unsafe fn init_gop(bs: &BootServices) -> Option<(*mut GraphicsOutputProtocol, crate::bootinfo::FramebufferInfo)> {
    let mut gop_ptr: *mut c_void = core::ptr::null_mut();
    let status = (bs.locate_protocol)(&GRAPHICS_OUTPUT_PROTOCOL_GUID, core::ptr::null(), &mut gop_ptr);
    if status != EFI_SUCCESS || gop_ptr.is_null() {
        return None;
    }
    let gop = gop_ptr as *mut GraphicsOutputProtocol;
    let mode = &*(*gop).mode;

    let mut best_mode: Option<u32> = None;
    let mut best_score: i32 = -1;
    for m in 0..mode.max_mode {
        let mut info_size = 0usize;
        let mut info_ptr: *mut GraphicsOutputModeInfo = core::ptr::null_mut();
        if ((*gop).query_mode)(gop, m, &mut info_size, &mut info_ptr) != EFI_SUCCESS || info_ptr.is_null() {
            continue;
        }
        let info = &*info_ptr;
        if info.pixel_format != 0 && info.pixel_format != 1 {
            continue;
        }
        let score = match (info.horizontal_resolution, info.vertical_resolution) {
            (1024, 768) => 100,
            (1280, 720) => 95,
            (1280, 800) => 90,
            (800, 600) => 80,
            (1280, 1024) => 75,
            (1920, 1080) => 70,
            (w, h) if w >= 800 && h >= 600 && w <= 1600 => 50,
            _ => 10,
        };
        if score > best_score {
            best_score = score;
            best_mode = Some(m);
        }
    }
    if let Some(m) = best_mode {
        if m != mode.mode {
            let _ = ((*gop).set_mode)(gop, m);
        }
    }

    let cur = &*(*gop).mode;
    let info = &*cur.info;
    let fb = crate::bootinfo::FramebufferInfo {
        base: cur.frame_buffer_base,
        size: cur.frame_buffer_size as u64,
        width: info.horizontal_resolution,
        height: info.vertical_resolution,
        stride: info.pixels_per_scan_line,
        is_bgr: if info.pixel_format == 1 { 1 } else { 0 },
        _pad: [0; 7],
    };
    Some((gop, fb))
}
