#!/usr/bin/env python3
"""Build KrabOS (kernel + bootloader + installer), test common, create EFI ISO & VMware VM."""

import os
import shutil
import struct
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import krabos_sign

ROOT = Path(__file__).resolve().parent.parent
TARGET_DIR = ROOT / "target"
DIST_DIR = ROOT / "dist"
VM_DIR = ROOT / "vm"

XORRISO = Path(r"D:\programmirovannie\Cosmos\Tools\xorriso\xorriso.exe")
VDISKMANAGER = Path(r"D:\Program Files (x86)\VMware\VMware Workstation\vmware-vdiskmanager.exe")

SECTOR_SIZE = 512


def run(cmd, env=None, cwd=None):
    print(f"+ {' '.join(str(c) for c in cmd)}")
    res = subprocess.run([str(c) for c in cmd], env=env, cwd=cwd)
    if res.returncode != 0:
        sys.exit(res.returncode)


def make_fat16_efi_img(efi_bytes: bytes, out_path: Path, size_mb: int = 8) -> None:
    """Create a strictly valid FAT16 image containing \\EFI\\BOOT\\BOOTX64.EFI."""
    total_sectors = (size_mb * 1024 * 1024) // SECTOR_SIZE
    reserved = 1
    num_fats = 2
    root_entries = 512
    root_sectors = (root_entries * 32) // SECTOR_SIZE  # 32
    spc = 1
    fat_sectors = 64  # enough for 16384 clusters * 2 bytes / 512
    data_start = reserved + num_fats * fat_sectors + root_sectors
    data_sectors = total_sectors - data_start
    total_clusters = data_sectors // spc
    assert 4085 <= total_clusters < 65525, f"Bad FAT16 cluster count: {total_clusters}"

    img = bytearray(total_sectors * SECTOR_SIZE)

    # BPB
    img[0:3] = b"\xEB\x3C\x90"
    img[3:11] = b"KRABOS10"
    struct.pack_into("<H", img, 11, SECTOR_SIZE)
    img[13] = spc
    struct.pack_into("<H", img, 14, reserved)
    img[16] = num_fats
    struct.pack_into("<H", img, 17, root_entries)
    struct.pack_into("<H", img, 19, total_sectors if total_sectors < 65536 else 0)
    img[21] = 0xF8
    struct.pack_into("<H", img, 22, fat_sectors)
    struct.pack_into("<H", img, 24, 63)
    struct.pack_into("<H", img, 26, 255)
    struct.pack_into("<I", img, 32, 0 if total_sectors < 65536 else total_sectors)
    img[36] = 0x80
    img[38] = 0x29
    struct.pack_into("<I", img, 39, 0x4B524142)
    img[43:54] = b"KRABOS_INST"
    img[54:62] = b"FAT16   "
    img[510] = 0x55
    img[511] = 0xAA

    def cluster_off(c: int) -> int:
        return (data_start + (c - 2) * spc) * SECTOR_SIZE

    def set_fat(c: int, val: int) -> None:
        for fi in range(num_fats):
            off = (reserved + fi * fat_sectors) * SECTOR_SIZE + c * 2
            struct.pack_into("<H", img, off, val & 0xFFFF)

    def write_dir_entry(base_off: int, slot: int, name83: bytes, attr: int, cluster: int, size: int) -> None:
        off = base_off + slot * 32
        img[off : off + 11] = name83
        img[off + 11] = attr
        struct.pack_into("<H", img, off + 26, cluster)
        struct.pack_into("<I", img, off + 28, size)

    set_fat(0, 0xFFF8)
    set_fat(1, 0xFFFF)

    # Cluster 2: \EFI, Cluster 3: \EFI\BOOT, Cluster 4..: BOOTX64.EFI
    set_fat(2, 0xFFFF)
    set_fat(3, 0xFFFF)

    cluster_bytes = spc * SECTOR_SIZE
    num_efi_clusters = max(1, (len(efi_bytes) + cluster_bytes - 1) // cluster_bytes)
    for i in range(num_efi_clusters):
        c = 4 + i
        set_fat(c, c + 1 if i + 1 < num_efi_clusters else 0xFFFF)
    efi_off = cluster_off(4)
    img[efi_off : efi_off + len(efi_bytes)] = efi_bytes

    root_off = (reserved + num_fats * fat_sectors) * SECTOR_SIZE
    write_dir_entry(root_off, 0, b"KRABOS_INST", 0x08, 0, 0)
    write_dir_entry(root_off, 1, b"EFI        ", 0x10, 2, 0)

    efi_dir_off = cluster_off(2)
    write_dir_entry(efi_dir_off, 0, b".          ", 0x10, 2, 0)
    write_dir_entry(efi_dir_off, 1, b"..         ", 0x10, 0, 0)
    write_dir_entry(efi_dir_off, 2, b"BOOT       ", 0x10, 3, 0)

    boot_dir_off = cluster_off(3)
    write_dir_entry(boot_dir_off, 0, b".          ", 0x10, 3, 0)
    write_dir_entry(boot_dir_off, 1, b"..         ", 0x10, 2, 0)
    write_dir_entry(boot_dir_off, 2, b"BOOTX64 EFI", 0x20, 4, len(efi_bytes))

    out_path.write_bytes(img)
    print(f"Wrote FAT16 EFI boot image: {out_path} ({len(img)} bytes, {num_efi_clusters} EFI clusters)")


def write_vmx(vmx_path: Path, disk_name: str, iso_name: str | None) -> None:
    cdrom_block = ""
    if iso_name:
        cdrom_block = f"""sata0:1.present = "TRUE"
sata0:1.deviceType = "cdrom-image"
sata0:1.fileName = "{iso_name}"
sata0:1.startConnected = "TRUE"
"""
    vmx = f""".encoding = "UTF-8"
config.version = "8"
virtualHW.version = "21"
displayName = "KrabOS 0.6"
guestOS = "other-64"
firmware = "efi"
bios.bootOrder = "cdrom,hdd"
memsize = "512"
numvcpus = "1"
pciBridge0.present = "TRUE"
pciBridge4.present = "TRUE"
pciBridge4.virtualDev = "pcieRootPort"
pciBridge4.functions = "8"
sata0.present = "TRUE"
sata0:0.present = "TRUE"
sata0:0.fileName = "{disk_name}"
{cdrom_block}svga.present = "TRUE"
svga.autodetect = "TRUE"
serial0.present = "TRUE"
serial0.fileType = "file"
serial0.fileName = "serial.log"
serial0.startConnected = "TRUE"
"""
    vmx_path.write_text(vmx, encoding="utf-8")


def main() -> None:
    DIST_DIR.mkdir(parents=True, exist_ok=True)
    VM_DIR.mkdir(parents=True, exist_ok=True)

    # 1. Host unit tests for common (CRC32, config, GPT, FAT32)
    run(["cargo", "test", "-p", "common", "--features", "std"], cwd=ROOT)

    # 2. Build bare-metal ELF64 PIE kernel
    k_env = os.environ.copy()
    k_env["RUSTFLAGS"] = (
        "-C link-arg=-Tcrates/kernel/linker.ld "
        "-C relocation-model=pic -C link-arg=-pie -C link-arg=--no-dynamic-linker"
    )
    run(
        ["cargo", "build", "-p", "kernel", "--target", "x86_64-unknown-none", "--release"],
        env=k_env,
        cwd=ROOT,
    )
    kernel_bin = TARGET_DIR / "x86_64-unknown-none" / "release" / "kernel"
    assert kernel_bin.exists(), f"Missing {kernel_bin}"
    shutil.copy2(kernel_bin, DIST_DIR / "KERNEL.BIN")

    # 3. Build custom UEFI bootloader
    run(
        ["cargo", "build", "-p", "bootloader", "--target", "x86_64-unknown-uefi", "--release"],
        cwd=ROOT,
    )
    bootloader_efi = TARGET_DIR / "x86_64-unknown-uefi" / "release" / "bootloader.efi"
    assert bootloader_efi.exists(), f"Missing {bootloader_efi}"
    shutil.copy2(bootloader_efi, DIST_DIR / "BOOTX64.EFI")

    # 3b. Secure Boot: Authenticode-sign the bootloader first, so the installer
    # embeds the signed image (which it writes to \EFI\BOOT\BOOTX64.EFI).
    sign_key, sign_cert = krabos_sign.load_material(create=True)
    krabos_sign.sign_file(DIST_DIR / "BOOTX64.EFI", sign_key, sign_cert)

    # 4. Build custom UEFI installer (embedding signed bootloader + kernel)
    i_env = os.environ.copy()
    i_env["KRABOS_BOOTLOADER_EFI"] = str(DIST_DIR / "BOOTX64.EFI")
    i_env["KRABOS_KERNEL_BIN"] = str(kernel_bin)
    run(
        ["cargo", "build", "-p", "installer", "--target", "x86_64-unknown-uefi", "--release"],
        env=i_env,
        cwd=ROOT,
    )
    installer_efi = TARGET_DIR / "x86_64-unknown-uefi" / "release" / "installer.efi"
    assert installer_efi.exists(), f"Missing {installer_efi}"
    shutil.copy2(installer_efi, DIST_DIR / "INSTALLER.EFI")
    krabos_sign.sign_file(DIST_DIR / "INSTALLER.EFI", sign_key, sign_cert)
    krabos_sign.export_secureboot(sign_cert)

    print(f"Kernel:     {(DIST_DIR / 'KERNEL.BIN').stat().st_size} bytes")
    print(f"Bootloader: {(DIST_DIR / 'BOOTX64.EFI').stat().st_size} bytes (Authenticode-signed)")
    print(f"Installer:  {(DIST_DIR / 'INSTALLER.EFI').stat().st_size} bytes (Authenticode-signed)")
    print(f"Secure Boot cert: {DIST_DIR / 'secureboot' / 'KrabOS.cer'}")

    # 5. Stage ISO directory and create FAT16 EFI boot image (signed installer)
    iso_root = DIST_DIR / "iso_root"
    if iso_root.exists():
        shutil.rmtree(iso_root)
    (iso_root / "EFI" / "BOOT").mkdir(parents=True)
    signed_installer = (DIST_DIR / "INSTALLER.EFI").read_bytes()
    shutil.copy2(DIST_DIR / "INSTALLER.EFI", iso_root / "EFI" / "BOOT" / "BOOTX64.EFI")
    efiboot_img = iso_root / "efiboot.img"
    make_fat16_efi_img(signed_installer, efiboot_img, size_mb=8)

    # 6. Build bootable EFI ISO with xorriso (use relative paths to avoid non-ASCII issues)
    iso_name = "krabos-v0.6.iso"
    iso_out = DIST_DIR / iso_name
    if iso_out.exists():
        iso_out.unlink()
    run(
        [
            XORRISO,
            "-as", "mkisofs",
            "-R", "-J",
            "-V", "KRABOS_06_INST",
            "-e", "efiboot.img",
            "-no-emul-boot",
            "-isohybrid-gpt-basdat",
            "-o", iso_name,
            "iso_root",
        ],
        cwd=DIST_DIR,
    )
    print(f"Built ISO: {iso_out} ({iso_out.stat().st_size} bytes)")

    # 7. Copy to canonical names / VM folder when unlocked
    for dst in (DIST_DIR / "krabos-installer.iso", VM_DIR / "krabos-installer.iso"):
        try:
            shutil.copy2(iso_out, dst)
        except PermissionError:
            print(f"Note: {dst} is locked by a running VM; use {iso_out}.")
    vmdk_path = VM_DIR / "krabos.vmdk"
    if not vmdk_path.exists():
        run([VDISKMANAGER, "-c", "-s", "256MB", "-a", "lsilogic", "-t", "0", vmdk_path.name], cwd=VM_DIR)
    vmx_path = VM_DIR / "KrabOS.vmx"
    if not vmx_path.exists():
        write_vmx(vmx_path, "krabos.vmdk", "krabos-installer.iso")
    print(f"Prepared VMware VM: {vmx_path}")


if __name__ == "__main__":
    main()
