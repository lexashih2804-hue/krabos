#!/usr/bin/env python3
"""Build bootable KrabOS Linux Desktop ISO with Aurora dark glass theme,
Openbox WM, Firefox ESR (dark mode), and TinyCore GUI App Store (no VoltGrid, no flwm).

Based on TinyCorePure64 15.0 (glibc x86_64, kernel 6.6.8-tinycore64, BIOS + UEFI).
"""

import gzip
import math
import os
import shutil
import stat
import struct
import subprocess
import sys
import urllib.error
import urllib.request
import zlib
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent
CACHE_DIR = BASE_DIR / "cache"
TCZ_CACHE = CACHE_DIR / "tcz"
ISO_SRC = BASE_DIR / "iso_src"
DIST_DIR = BASE_DIR / "dist"
OUT_ISO = DIST_DIR / "KrabOS-Aurora-v10.iso"

XORRISO = Path(r"D:\programmirovannie\Cosmos\Tools\xorriso\xorriso.exe")

TCZ_BASE_URL = "http://tinycorelinux.net/15.x/x86_64/tcz/"
KERNEL_VER = "6.6.8-tinycore64"

# Root extensions on top of TinyCorePure64's base GUI stack (replacing Xfbdev.tcz & flwm.tcz).
ROOT_EXTENSIONS = [
    "Xorg-7.7-3d.tcz",
    "xf86-video-vmware.tcz",
    "xf86-input-vmmouse.tcz",
    "graphics-6.6.8-tinycore64.tcz",
    "libGL.tcz",
    "libEGL.tcz",
    "libxkbcommon.tcz",
    "alsa.tcz",
    "alsa-config.tcz",
    "libpulseaudio.tcz",
    "dbus.tcz",
    "dejavu-fonts-ttf.tcz",
    "ca-certificates.tcz",
    "bash.tcz",
    "pciutils.tcz",
    "openbox.tcz",
    "feh.tcz",
    "firefox-ESR.tcz",
    "pcmanfm.tcz",
    "galculator.tcz",
    "py3.9gobject.tcz",
    "gtk3-gir.tcz",
    "wget.tcz",
    "tar.tcz",
    "xz.tcz",
    "dosfstools.tcz",
]

DROP_EXTENSIONS = {"Xfbdev.tcz", "flwm.tcz", "wbar.tcz"}


def write_writable(path: Path, text: str):
    if path.exists():
        os.chmod(path, stat.S_IWRITE | stat.S_IREAD)
    path.write_text(text, encoding="utf-8", newline="\n")


def fetch_bytes(url: str, optional: bool = False) -> bytes | None:
    try:
        req = urllib.request.Request(url, headers={"User-Agent": "KrabOS-Builder/1.0"})
        with urllib.request.urlopen(req, timeout=120) as resp:
            return resp.read()
    except urllib.error.HTTPError as e:
        if optional and e.code == 404:
            return None
        raise


def resolve_and_download_tcz(roots: list[str], existing: set[str]) -> list[str]:
    TCZ_CACHE.mkdir(parents=True, exist_ok=True)
    opt_dir = ISO_SRC / "cde" / "optional"

    visited: set[str] = set()
    ordered: list[str] = []

    def norm(name: str) -> str:
        name = name.strip().replace("KERNEL", KERNEL_VER)
        if name and not name.endswith(".tcz"):
            name += ".tcz"
        return name

    def visit(pkg: str):
        pkg = norm(pkg)
        if not pkg or pkg in visited:
            return
        visited.add(pkg)

        dep_cache = TCZ_CACHE / f"{pkg}.dep"
        if dep_cache.exists():
            dep_txt = dep_cache.read_text(encoding="utf-8", errors="ignore")
        else:
            raw = fetch_bytes(TCZ_BASE_URL + pkg + ".dep", optional=True)
            dep_txt = raw.decode("utf-8", errors="ignore") if raw else ""
            dep_cache.write_text(dep_txt, encoding="utf-8", newline="\n")

        for line in dep_txt.splitlines():
            dep = norm(line)
            if dep:
                visit(dep)

        dst = opt_dir / pkg
        cached = TCZ_CACHE / pkg
        if pkg not in existing:
            if not cached.exists() or cached.stat().st_size == 0:
                print(f"  [DL] {pkg} ...", flush=True)
                data = fetch_bytes(TCZ_BASE_URL + pkg)
                assert data is not None
                tmp = cached.with_suffix(".tcz.part")
                tmp.write_bytes(data)
                tmp.replace(cached)
                print(f"       {len(data) / (1024 * 1024):.2f} MB", flush=True)
            if not dst.exists() or dst.stat().st_size != cached.stat().st_size:
                shutil.copy2(cached, dst)

        if dep_txt.strip():
            resolved = "\n".join(norm(l) for l in dep_txt.splitlines() if norm(l)) + "\n"
            write_writable(opt_dir / f"{pkg}.dep", resolved)

        ordered.append(pkg)

    for root in roots:
        visit(root)

    return ordered


def make_aurora_png(w: int = 1280, h: int = 800) -> bytes:
    """Generate a smooth KrabOS Aurora glassmorphism wallpaper as PNG (pure Python)."""
    raw = bytearray()
    for y in range(h):
        ny = y / h
        raw.append(0)  # PNG filter type 0 (None)
        for x in range(w):
            nx = x / w
            # Base midnight gradient (#070B14 -> #0F172A)
            r = 7.0 + ny * 8.0
            g = 11.0 + ny * 12.0
            b = 20.0 + ny * 22.0

            # Cyan Aurora glow (top-left)
            d1 = (nx - 0.18) ** 2 * 1.4 + (ny - 0.22) ** 2 * 2.2
            g1 = math.exp(-d1 * 5.2)
            r += g1 * 18.0
            g += g1 * 140.0
            b += g1 * 185.0

            # Indigo / Violet Aurora glow (top-right)
            d2 = (nx - 0.80) ** 2 * 1.3 + (ny - 0.28) ** 2 * 2.0
            g2 = math.exp(-d2 * 4.5)
            r += g2 * 96.0
            g += g2 * 62.0
            b += g2 * 195.0

            # Teal horizon ribbon (bottom-center)
            wave = 0.72 + 0.05 * math.sin(nx * math.pi * 2.2)
            d3 = (nx - 0.50) ** 2 * 0.9 + (ny - wave) ** 2 * 9.5
            g3 = math.exp(-d3 * 3.8)
            r += g3 * 16.0
            g += g3 * 115.0
            b += g3 * 135.0

            # Subtle glass dot grid
            if (x % 32 == 0) and (y % 32 == 0):
                r += 10.0
                g += 14.0
                b += 22.0

            raw.append(max(0, min(255, int(r))))
            raw.append(max(0, min(255, int(g))))
            raw.append(max(0, min(255, int(b))))

    def chunk(ctype: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(raw), level=6)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


def cpio_newc_entry(name: str, data: bytes, mode: int, uid: int = 0, gid: int = 0, ino: int = 1) -> bytes:
    name_b = name.encode("utf-8") + b"\x00"
    filesize = len(data)
    header = (
        f"070701"
        f"{ino:08x}"
        f"{mode:08x}"
        f"{uid:08x}"
        f"{gid:08x}"
        f"{1:08x}"
        f"{0:08x}"
        f"{filesize:08x}"
        f"{0:08x}"
        f"{0:08x}"
        f"{0:08x}"
        f"{0:08x}"
        f"{len(name_b):08x}"
        f"{0:08x}"
    ).encode("ascii")
    out = header + name_b
    out += b"\x00" * ((-len(out)) % 4)
    out += data
    out += b"\x00" * ((-len(out)) % 4)
    return out


def build_overlay_gz(out_path: Path):
    tcemirror = "http://repo.tinycorelinux.net/\n"
    wallpaper_png = make_aurora_png(1280, 800)

    # KrabOS Aurora Openbox theme (modern flat dark glass + cyan accent, NO Win95 grey!)
    openbox_themerc = """# KrabOS Aurora Theme for Openbox
border.width: 1
window.client.padding.width: 0
window.client.padding.height: 0
window.handle.width: 0
padding.width: 10
padding.height: 7

window.active.border.color: #22D3EE
window.inactive.border.color: #1E293B
window.active.client.color: #0B1120
window.inactive.client.color: #0B1120

window.active.title.bg: flat solid
window.active.title.bg.color: #0F172A
window.active.title.separator.color: #1E293B
window.active.label.bg: parentrelative
window.active.label.text.color: #F1F5F9
window.active.label.text.font: shadow=n

window.inactive.title.bg: flat solid
window.inactive.title.bg.color: #0B1120
window.inactive.title.separator.color: #1E293B
window.inactive.label.bg: parentrelative
window.inactive.label.text.color: #64748B
window.inactive.label.text.font: shadow=n

window.active.button.unpressed.bg: parentrelative
window.active.button.unpressed.image.color: #94A3B8
window.active.button.pressed.bg: flat solid
window.active.button.pressed.bg.color: #22D3EE
window.active.button.pressed.image.color: #0B1120
window.active.button.hover.bg: flat solid
window.active.button.hover.bg.color: #1E293B
window.active.button.hover.image.color: #22D3EE
window.active.button.disabled.bg: parentrelative
window.active.button.disabled.image.color: #334155
window.active.button.toggled.unpressed.bg: parentrelative
window.active.button.toggled.unpressed.image.color: #22D3EE
window.active.button.toggled.pressed.bg: parentrelative
window.active.button.toggled.pressed.image.color: #38BDF8
window.active.button.toggled.hover.bg: flat solid
window.active.button.toggled.hover.bg.color: #1E293B
window.active.button.toggled.hover.image.color: #22D3EE

window.inactive.button.unpressed.bg: parentrelative
window.inactive.button.unpressed.image.color: #475569
window.inactive.button.pressed.bg: parentrelative
window.inactive.button.pressed.image.color: #94A3B8
window.inactive.button.hover.bg: flat solid
window.inactive.button.hover.bg.color: #1E293B
window.inactive.button.hover.image.color: #94A3B8
window.inactive.button.disabled.bg: parentrelative
window.inactive.button.disabled.image.color: #1E293B
window.inactive.button.toggled.unpressed.bg: parentrelative
window.inactive.button.toggled.unpressed.image.color: #475569
window.inactive.button.toggled.pressed.bg: parentrelative
window.inactive.button.toggled.pressed.image.color: #64748B
window.inactive.button.toggled.hover.bg: parentrelative
window.inactive.button.toggled.hover.image.color: #94A3B8

menu.border.width: 1
menu.border.color: #22D3EE
menu.separator.color: #1E293B
menu.separator.padding.width: 8
menu.separator.padding.height: 4
menu.items.bg: flat solid
menu.items.bg.color: #0F172A
menu.items.text.color: #E2E8F0
menu.items.disabled.text.color: #475569
menu.items.active.bg: flat solid
menu.items.active.bg.color: #0284C7
menu.items.active.text.color: #FFFFFF
menu.title.bg: flat solid
menu.title.bg.color: #0B1120
menu.title.text.color: #22D3EE
menu.title.text.justify: left
menu.overlap.x: -4
menu.overlap.y: 0

osd.border.width: 1
osd.border.color: #22D3EE
osd.bg: flat solid
osd.bg.color: #0F172A
osd.label.bg: parentrelative
osd.label.text.color: #F1F5F9
"""

    openbox_rc = """<?xml version="1.0" encoding="UTF-8"?>
<openbox_config xmlns="http://openbox.org/3.4/rc">
  <resistance><strength>10</strength><screen_edge_strength>20</screen_edge_strength></resistance>
  <focus><focusNew>yes</focusNew><followMouse>no</followMouse></focus>
  <placement><policy>Smart</policy><center>yes</center></placement>
  <theme>
    <name>KrabOS-Aurora</name>
    <titleLayout>LIMC</titleLayout>
    <keepBorder>yes</keepBorder>
    <animateIconify>no</animateIconify>
    <font place="ActiveWindow"><name>DejaVu Sans</name><size>10</size><weight>bold</weight><slant>normal</slant></font>
    <font place="InactiveWindow"><name>DejaVu Sans</name><size>10</size><weight>normal</weight><slant>normal</slant></font>
    <font place="MenuHeader"><name>DejaVu Sans</name><size>10</size><weight>bold</weight><slant>normal</slant></font>
    <font place="MenuItem"><name>DejaVu Sans</name><size>10</size><weight>normal</weight><slant>normal</slant></font>
  </theme>
  <desktops><number>1</number><firstdesk>1</firstdesk></desktops>
  <margins><top>30</top><left>58</left><right>0</right><bottom>0</bottom></margins>
  <keyboard>
    <keybind key="A-Tab"><action name="NextWindow"/></keybind>
    <keybind key="A-F4"><action name="Close"/></keybind>
    <keybind key="A-F10"><action name="ToggleMaximize"/></keybind>
    <keybind key="A-space"><action name="ShowMenu"><menu>root-menu</menu></action></keybind>
    <keybind key="W-e"><action name="Execute"><command>pcmanfm</command></action></keybind>
    <keybind key="W-b"><action name="Execute"><command>firefox</command></action></keybind>
  </keyboard>
  <mouse>
    <context name="Root">
      <mousebind button="Right" action="Press"><action name="ShowMenu"><menu>root-menu</menu></action></mousebind>
    </context>
    <context name="Titlebar">
      <mousebind button="Left" action="Press"><action name="Focus"/><action name="Raise"/></mousebind>
      <mousebind button="Left" action="Drag"><action name="Move"/></mousebind>
      <mousebind button="Left" action="DoubleClick"><action name="ToggleMaximize"/></mousebind>
    </context>
    <context name="Maximize">
      <mousebind button="Left" action="Click"><action name="ToggleMaximize"/></mousebind>
    </context>
    <context name="Iconify">
      <mousebind button="Left" action="Click"><action name="Iconify"/></mousebind>
    </context>
    <context name="Close">
      <mousebind button="Left" action="Click"><action name="Close"/></mousebind>
    </context>
    <context name="Frame">
      <mousebind button="A-Left" action="Drag"><action name="Move"/></mousebind>
      <mousebind button="A-Right" action="Drag"><action name="Resize"/></mousebind>
    </context>
  </mouse>
  <menu><file>menu.xml</file><hideDelay>200</hideDelay><showIcons>yes</showIcons></menu>
  <applications>
    <application class="*Firefox*">
      <decor>yes</decor>
      <maximized>yes</maximized>
    </application>
    <application class="krabpanel" role="krab-topbar">
      <decor>no</decor>
      <layer>above</layer>
      <skip_taskbar>yes</skip_taskbar>
      <skip_pager>yes</skip_pager>
      <focus>no</focus>
      <position force="yes"><x>0</x><y>0</y></position>
    </application>
    <application class="krabpanel" role="krab-dock">
      <decor>no</decor>
      <layer>above</layer>
      <skip_taskbar>yes</skip_taskbar>
      <skip_pager>yes</skip_pager>
      <focus>no</focus>
      <position force="yes"><x>0</x><y>30</y></position>
    </application>
  </applications>
</openbox_config>
"""

    openbox_menu = """<?xml version="1.0" encoding="UTF-8"?>
<openbox_menu xmlns="http://openbox.org/3.4/menu">
  <menu id="root-menu" label="KrabOS Aurora">
    <item label="Install KrabOS (USB/Disk)"><action name="Execute"><command>/opt/krabos-install.sh</command></action></item>
    <separator/>
    <item label="Firefox (Browser)"><action name="Execute"><command>firefox</command></action></item>
    <item label="App Store (Apps)"><action name="Execute"><command>/opt/krabos-store.sh</command></action></item>
    <item label="Files (PCManFM)"><action name="Execute"><command>pcmanfm</command></action></item>
    <item label="Calculator"><action name="Execute"><command>galculator</command></action></item>
    <separator/>
    <item label="Terminal"><action name="Execute"><command>aterm -bg #0B1120 -fg #E2E8F0 -cr #22D3EE</command></action></item>
    <separator/>
    <item label="Reconfigure Theme"><action name="Reconfigure"/></item>
    <item label="Reboot"><action name="Execute"><command>sudo reboot</command></action></item>
    <item label="Power Off"><action name="Execute"><command>sudo poweroff</command></action></item>
  </menu>
</openbox_menu>
"""

    gtk3_settings = """[Settings]
gtk-application-prefer-dark-theme=1
gtk-font-name=DejaVu Sans 10
gtk-icon-theme-name=Adwaita
gtk-cursor-theme-name=Adwaita
gtk-button-images=1
gtk-menu-images=1
"""

    gtk3_css = """/* KrabOS Aurora Dark Glass styling for GTK3 apps (PCManFM, Galculator, Firefox) */
window, .background {
    background-color: #0B1120;
    color: #E2E8F0;
}
headerbar, toolbar, menubar {
    background-color: #0F172A;
    color: #F1F5F9;
    border-color: #1E293B;
}
entry, textview, treeview, .view {
    background-color: #0F172A;
    color: #F1F5F9;
}
row:selected, treeview:selected, *:selected {
    background-color: #0284C7;
    color: #FFFFFF;
}
button {
    background-color: #1E293B;
    color: #F1F5F9;
    border-radius: 6px;
    border: 1px solid #334155;
}
button:hover {
    background-color: #0284C7;
    border-color: #22D3EE;
}
"""

    # Desktop shortcuts shown by pcmanfm --desktop
    desk_firefox = """[Desktop Entry]
Type=Application
Name=Firefox
Exec=firefox
Icon=web-browser
Terminal=false
"""
    desk_store = """[Desktop Entry]
Type=Application
Name=App Store
Exec=/opt/krabos-store.sh
Icon=system-software-install
Terminal=false
"""
    desk_files = """[Desktop Entry]
Type=Application
Name=Files
Exec=pcmanfm
Icon=system-file-manager
Terminal=false
"""
    desk_calc = """[Desktop Entry]
Type=Application
Name=Calculator
Exec=galculator
Icon=accessories-calculator
Terminal=false
"""
    desk_install = """[Desktop Entry]
Type=Application
Name=Install KrabOS
Exec=/opt/krabos-install.sh
Icon=drive-removable-media-usb
Terminal=false
"""

    # Firefox enterprise policy: dark theme + clean homepage + disable welcome popup spam
    ff_policies = """{
  "policies": {
    "DisableTelemetry": true,
    "DisableFirefoxStudies": true,
    "DontCheckDefaultBrowser": true,
    "NoDefaultBookmarks": false,
    "OverrideFirstRunPage": "",
    "OverridePostUpdatePage": "",
    "DisplayBookmarksToolbar": "never",
    "Preferences": {
      "ui.systemUsesDarkTheme": 1,
      "browser.theme.content-theme": 0,
      "browser.theme.toolbar-theme": 0,
      "extensions.activeThemeID": "firefox-compact-dark@mozilla.org",
      "browser.aboutwelcome.enabled": false,
      "datareporting.policy.dataSubmissionPolicyBypassNotification": true,
      "dom.ipc.processCount": 2,
      "browser.tabs.unloadOnLowMemory": true,
      "browser.sessionhistory.max_total_viewers": 1,
      "browser.cache.disk.enable": false,
      "browser.cache.memory.capacity": 65536,
      "layers.acceleration.force-enabled": false
    }
  }
}
"""

    pcmanfm_conf = """[config]
bm_open_method=0

[volume]
mount_on_startup=1
mount_removable=1

[ui]
always_show_tabs=0
show_hidden=0
side_pane_mode=places
"""

    pcmanfm_desktop_conf = """[*]
wallpaper_mode=crop
wallpaper=/opt/krabos-wallpaper.png
desktop_bg=#090e1a
desktop_fg=#f1f5f9
desktop_shadow=#000000
desktop_font=DejaVu Sans 10
show_wm_menu=1
sort=name;ascending;
show_documents=0
show_trash=0
show_mounts=0
"""

    install_sh = r"""#!/bin/sh
export HOME=/home/tc
export GTK_THEME=Adwaita:dark
export GI_TYPELIB_PATH=/usr/local/lib/girepository-1.0:/usr/lib/girepository-1.0
exec python3.9 /opt/krabinstall.py > /tmp/krabinstall.log 2>&1
""".replace("\r\n", "\n")

    panel_sh = r"""#!/bin/sh
export HOME=/home/tc
export GTK_THEME=Adwaita:dark
export GI_TYPELIB_PATH=/usr/local/lib/girepository-1.0:/usr/lib/girepository-1.0
exec python3.9 /opt/krabpanel.py > /tmp/krabpanel.log 2>&1
""".replace("\r\n", "\n")

    store_sh = r"""#!/bin/sh
# KrabStore launcher (dark GTK3 App Store) — preserves mounted USB/disk persistence!
if [ ! -L /etc/sysconfig/tcedir ] || [ ! -d "$(readlink -f /etc/sysconfig/tcedir 2>/dev/null)" ]; then
    sudo mkdir -p /tmp/tce/optional /tmp/tce/ondemand 2>/dev/null || true
    sudo chown -R tc:staff /tmp/tce 2>/dev/null || true
    sudo ln -sfn /tmp/tce /etc/sysconfig/tcedir 2>/dev/null || true
fi
if [ ! -e /opt/krabapps ]; then
    sudo mkdir -p /opt/krabapps 2>/dev/null || true
    sudo chown -R tc:staff /opt/krabapps 2>/dev/null || true
fi
[ -s /opt/tcemirror ] || echo "http://repo.tinycorelinux.net/" | sudo tee /opt/tcemirror >/dev/null 2>&1
export HOME=/home/tc
export GTK_THEME=Adwaita:dark
export GI_TYPELIB_PATH=/usr/local/lib/girepository-1.0:/usr/lib/girepository-1.0
exec python3.9 /opt/krabstore.py > /tmp/krabstore.log 2>&1
""".replace("\r\n", "\n")

    bootsync_sh = r"""#!/bin/sh
/usr/bin/sethostname krabos
chmod 666 /dev/ttyS0 2>/dev/null || true
rm -f /etc/udev/rules.d/65-libwacom.rules /usr/local/lib/udev/rules.d/65-libwacom.rules 2>/dev/null || true
mkdir -p /lib64
[ -e /lib64/ld-linux-x86-64.so.2 ] || ln -s /lib/ld-linux-x86-64.so.2 /lib64/ld-linux-x86-64.so.2
# Guard against slow CD-ROM probe when multiple VMs run at once
i=0
while [ ! -x /usr/local/bin/Xorg ] && [ $i -lt 30 ]; do
    if [ -b /dev/sr0 ] && [ ! -s /etc/sysconfig/cde ]; then
        /usr/bin/tce-setup >/dev/null 2>&1 || true
    fi
    [ -x /usr/local/bin/Xorg ] && break
    sleep 0.5
    i=$((i + 1))
done
# Auto-detect persistent storage (USB/disk labeled KRABOS_USB / KRABOS_DATA, or partition containing krabos-data)
PERSIST_MNT=""
for lbl in KRABOS_USB KRABOS_DATA; do
    pdev="$(blkid -L "$lbl" 2>/dev/null || true)"
    if [ -n "$pdev" ]; then
        mkdir -p /mnt/krabos_persist
        if mount -o rw "$pdev" /mnt/krabos_persist 2>/dev/null; then
            PERSIST_MNT=/mnt/krabos_persist
            break
        fi
    fi
done
if [ -z "$PERSIST_MNT" ]; then
    for dev in /dev/sd*[0-9] /dev/nvme*p[0-9] /dev/vd*[0-9]; do
        [ -b "$dev" ] || continue
        mkdir -p /mnt/krabos_persist
        if mount -o rw "$dev" /mnt/krabos_persist 2>/dev/null; then
            if [ -d /mnt/krabos_persist/tce ] || [ -d /mnt/krabos_persist/krabos-data ]; then
                PERSIST_MNT=/mnt/krabos_persist
                break
            fi
            umount /mnt/krabos_persist 2>/dev/null || true
        fi
    done
fi

if [ -n "$PERSIST_MNT" ]; then
    mkdir -p "$PERSIST_MNT/tce/optional" "$PERSIST_MNT/tce/ondemand" "$PERSIST_MNT/krabapps" "$PERSIST_MNT/home_tc"
    chown -R tc:staff "$PERSIST_MNT/tce" "$PERSIST_MNT/krabapps" "$PERSIST_MNT/home_tc" 2>/dev/null || true
    ln -sfn "$PERSIST_MNT/tce" /etc/sysconfig/tcedir
    ln -sfn "$PERSIST_MNT/krabapps" /opt/krabapps
    echo "PERSIST=$PERSIST_MNT" > /tmp/krabos-persist.info
    # Auto-load previously installed user extensions (excluding already loaded ones)
    for t in "$PERSIST_MNT"/tce/optional/*.tcz; do
        [ -f "$t" ] || continue
        base="$(basename "$t" .tcz)"
        [ -e "/usr/local/tce.installed/$base" ] && continue
        su - tc -c "tce-load -i '$t'" >/dev/null 2>&1 || true
    done
    # Restore saved Desktop shortcuts & VS Code launcher if present
    [ -f "$PERSIST_MNT/krabapps/VSCode-linux-x64/bin/code" ] && {
        printf '#!/bin/sh\nexec /opt/krabapps/VSCode-linux-x64/bin/code --no-sandbox --disable-gpu-sandbox "$@"\n' > /usr/local/bin/code
        chmod 755 /usr/local/bin/code
    }
    [ -d "$PERSIST_MNT/home_tc/Desktop" ] && cp -an "$PERSIST_MNT/home_tc/Desktop/." /home/tc/Desktop/ 2>/dev/null || true
else
    # Fallback writable RAM storage (still lets KrabStore work cleanly)
    mkdir -p /tmp/tce/optional /tmp/tce/ondemand /opt/krabapps
    chown -R tc:staff /tmp/tce /opt/krabapps
    ln -sfn /tmp/tce /etc/sysconfig/tcedir
    echo "PERSIST=RAM" > /tmp/krabos-persist.info
fi
echo "http://repo.tinycorelinux.net/" > /opt/tcemirror
chown tc:staff /opt/tcemirror
[ -x /usr/local/bin/Xorg ] && echo "Xorg" > /etc/sysconfig/Xserver
echo "openbox" > /etc/sysconfig/desktop
/opt/bootlocal.sh &
""".replace("\r\n", "\n")

    bootlocal_sh = r"""#!/bin/sh
LOG=/dev/ttyS0
echo "=== KrabOS Aurora Linux Desktop bootlocal start ===" > "$LOG" 2>&1
uname -a >> "$LOG" 2>&1
free -m >> "$LOG" 2>&1

hostname krabos 2>/dev/null || true
ifconfig lo 127.0.0.1 up 2>/dev/null || true

# Low-RAM tuning for 2 GB DDR3 + Celeron G1610 (zram swap stays responsive)
sysctl -w vm.swappiness=20 vm.vfs_cache_pressure=50 vm.dirty_ratio=10 vm.dirty_background_ratio=5 >> "$LOG" 2>&1 || true

for m in vmwgfx snd_ens1371 snd_hda_intel snd_ac97_codec e1000 vmxnet3; do
    modprobe "$m" 2>/dev/null && echo "[modprobe] loaded $m" >> "$LOG" || true
done

[ -x /usr/local/bin/Xorg ] && echo "Xorg" > /etc/sysconfig/Xserver
echo "openbox" > /etc/sysconfig/desktop
echo "[diag] Xserver=$(cat /etc/sysconfig/Xserver 2>/dev/null) desktop=$(cat /etc/sysconfig/desktop 2>/dev/null) tce.installed=$(ls /usr/local/tce.installed 2>/dev/null | wc -l)" >> "$LOG"

# Index TrueType fonts (DejaVu Sans EN+RU Cyrillic)
mkdir -p /usr/share/fonts/truetype /home/tc/.local/share/fonts
for f in $(find -L /usr/local/share/fonts /usr/local/lib/X11/fonts -type f \( -name '*.ttf' -o -name '*.otf' \) 2>/dev/null); do
    ln -sf "$f" /usr/share/fonts/truetype/ 2>/dev/null || true
    ln -sf "$f" /home/tc/.local/share/fonts/ 2>/dev/null || true
done
chown -R tc:staff /home/tc/.local /home/tc/.config /home/tc/.themes /home/tc/Desktop 2>/dev/null || true
if command -v fc-cache >/dev/null 2>&1; then
    fc-cache -f >> "$LOG" 2>&1 || true
fi
touch /tmp/.krabos-fonts-ready

# Install Firefox dark-theme policy into /usr/local/lib/firefox/distribution if possible
if [ -d /usr/local/lib/firefox ]; then
    mkdir -p /etc/firefox/policies 2>/dev/null || true
    cp -f /opt/firefox-policies.json /etc/firefox/policies/policies.json 2>/dev/null || true
fi

if [ -x /usr/local/etc/init.d/dbus ]; then
    /usr/local/etc/init.d/dbus start >> "$LOG" 2>&1 || true
fi

if ifconfig eth0 >/dev/null 2>&1; then
    ifconfig eth0 up 2>/dev/null || true
    udhcpc -b -i eth0 -x hostname:krabos >> "$LOG" 2>&1 || true
fi

if command -v alsactl >/dev/null 2>&1; then
    alsactl init >> "$LOG" 2>&1 || true
fi
if command -v amixer >/dev/null 2>&1; then
    amixer set Master 90% unmute >> "$LOG" 2>&1 || true
    amixer set Front 90% unmute >> "$LOG" 2>&1 || true
fi

echo "[store] tcedir=$(readlink /etc/sysconfig/tcedir 2>/dev/null) persist=$(cat /tmp/krabos-persist.info 2>/dev/null) mirror=$(cat /opt/tcemirror 2>/dev/null)" >> "$LOG"
if wget -q -T 8 -O /tmp/tce/info.lst.gz "http://repo.tinycorelinux.net/15.x/x86_64/tcz/info.lst.gz" 2>/dev/null; then
    echo "[store] repo OK: info.lst.gz=$(wc -c < /tmp/tce/info.lst.gz) bytes" >> "$LOG"
else
    echo "[store] repo check FAILED (offline or blocked)" >> "$LOG"
fi
echo "[apps] openbox=$(which openbox 2>/dev/null) feh=$(which feh 2>/dev/null) firefox=$(which firefox 2>/dev/null) apps=$(which apps 2>/dev/null) pcmanfm=$(which pcmanfm 2>/dev/null)" >> "$LOG"

if [ -x /usr/local/bin/Xorg ] && ! pgrep -x Xorg >/dev/null 2>&1 && ! [ -e /tmp/.X11-unix/X0 ]; then
    su - tc -c "startx" > /tmp/startx.log 2>&1 &
fi

sleep 6
if [ -e /tmp/.X11-unix/X0 ] && [ ! -d /tmp/.krabos-launch.lock ]; then
    su - tc -c "DISPLAY=:0 /opt/krabos-launch.sh" &
fi

echo "=== KrabOS Aurora Linux Desktop bootlocal done ===" >> "$LOG" 2>&1
""".replace("\r\n", "\n")

    launch_sh = r"""#!/bin/sh
LOG=/dev/ttyS0
mkdir /tmp/.krabos-launch.lock 2>/dev/null || exit 0
echo "=== KrabOS Aurora X11 session ===" >> "$LOG" 2>&1

xset s off -dpms s noblank 2>/dev/null || true
export HOME=/home/tc
export GTK_THEME=Adwaita:dark
export MOZ_DISABLE_CONTENT_SANDBOX=1
export MOZ_DBUS_REMOTE=1

# Wait briefly for fonts & ownership
i=0
while [ ! -f /tmp/.krabos-fonts-ready ] && [ $i -lt 30 ]; do
    sleep 0.5
    i=$((i + 1))
done

# Apply KrabOS Aurora wallpaper immediately
if command -v feh >/dev/null 2>&1 && [ -f /opt/krabos-wallpaper.png ]; then
    feh --bg-fill /opt/krabos-wallpaper.png 2>/dev/null || true
fi

# Start PCManFM desktop icons + right-click support on Aurora wallpaper
if command -v pcmanfm >/dev/null 2>&1; then
    pcmanfm --desktop --profile default > /tmp/pcmanfm.log 2>&1 &
fi

# Ensure Openbox loads KrabOS-Aurora theme
if command -v openbox >/dev/null 2>&1; then
    openbox --reconfigure 2>/dev/null || true
fi

# Start Ubuntu-style Top Bar + Left Dock (KrabPanel)
if command -v python3.9 >/dev/null 2>&1 && [ -f /opt/krabpanel.py ]; then
    echo "[launch] Starting KrabPanel (Top Bar + Left Dock)..." >> "$LOG"
    /opt/krabos-panel.sh &
    echo "[launch] PANEL_PID=$!" >> "$LOG"
fi

# Launch KrabStore (modern dark GTK3 App Store) on boot
if command -v python3.9 >/dev/null 2>&1 && [ -f /opt/krabstore.py ]; then
    echo "[launch] Starting KrabStore..." >> "$LOG"
    /opt/krabos-store.sh &
    echo "[launch] STORE_PID=$!" >> "$LOG"
fi

sleep 10
echo "=== KrabOS Aurora runtime check (t+10s) ===" >> "$LOG"
python3.9 -m py_compile /opt/krabpanel.py /opt/krabstore.py /opt/krabinstall.py >> "$LOG" 2>&1 && echo "[py_compile] ALL OK" >> "$LOG" || echo "[py_compile] FAILED" >> "$LOG"
ps | grep -E "Xorg|openbox|pcmanfm|firefox|krabstore|krabpanel|python" | grep -v grep >> "$LOG" 2>&1 || true
free -m >> "$LOG" 2>&1 || true
echo "--- krabpanel.log ---" >> "$LOG"
head -n 20 /tmp/krabpanel.log 2>/dev/null >> "$LOG" || true
echo "--- krabstore.log ---" >> "$LOG"
head -n 20 /tmp/krabstore.log 2>/dev/null >> "$LOG" || true
echo "--- ifconfig eth0 ---" >> "$LOG"
ifconfig eth0 2>/dev/null | head -n 3 >> "$LOG" || true
echo "=== KrabOS Aurora runtime check done ===" >> "$LOG"
""".replace("\r\n", "\n")

    xd_hook = r"""#!/bin/sh
sudo chmod 666 /dev/ttyS0 2>/dev/null || true
/opt/krabos-launch.sh &
""".replace("\r\n", "\n")

    entries = [
        ("opt", b"", 0o040755, 0, 0),
        ("opt/tcemirror", tcemirror.encode("utf-8"), 0o100644, 0, 0),
        ("opt/krabos-wallpaper.png", wallpaper_png, 0o100644, 0, 0),
        ("opt/firefox-policies.json", ff_policies.encode("utf-8"), 0o100644, 0, 0),
        ("opt/bootsync.sh", bootsync_sh.encode("utf-8"), 0o100755, 0, 0),
        ("opt/bootlocal.sh", bootlocal_sh.encode("utf-8"), 0o100755, 0, 0),
        ("opt/krabos-launch.sh", launch_sh.encode("utf-8"), 0o100755, 0, 0),
        ("opt/krabos-store.sh", store_sh.encode("utf-8"), 0o100755, 0, 0),
        ("opt/krabstore.py", (BASE_DIR / "krabstore.py").read_bytes(), 0o100755, 0, 0),
        ("opt/krabos-panel.sh", panel_sh.encode("utf-8"), 0o100755, 0, 0),
        ("opt/krabpanel.py", (BASE_DIR / "krabpanel.py").read_bytes(), 0o100755, 0, 0),
        ("opt/krabos-install.sh", install_sh.encode("utf-8"), 0o100755, 0, 0),
        ("opt/krabinstall.py", (BASE_DIR / "krabinstall.py").read_bytes(), 0o100755, 0, 0),
        ("etc", b"", 0o040755, 0, 0),
        ("etc/firefox", b"", 0o040755, 0, 0),
        ("etc/firefox/policies", b"", 0o040755, 0, 0),
        ("etc/firefox/policies/policies.json", ff_policies.encode("utf-8"), 0o100644, 0, 0),
        ("home", b"", 0o040755, 0, 0),
        ("home/tc", b"", 0o040755, 1001, 50),
        ("home/tc/.X.d", b"", 0o040755, 1001, 50),
        ("home/tc/.X.d/00-krabos-desktop", xd_hook.encode("utf-8"), 0o100755, 1001, 50),
        ("home/tc/.themes", b"", 0o040755, 1001, 50),
        ("home/tc/.themes/KrabOS-Aurora", b"", 0o040755, 1001, 50),
        ("home/tc/.themes/KrabOS-Aurora/openbox-3", b"", 0o040755, 1001, 50),
        ("home/tc/.themes/KrabOS-Aurora/openbox-3/themerc", openbox_themerc.encode("utf-8"), 0o100644, 1001, 50),
        ("home/tc/.config", b"", 0o040755, 1001, 50),
        ("home/tc/.config/openbox", b"", 0o040755, 1001, 50),
        ("home/tc/.config/openbox/rc.xml", openbox_rc.encode("utf-8"), 0o100644, 1001, 50),
        ("home/tc/.config/openbox/menu.xml", openbox_menu.encode("utf-8"), 0o100644, 1001, 50),
        ("home/tc/.config/gtk-3.0", b"", 0o040755, 1001, 50),
        ("home/tc/.config/gtk-3.0/settings.ini", gtk3_settings.encode("utf-8"), 0o100644, 1001, 50),
        ("home/tc/.config/gtk-3.0/gtk.css", gtk3_css.encode("utf-8"), 0o100644, 1001, 50),
        ("home/tc/.config/pcmanfm", b"", 0o040755, 1001, 50),
        ("home/tc/.config/pcmanfm/default", b"", 0o040755, 1001, 50),
        ("home/tc/.config/pcmanfm/default/pcmanfm.conf", pcmanfm_conf.encode("utf-8"), 0o100644, 1001, 50),
        ("home/tc/.config/pcmanfm/default/desktop-items-0.conf", pcmanfm_desktop_conf.encode("utf-8"), 0o100644, 1001, 50),
        ("home/tc/Desktop", b"", 0o040755, 1001, 50),
        ("home/tc/Desktop/Firefox.desktop", desk_firefox.encode("utf-8"), 0o100755, 1001, 50),
        ("home/tc/Desktop/AppStore.desktop", desk_store.encode("utf-8"), 0o100755, 1001, 50),
        ("home/tc/Desktop/Files.desktop", desk_files.encode("utf-8"), 0o100755, 1001, 50),
        ("home/tc/Desktop/Calculator.desktop", desk_calc.encode("utf-8"), 0o100755, 1001, 50),
        ("home/tc/Desktop/InstallKrabOS.desktop", desk_install.encode("utf-8"), 0o100755, 1001, 50),
    ]

    buf = bytearray()
    for idx, (name, data, mode, uid, gid) in enumerate(entries, start=1000):
        buf.extend(cpio_newc_entry(name, data, mode, uid, gid, ino=idx))
    buf.extend(cpio_newc_entry("TRAILER!!!", b"", 0, 0, 0, ino=0))
    buf.extend(b"\x00" * ((-len(buf)) % 512))

    with gzip.open(out_path, "wb", compresslevel=6) as gz:
        gz.write(buf)
    print(f"[overlay] Wrote {out_path} ({out_path.stat().st_size} bytes, wallpaper {len(wallpaper_png)} bytes)")


def update_boot_configs():
    isolinux_cfg = """SERIAL 0 115200
DEFAULT krabos
UI menu.c32
PROMPT 0
TIMEOUT 40
ONTIMEOUT krabos

MENU TITLE KrabOS Aurora Linux Desktop
MENU MARGIN 8
MENU WIDTH 68
MENU VSHIFT 5
MENU ROWS 5
MENU TABMSGROW 14
MENU TABMSG Press ENTER to boot, TAB to edit options
MENU HELPMSGROW 16
MENU HELPMSGENDROW -3
MENU AUTOBOOT Starting KrabOS Aurora in # seconds...
MENU COLOR screen       37;40   #c0ffffff #00000000 std
MENU COLOR border       36;40   #ff22d3ee #00000000 std
MENU COLOR title        1;36;40 #ff22d3ee #00000000 std
MENU COLOR sel          7;36;40 #ff090e1a #ff22d3ee all
MENU COLOR unsel        37;40   #ffe2e8f0 #00000000 std
MENU COLOR help         37;40   #ff94a3b8 #00000000 std
MENU COLOR timeout      36;40   #ff22d3ee #00000000 std
MENU COLOR timeout_msg  37;40   #ff94a3b8 #00000000 std
MENU COLOR tabmsg       36;40   #ff38bdf8 #00000000 std

LABEL krabos
MENU LABEL KrabOS Aurora Portable (Auto-Save Persistence)
TEXT HELP
Boot KrabOS Aurora with automatic persistence on KRABOS_USB / KRABOS_DATA
or any disk containing /tce or /krabos-data. Includes KrabStore & Firefox.
ENDTEXT
KERNEL /boot/vmlinuz64
INITRD /boot/krab64.gz
APPEND quiet loglevel=0 cde waitusb=5 noicons desktop=openbox max_loop=255 console=ttyS0,115200 console=tty0

LABEL krabos_safe
MENU LABEL KrabOS Aurora - Safe Graphics Mode (nomodeset)
TEXT HELP
Use fallback graphics if VMware 3D or hardware GPU fails.
ENDTEXT
KERNEL /boot/vmlinuz64
INITRD /boot/krab64.gz
APPEND loglevel=3 cde noicons desktop=openbox nomodeset max_loop=255 console=ttyS0,115200 console=tty0

LABEL krabos_text
MENU LABEL KrabOS Recovery Console (Text Only)
TEXT HELP
Boot to minimal root/tc shell without starting Xorg.
ENDTEXT
KERNEL /boot/vmlinuz64
INITRD /boot/krab64.gz
APPEND loglevel=3 text cde max_loop=255 console=ttyS0,115200 console=tty0
"""
    write_writable(ISO_SRC / "boot" / "isolinux" / "isolinux.cfg", isolinux_cfg)

    grub_cfg = """set default=0
set timeout=4
set menu_color_normal=light-gray/black
set menu_color_highlight=black/light-cyan

if loadfont unicode ; then
    set gfxmode=auto
    set gfxpayload=keep
    set gfxterm_font=unicode
    terminal_output gfxterm
fi

menuentry "KrabOS Aurora Portable (Auto-Save Persistence)" {
  linux /boot/vmlinuz64 quiet loglevel=0 cde waitusb=5 noicons desktop=openbox max_loop=255 console=ttyS0,115200 console=tty0
  initrd /boot/krab64.gz
}

menuentry "KrabOS Aurora - Safe Graphics Mode (nomodeset)" {
  linux /boot/vmlinuz64 loglevel=3 cde noicons desktop=openbox nomodeset max_loop=255 console=ttyS0,115200 console=tty0
  initrd /boot/krab64.gz
}

menuentry "KrabOS Recovery Console (Text Only)" {
  linux /boot/vmlinuz64 loglevel=3 text cde max_loop=255 console=ttyS0,115200 console=tty0
  initrd /boot/krab64.gz
}
"""
    write_writable(ISO_SRC / "EFI" / "BOOT" / "grub" / "grub.cfg", grub_cfg)
    (ISO_SRC / "boot" / "grub").mkdir(parents=True, exist_ok=True)
    write_writable(ISO_SRC / "boot" / "grub" / "grub.cfg", grub_cfg)


def to_cygpath(p: Path) -> str:
    s = str(p.resolve())
    if len(s) >= 2 and s[1] == ":":
        return f"/cygdrive/{s[0].lower()}" + s[2:].replace("\\", "/")
    return s.replace("\\", "/")


def build_iso():
    DIST_DIR.mkdir(parents=True, exist_ok=True)
    if OUT_ISO.exists():
        OUT_ISO.unlink()

    cmd = [
        str(XORRISO),
        "-as", "mkisofs",
        "-iso-level", "3",
        "-full-iso9660-filenames",
        "-volid", "KRABOS_LINUX",
        "-R", "-J",
        "-b", "boot/isolinux/isolinux.bin",
        "-c", "boot/isolinux/boot.cat",
        "-no-emul-boot",
        "-boot-load-size", "4",
        "-boot-info-table",
        "-eltorito-alt-boot",
        "-e", "EFI/BOOT/efiboot.img",
        "-no-emul-boot",
        "-output", to_cygpath(OUT_ISO),
        to_cygpath(ISO_SRC),
    ]
    print("[xorriso] Building hybrid BIOS+UEFI ISO ...", flush=True)
    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode != 0:
        print(res.stdout)
        print(res.stderr, file=sys.stderr)
        raise SystemExit(res.returncode)
    print(f"[done] Built {OUT_ISO} ({OUT_ISO.stat().st_size / (1024 * 1024):.2f} MB)")


def main():
    opt_dir = ISO_SRC / "cde" / "optional"
    existing = {p.name for p in opt_dir.glob("*.tcz")}

    onboot_path = ISO_SRC / "cde" / "onboot.lst"
    base_onboot = [
        l.strip() for l in onboot_path.read_text(encoding="utf-8").splitlines()
        if l.strip() and l.strip() not in DROP_EXTENSIONS
    ]

    print("[tcz] Resolving & downloading extensions (Openbox + feh + Aurora Desktop)...", flush=True)
    added_ordered = resolve_and_download_tcz(ROOT_EXTENSIONS, existing)

    final_onboot: list[str] = []
    seen: set[str] = set()
    for pkg in base_onboot + added_ordered:
        if pkg not in seen and pkg not in DROP_EXTENSIONS:
            seen.add(pkg)
            final_onboot.append(pkg)

    for p in list(opt_dir.glob("*.dep")) + [onboot_path]:
        if p.exists():
            txt = p.read_text(encoding="utf-8", errors="ignore").replace("\r\n", "\n").replace("\r", "\n")
            write_writable(p, txt)

    write_writable(onboot_path, "\n".join(final_onboot) + "\n")
    print(f"[tcz] Total onboot extensions: {len(final_onboot)}")

    overlay_gz = ISO_SRC / "boot" / "krabos-overlay.gz"
    build_overlay_gz(overlay_gz)
    combined = ISO_SRC / "boot" / "krab64.gz"
    with combined.open("wb") as out:
        out.write((ISO_SRC / "boot" / "corepure64.gz").read_bytes())
        out.write(overlay_gz.read_bytes())
    print(f"[initrd] Wrote {combined} ({combined.stat().st_size / (1024 * 1024):.2f} MB)")

    update_boot_configs()
    vg_dir = ISO_SRC / "voltgrid"
    if vg_dir.exists():
        shutil.rmtree(vg_dir)
    build_iso()


if __name__ == "__main__":
    main()
