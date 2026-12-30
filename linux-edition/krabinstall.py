#!/usr/bin/env python3
"""KrabInstall — dark-glass GTK3 USB & Disk Installer for KrabOS Aurora Linux Desktop.

Creates a bootable UEFI + persistent FAT32 KrabOS Aurora USB flash drive or disk
(`LABEL=KRABOS_USB`, `tce=LABEL=KRABOS_USB waitusb=5`).
"""

from __future__ import annotations

import os
import subprocess
import threading
from pathlib import Path

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk

CSS = b"""
window, .background {
    background-color: #070C18;
    color: #E2E8F0;
    font-family: "DejaVu Sans", sans-serif;
}
.panel {
    background-color: #0F172A;
    border: 1px solid #1E293B;
    border-radius: 14px;
    padding: 16px;
}
.title {
    color: #22D3EE;
    font-size: 20px;
    font-weight: bold;
}
.subtitle {
    color: #94A3B8;
    font-size: 11px;
}
.warn-box {
    background-color: #2A1215;
    border: 1px solid #EF4444;
    border-radius: 10px;
    padding: 10px 12px;
    color: #FCA5A5;
    font-size: 11px;
}
.disk-row {
    background-color: #131D33;
    border: 1px solid #1E293B;
    border-radius: 10px;
    padding: 10px 12px;
}
button.primary {
    background-color: #0284C7;
    color: #FFFFFF;
    border: 1px solid #22D3EE;
    border-radius: 10px;
    padding: 9px 18px;
    font-size: 12px;
    font-weight: bold;
}
button.primary:hover {
    background-color: #0EA5E9;
}
button.secondary {
    background-color: #1E293B;
    color: #E2E8F0;
    border: 1px solid #334155;
    border-radius: 10px;
    padding: 9px 14px;
    font-size: 12px;
}
progressbar trough {
    background-color: #1E293B;
    border-radius: 5px;
    min-height: 8px;
}
progressbar progress {
    background-color: #22D3EE;
    border-radius: 5px;
    min-height: 8px;
}
.log {
    color: #CBD5E1;
    font-family: "DejaVu Sans Mono", monospace;
    font-size: 10px;
}
"""

GRUB_USB_CFG = """set default=0
set timeout=4
set menu_color_normal=light-gray/black
set menu_color_highlight=black/light-cyan

if loadfont unicode ; then
    set gfxmode=auto
    set gfxpayload=keep
    set gfxterm_font=unicode
    terminal_output gfxterm
fi

menuentry "KrabOS Aurora Linux Desktop (Persistent USB)" {
  linux /boot/vmlinuz64 quiet loglevel=0 noicons desktop=openbox tce=LABEL=KRABOS_USB waitusb=5 max_loop=255
  initrd /boot/krab64.gz
}

menuentry "KrabOS Aurora - Safe Graphics Mode (nomodeset)" {
  linux /boot/vmlinuz64 loglevel=3 noicons desktop=openbox nomodeset tce=LABEL=KRABOS_USB waitusb=5 max_loop=255
  initrd /boot/krab64.gz
}

menuentry "KrabOS Recovery Console (Text Only)" {
  linux /boot/vmlinuz64 loglevel=3 text tce=LABEL=KRABOS_USB waitusb=5 max_loop=255
  initrd /boot/krab64.gz
}
"""


def mounted_root_devices() -> set[str]:
    """Return block device base names currently backing /mnt/sr0 or /mnt/krabos_persist."""
    busy: set[str] = set()
    try:
        for line in Path("/proc/mounts").read_text(encoding="utf-8", errors="ignore").splitlines():
            parts = line.split()
            if len(parts) < 2:
                continue
            dev, mnt = parts[0], parts[1]
            if mnt in ("/mnt/sr0", "/mnt/krabos_persist") and dev.startswith("/dev/"):
                base = dev[5:].rstrip("0123456789")
                if base.endswith("p") and base.startswith("nvme"):
                    base = base[:-1]
                busy.add(base)
    except Exception:
        pass
    return busy


def list_target_disks() -> list[tuple[str, str, int]]:
    """Return list of (dev_path, display_label, size_mb) for writable sd*/nvme*/vd* disks."""
    disks: list[tuple[str, str, int]] = []
    sys_block = Path("/sys/block")
    if not sys_block.exists():
        return disks
    busy_devs = mounted_root_devices()
    for p in sorted(sys_block.iterdir()):
        name = p.name
        if not (name.startswith("sd") or name.startswith("nvme") or name.startswith("vd")):
            continue
        if name in busy_devs:
            continue
        try:
            sectors = int((p / "size").read_text().strip())
        except Exception:
            continue
        size_mb = (sectors * 512) // (1024 * 1024)
        if size_mb < 512:
            continue
        ro = "0"
        try:
            ro = (p / "ro").read_text().strip()
        except Exception:
            pass
        if ro == "1":
            continue
        model = "USB / Disk"
        mp = p / "device" / "model"
        if mp.exists():
            try:
                model = mp.read_text().strip() or model
            except Exception:
                pass
        removable = False
        rp = p / "removable"
        if rp.exists():
            try:
                removable = rp.read_text().strip() == "1"
            except Exception:
                pass
        tag = "USB" if removable else "DISK"
        size_gb = size_mb / 1024.0
        disks.append((f"/dev/{name}", f"/dev/{name}  •  {model}  •  {size_gb:.1f} GB  [{tag}]", size_mb))
    return disks


def part_path(dev: str) -> str:
    return f"{dev}p1" if "nvme" in dev else f"{dev}1"


class KrabInstall(Gtk.Window):
    def __init__(self):
        super().__init__(title="Установка KrabOS Aurora на флешку или диск")
        self.set_default_size(640, 480)
        self.set_position(Gtk.WindowPosition.CENTER)

        prov = Gtk.CssProvider()
        prov.load_from_data(CSS)
        Gtk.StyleContext.add_provider_for_screen(
            self.get_screen(), prov, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
        )

        self.busy = False
        self.selected_dev: str | None = None

        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        root.set_margin_start(18)
        root.set_margin_end(18)
        root.set_margin_top(16)
        root.set_margin_bottom(16)
        self.add(root)

        t = Gtk.Label(label="Установка KrabOS Aurora")
        t.set_xalign(0)
        t.get_style_context().add_class("title")
        root.pack_start(t, False, False, 0)

        sub = Gtk.Label(label="Создаёт загрузочную UEFI-флешку/диск с сохранением программ (VS Code, настройки, файлы).")
        sub.set_xalign(0)
        sub.set_line_wrap(True)
        sub.get_style_context().add_class("subtitle")
        root.pack_start(sub, False, False, 0)

        warn = Gtk.Label(
            label="ВНИМАНИЕ: Выбранный диск или флешка будет полностью отформатирован (FAT32, метка KRABOS_USB)."
        )
        warn.set_xalign(0)
        warn.set_line_wrap(True)
        warn.get_style_context().add_class("warn-box")
        root.pack_start(warn, False, False, 0)

        panel = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        panel.get_style_context().add_class("panel")
        root.pack_start(panel, False, False, 0)

        lbl = Gtk.Label(label="Выбери целевую флешку или диск:")
        lbl.set_xalign(0)
        panel.pack_start(lbl, False, False, 0)

        self.combo = Gtk.ComboBoxText()
        self.combo.connect("changed", self.on_pick)
        panel.pack_start(self.combo, False, False, 0)

        self.status = Gtk.Label(label="Готово к установке.")
        self.status.set_xalign(0)
        self.status.get_style_context().add_class("log")
        root.pack_start(self.status, False, False, 0)

        self.pbar = Gtk.ProgressBar()
        self.pbar.set_fraction(0.0)
        root.pack_start(self.pbar, False, False, 0)

        btns = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        root.pack_end(btns, False, False, 0)

        ref = Gtk.Button(label="Обновить диски")
        ref.get_style_context().add_class("secondary")
        ref.connect("clicked", lambda _b: self.refresh_disks())
        btns.pack_start(ref, False, False, 0)

        self.inst_btn = Gtk.Button(label="Установить KrabOS")
        self.inst_btn.get_style_context().add_class("primary")
        self.inst_btn.connect("clicked", self.on_install)
        btns.pack_end(self.inst_btn, False, False, 0)

        self.refresh_disks()
        self.connect("destroy", Gtk.main_quit)

    def refresh_disks(self):
        self.combo.remove_all()
        self.disks = list_target_disks()
        for dev, label, _sz in self.disks:
            self.combo.append(dev, label)
        if self.disks:
            self.combo.set_active(0)
            self.inst_btn.set_sensitive(True)
            self.set_status(f"Найдено дисков: {len(self.disks)}", 0.0)
        else:
            self.selected_dev = None
            self.inst_btn.set_sensitive(False)
            self.set_status("Подключи USB-флешку (от 512 МБ) и нажми «Обновить диски».", 0.0)

    def on_pick(self, _c):
        self.selected_dev = self.combo.get_active_id()

    def set_status(self, text: str, frac: float):
        self.status.set_text(text)
        self.pbar.set_fraction(frac)

    def on_install(self, _b):
        if self.busy or not self.selected_dev:
            return
        dev = self.selected_dev
        dlg = Gtk.MessageDialog(
            transient_for=self,
            flags=0,
            message_type=Gtk.MessageType.WARNING,
            buttons=Gtk.ButtonsType.YES_NO,
            text=f"Стереть ВСЕ данные на {dev}?",
        )
        dlg.format_secondary_text(
            "На этом диске будет создана загрузочная UEFI-флешка/система KrabOS Aurora с сохранением данных."
        )
        resp = dlg.run()
        dlg.destroy()
        if resp != Gtk.ResponseType.YES:
            return

        self.busy = True
        self.inst_btn.set_sensitive(False)
        threading.Thread(target=self.do_install, args=(dev,), daemon=True).start()

    def do_install(self, dev: str):
        try:
            GLib.idle_add(self.set_status, f"Отмонтирую разделы {dev}...", 0.08)
            subprocess.run(["sh", "-c", f"sudo umount {dev}* 2>/dev/null || true"], check=False)

            GLib.idle_add(self.set_status, f"Создаю таблицу GPT и раздел на {dev}...", 0.18)
            sfdisk_in = "label: gpt\ntype=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, bootable\n"
            r = subprocess.run(["sudo", "sfdisk", dev], input=sfdisk_in, text=True, capture_output=True)
            if r.returncode != 0:
                raise RuntimeError(f"sfdisk: {r.stderr.strip()}")

            subprocess.run(["sudo", "partprobe", dev], check=False)
            part = part_path(dev)
            for _ in range(20):
                if Path(part).exists():
                    break
                subprocess.run(["sleep", "0.25"], check=False)

            GLib.idle_add(self.set_status, f"Форматирую {part} в FAT32 (KRABOS_USB)...", 0.30)
            r = subprocess.run(["sudo", "mkfs.vfat", "-F", "32", "-n", "KRABOS_USB", part], capture_output=True, text=True)
            if r.returncode != 0:
                raise RuntimeError(f"mkfs.vfat: {r.stderr.strip()}")

            mnt_src = Path("/mnt/sr0")
            if not (mnt_src / "boot" / "vmlinuz64").exists():
                subprocess.run(["sudo", "mkdir", "-p", str(mnt_src)], check=False)
                subprocess.run(["sudo", "mount", "-o", "ro", "/dev/sr0", str(mnt_src)], check=False)
            if not (mnt_src / "boot" / "vmlinuz64").exists():
                raise RuntimeError("Не найден установочный носитель /mnt/sr0")

            mnt_dst = Path("/mnt/krab_install")
            subprocess.run(["sudo", "mkdir", "-p", str(mnt_dst)], check=False)
            r = subprocess.run(["sudo", "mount", part, str(mnt_dst)], capture_output=True, text=True)
            if r.returncode != 0:
                raise RuntimeError(f"mount {part}: {r.stderr.strip()}")

            try:
                GLib.idle_add(self.set_status, "Копирую ядро и образ KrabOS Aurora...", 0.45)
                subprocess.run(["sudo", "mkdir", "-p", f"{mnt_dst}/boot", f"{mnt_dst}/EFI/BOOT/grub/fonts", f"{mnt_dst}/tce/optional", f"{mnt_dst}/tce/ondemand"], check=True)
                subprocess.run(["sudo", "cp", f"{mnt_src}/boot/vmlinuz64", f"{mnt_src}/boot/krab64.gz", f"{mnt_dst}/boot/"], check=True)

                GLib.idle_add(self.set_status, "Устанавливаю UEFI-загрузчик KrabOS Aurora...", 0.60)
                mnt_efi = Path("/mnt/krab_efi_src")
                subprocess.run(["sudo", "mkdir", "-p", str(mnt_efi)], check=False)
                subprocess.run(["sudo", "mount", "-o", "loop,ro", f"{mnt_src}/EFI/BOOT/efiboot.img", str(mnt_efi)], check=True)
                try:
                    subprocess.run(["sudo", "cp", "-r", f"{mnt_efi}/EFI/BOOT/.", f"{mnt_dst}/EFI/BOOT/"], check=True)
                finally:
                    subprocess.run(["sudo", "umount", str(mnt_efi)], check=False)

                if (mnt_src / "EFI/BOOT/grub/fonts/unicode.pf2").exists():
                    subprocess.run(["sudo", "cp", f"{mnt_src}/EFI/BOOT/grub/fonts/unicode.pf2", f"{mnt_dst}/EFI/BOOT/grub/fonts/"], check=False)

                Path("/tmp/krab_usb_grub.cfg").write_text(GRUB_USB_CFG, encoding="utf-8")
                subprocess.run(["sudo", "cp", "/tmp/krab_usb_grub.cfg", f"{mnt_dst}/EFI/BOOT/grub/grub.cfg"], check=True)

                GLib.idle_add(self.set_status, "Копирую пакеты, Firefox, KrabStore и KrabPanel...", 0.78)
                subprocess.run(["sudo", "cp", "-a", f"{mnt_src}/cde/.", f"{mnt_dst}/tce/"], check=True)

                GLib.idle_add(self.set_status, "Синхронизация записи на диск (sync)...", 0.94)
                subprocess.run(["sync"], check=False)
            finally:
                subprocess.run(["sudo", "umount", str(mnt_dst)], check=False)

            GLib.idle_add(self.set_status, f"Готово! KrabOS Aurora установлена на {dev}. Можно перезагрузиться.", 1.0)
        except Exception as e:
            GLib.idle_add(self.set_status, f"Ошибка установки: {e}", 0.0)
        finally:
            self.busy = False
            GLib.idle_add(self.inst_btn.set_sensitive, True)


def main():
    win = KrabInstall()
    win.show_all()
    Gtk.main()


if __name__ == "__main__":
    main()
