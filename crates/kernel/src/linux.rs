//! Minimal Linux x86_64 compatibility layer for KrabOS 0.6 Aurora.
//! Loads static ELF64 (ET_EXEC / ET_DYN PIE) binaries and handles core Linux
//! `syscall` ABI calls (`write`, `writev`, `uname`, `brk`, `mmap`, `arch_prctl`,
//! `getpid`, `getuid`, `clock_gettime`, `getrandom`, `exit`, `exit_group`, ...).
//!
//! Runs inside a dedicated 2 MiB arena with an isolated stack and catches
//! `exit`/`exit_group` cleanly back into the KrabOS Aurora desktop.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

use common::elf64::{self, ElfError};
use common::uefi::serial_write_str;

/// Embedded genuine static Linux x86_64 ELF64 sample (works on real Linux too).
pub const HELLO_ELF: &[u8] = include_bytes!("../linux_apps/HELLO.ELF");

const ARENA_SIZE: usize = 2 * 1024 * 1024;
const USER_STACK_SIZE: usize = 64 * 1024;
const HEAP_SIZE: usize = 512 * 1024;
const STDOUT_CAP: usize = 4096;

#[repr(C, align(4096))]
struct Arena([u8; ARENA_SIZE]);

#[repr(C, align(16))]
struct UserStack([u8; USER_STACK_SIZE]);

#[repr(C, align(4096))]
struct Heap([u8; HEAP_SIZE]);

static mut ELF_ARENA: Arena = Arena([0; ARENA_SIZE]);
static mut USER_STACK: UserStack = UserStack([0; USER_STACK_SIZE]);
static mut LINUX_HEAP: Heap = Heap([0; HEAP_SIZE]);
static mut HEAP_BRK: usize = 0;

static mut STDOUT_BUF: [u8; STDOUT_CAP] = [0; STDOUT_CAP];
static mut STDOUT_LEN: usize = 0;
static mut FILE_BUF: [u8; 65536] = [0; 65536];
static SYSCALL_READY: AtomicBool = AtomicBool::new(false);

pub fn file_buf_mut() -> &'static mut [u8; 65536] {
    unsafe { &mut *core::ptr::addr_of_mut!(FILE_BUF) }
}

#[no_mangle]
static mut KRABOS_SAVED_KRSP: u64 = 0;
static LAST_EXIT_CODE: AtomicI64 = AtomicI64::new(0);
static SYSCALL_COUNT: AtomicU64 = AtomicU64::new(0);

// MSR constants
const MSR_EFER: u32 = 0xC000_0080;
const MSR_STAR: u32 = 0xC000_0081;
const MSR_LSTAR: u32 = 0xC000_0082;
const MSR_SFMASK: u32 = 0xC000_0084;
const MSR_FS_BASE: u32 = 0xC000_0100;

// Linux syscall numbers (x86_64)
const SYS_READ: u64 = 0;
const SYS_WRITE: u64 = 1;
const SYS_CLOSE: u64 = 3;
const SYS_FSTAT: u64 = 5;
const SYS_LSEEK: u64 = 8;
const SYS_MMAP: u64 = 9;
const SYS_MUNMAP: u64 = 11;
const SYS_BRK: u64 = 12;
const SYS_IOCTL: u64 = 16;
const SYS_WRITEV: u64 = 20;
const SYS_GETPID: u64 = 39;
const SYS_EXIT: u64 = 60;
const SYS_UNAME: u64 = 63;
const SYS_GETUID: u64 = 102;
const SYS_GETGID: u64 = 104;
const SYS_GETEUID: u64 = 107;
const SYS_GETEGID: u64 = 108;
const SYS_ARCH_PRCTL: u64 = 158;
const SYS_SET_TID_ADDRESS: u64 = 218;
const SYS_CLOCK_GETTIME: u64 = 228;
const SYS_EXIT_GROUP: u64 = 231;
const SYS_OPENAT: u64 = 257;
const SYS_SET_ROBUST_LIST: u64 = 273;
const SYS_GETRANDOM: u64 = 318;

// Negative Linux errno values
const ENOENT: i64 = -2;
const EBADF: i64 = -9;
const ENOMEM: i64 = -12;
const EFAULT: i64 = -14;
const EINVAL: i64 = -22;
const ENOTTY: i64 = -25;
const ENOSYS: i64 = -38;

const ARCH_SET_FS: u64 = 0x1002;
const ARCH_GET_FS: u64 = 0x1003;

#[inline]
unsafe fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags));
    ((hi as u64) << 32) | (lo as u64)
}

#[inline]
unsafe fn wrmsr(msr: u32, val: u64) {
    let lo = val as u32;
    let hi = (val >> 32) as u32;
    asm!("wrmsr", in("ecx") msr, in("eax") lo, in("edx") hi, options(nomem, nostack, preserves_flags));
}

pub fn init() {
    if SYSCALL_READY.swap(true, Ordering::SeqCst) {
        return;
    }
    unsafe {
        let efer = rdmsr(MSR_EFER);
        wrmsr(MSR_EFER, efer | 1); // EFER.SCE
        wrmsr(MSR_STAR, 0x0008_0008_0000_0000);
        wrmsr(MSR_LSTAR, krabos_linux_syscall_entry as *const () as u64);
        wrmsr(MSR_SFMASK, 0x200); // Mask IF on syscall entry
    }
    serial_write_str("[LINUX] x86_64 ELF64 + syscall compatibility layer ready (LSTAR set)\n");
}

#[repr(C)]
struct SyscallArgs {
    nr: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
}

global_asm!(
    ".global krabos_linux_syscall_entry",
    "krabos_linux_syscall_entry:",
    // Preserve caller return RIP (rcx) and RFLAGS (r11) plus callee-saved regs
    "push rcx",
    "push r11",
    "push rbp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    // Check exit(60) / exit_group(231) fast path
    "cmp rax, 60",
    "je .L_krabos_linux_exit",
    "cmp rax, 231",
    "je .L_krabos_linux_exit",
    // Build SyscallArgs on stack: nr, a1..a6
    "mov rbp, rsp",
    "and rsp, -16",
    "sub rsp, 64",
    "mov [rsp + 0], rax",
    "mov [rsp + 8], rdi",
    "mov [rsp + 16], rsi",
    "mov [rsp + 24], rdx",
    "mov [rsp + 32], r10",
    "mov [rsp + 40], r8",
    "mov [rsp + 48], r9",
    "mov rdi, rsp",
    "call krabos_linux_syscall_dispatch",
    "mov rsp, rbp",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "pop r11",
    "pop rcx",
    "push r11",
    "popfq",
    "jmp rcx",
    ".L_krabos_linux_exit:",
    "mov rax, rdi",
    "mov rsp, [rip + KRABOS_SAVED_KRSP]",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "popfq",
    "ret",
    ".global krabos_linux_enter",
    "krabos_linux_enter:",
    // rdi = entry_addr, rsi = user_rsp
    "pushfq",
    "push rbp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov [rip + KRABOS_SAVED_KRSP], rsp",
    "mov rsp, rsi",
    "xor rax, rax",
    "xor rbx, rbx",
    "xor rcx, rcx",
    "xor rdx, rdx",
    "xor rsi, rsi",
    "xor rbp, rbp",
    "xor r8, r8",
    "xor r9, r9",
    "xor r10, r10",
    "xor r11, r11",
    "xor r12, r12",
    "xor r13, r13",
    "xor r14, r14",
    "xor r15, r15",
    "mov r10, rdi",
    "xor rdi, rdi",
    "jmp r10",
);

extern "C" {
    fn krabos_linux_syscall_entry();
    fn krabos_linux_enter(entry: u64, user_rsp: u64) -> i64;
}

fn append_stdout(bytes: &[u8]) {
    unsafe {
        let mut pos = STDOUT_LEN;
        for &b in bytes {
            if pos >= STDOUT_CAP {
                break;
            }
            STDOUT_BUF[pos] = b;
            pos += 1;
        }
        STDOUT_LEN = pos;
    }
    if let Ok(s) = core::str::from_utf8(bytes) {
        serial_write_str(s);
    }
}

fn write_cstr_field(dst: &mut [u8], s: &[u8]) {
    for b in dst.iter_mut() {
        *b = 0;
    }
    let n = s.len().min(dst.len().saturating_sub(1));
    dst[..n].copy_from_slice(&s[..n]);
}

#[no_mangle]
extern "sysv64" fn krabos_linux_syscall_dispatch(args: &SyscallArgs) -> i64 {
    SYSCALL_COUNT.fetch_add(1, Ordering::Relaxed);
    match args.nr {
        SYS_READ => 0, // EOF on stdin
        SYS_WRITE => {
            let fd = args.a1;
            let ptr = args.a2 as *const u8;
            let len = (args.a3 as usize).min(4096);
            if fd != 1 && fd != 2 {
                return EBADF;
            }
            if ptr.is_null() {
                return EFAULT;
            }
            let slice = unsafe { core::slice::from_raw_parts(ptr, len) };
            append_stdout(slice);
            len as i64
        }
        SYS_WRITEV => {
            let fd = args.a1;
            let iov_ptr = args.a2 as *const [u64; 2];
            let iovcnt = (args.a3 as usize).min(64);
            if fd != 1 && fd != 2 {
                return EBADF;
            }
            if iov_ptr.is_null() {
                return EFAULT;
            }
            let mut total = 0i64;
            for i in 0..iovcnt {
                let pair = unsafe { *iov_ptr.add(i) };
                let base = pair[0] as *const u8;
                let len = pair[1] as usize;
                if !base.is_null() && len > 0 {
                    let slice = unsafe { core::slice::from_raw_parts(base, len.min(4096)) };
                    append_stdout(slice);
                    total += slice.len() as i64;
                }
            }
            total
        }
        SYS_CLOSE => 0,
        SYS_FSTAT => 0,
        SYS_LSEEK => 0,
        SYS_IOCTL => ENOTTY,
        SYS_OPENAT => ENOENT,
        SYS_BRK => unsafe {
            let base = core::ptr::addr_of!(LINUX_HEAP) as usize;
            let req = args.a1 as usize;
            if req == 0 {
                return (base + HEAP_BRK) as i64;
            }
            if req >= base && req <= base + HEAP_SIZE {
                HEAP_BRK = req - base;
            }
            (base + HEAP_BRK) as i64
        },
        SYS_MMAP => unsafe {
            let len = (args.a2 as usize + 4095) & !4095;
            if len == 0 || HEAP_BRK + len > HEAP_SIZE {
                return ENOMEM;
            }
            let base = core::ptr::addr_of!(LINUX_HEAP) as usize;
            let addr = base + HEAP_BRK;
            core::ptr::write_bytes(addr as *mut u8, 0, len);
            HEAP_BRK += len;
            addr as i64
        },
        SYS_MUNMAP => 0,
        SYS_GETPID | SYS_SET_TID_ADDRESS => 42,
        SYS_GETUID | SYS_GETGID | SYS_GETEUID | SYS_GETEGID => 0,
        SYS_SET_ROBUST_LIST => 0,
        SYS_UNAME => {
            let ptr = args.a1 as *mut u8;
            if ptr.is_null() {
                return EFAULT;
            }
            unsafe {
                let buf = core::slice::from_raw_parts_mut(ptr, 65 * 6);
                write_cstr_field(&mut buf[0..65], b"Linux");
                write_cstr_field(&mut buf[65..130], b"krabos");
                write_cstr_field(&mut buf[130..195], b"6.6.0-krabos-compat");
                write_cstr_field(&mut buf[195..260], b"#1 KrabOS 0.6 Aurora");
                write_cstr_field(&mut buf[260..325], b"x86_64");
                write_cstr_field(&mut buf[325..390], b"(none)");
            }
            0
        }
        SYS_ARCH_PRCTL => unsafe {
            match args.a1 {
                ARCH_SET_FS => {
                    wrmsr(MSR_FS_BASE, args.a2);
                    0
                }
                ARCH_GET_FS => {
                    let out = args.a2 as *mut u64;
                    if out.is_null() {
                        EFAULT
                    } else {
                        *out = rdmsr(MSR_FS_BASE);
                        0
                    }
                }
                _ => EINVAL,
            }
        },
        SYS_CLOCK_GETTIME => {
            let tp = args.a2 as *mut i64;
            if tp.is_null() {
                return EFAULT;
            }
            let ticks = crate::arch::TICKS.load(Ordering::Relaxed);
            unsafe {
                *tp.add(0) = (ticks / 100) as i64;
                *tp.add(1) = ((ticks % 100) * 10_000_000) as i64;
            }
            0
        }
        SYS_GETRANDOM => {
            let buf = args.a1 as *mut u8;
            let len = (args.a2 as usize).min(256);
            if buf.is_null() {
                return EFAULT;
            }
            let mut s = crate::arch::read_tsc() | 1;
            for i in 0..len {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                unsafe { *buf.add(i) = s as u8 };
            }
            len as i64
        }
        _ => ENOSYS,
    }
}

pub struct RunResult {
    pub exit_code: i64,
    pub syscalls: u64,
    pub stdout: &'static [u8],
}

/// Validate, load, and execute a static Linux x86_64 ELF64 binary.
pub fn run_elf(data: &[u8], argv0: &str) -> Result<RunResult, ElfError> {
    if !SYSCALL_READY.load(Ordering::SeqCst) {
        init();
    }
    let info = elf64::validate_elf64(data, ARENA_SIZE as u64)?;
    let entry_addr = unsafe {
        STDOUT_LEN = 0;
        HEAP_BRK = 0;
        let arena = &mut *core::ptr::addr_of_mut!(ELF_ARENA.0);
        let entry_off = elf64::load_into_arena(data, &info, arena)?;
        (arena.as_ptr() as u64) + (entry_off as u64)
    };

    // Build minimal Linux initial stack: argc=1, argv[0], NULL, envp=NULL, auxv={AT_PAGESZ, AT_NULL}
    let user_rsp = unsafe {
        let st = &mut *core::ptr::addr_of_mut!(USER_STACK.0);
        for b in st.iter_mut() {
            *b = 0;
        }
        let top = (st.as_ptr() as usize) + USER_STACK_SIZE;
        let ab = argv0.as_bytes();
        let alen = ab.len().min(63);
        let arg_str_addr = (top - 64) & !15;
        core::ptr::copy_nonoverlapping(ab.as_ptr(), arg_str_addr as *mut u8, alen);
        *((arg_str_addr + alen) as *mut u8) = 0;

        // 8 u64 words = 64 bytes (16-byte aligned!)
        let sp = (arg_str_addr - 64) & !15;
        let w = sp as *mut u64;
        *w.add(0) = 1; // argc
        *w.add(1) = arg_str_addr as u64; // argv[0]
        *w.add(2) = 0; // argv NULL
        *w.add(3) = 0; // envp NULL
        *w.add(4) = 6; // AT_PAGESZ
        *w.add(5) = 4096;
        *w.add(6) = 0; // AT_NULL
        *w.add(7) = 0;
        sp as u64
    };

    SYSCALL_COUNT.store(0, Ordering::Relaxed);
    serial_write_str("[LINUX] Executing ELF64: ");
    serial_write_str(argv0);
    serial_write_str("\n");

    let exit_code = unsafe {
        crate::arch::cli();
        krabos_linux_enter(entry_addr, user_rsp)
    };

    LAST_EXIT_CODE.store(exit_code, Ordering::Relaxed);
    let syscalls = SYSCALL_COUNT.load(Ordering::Relaxed);
    let stdout = unsafe {
        core::slice::from_raw_parts(core::ptr::addr_of!(STDOUT_BUF) as *const u8, STDOUT_LEN)
    };
    Ok(RunResult {
        exit_code,
        syscalls,
        stdout,
    })
}
