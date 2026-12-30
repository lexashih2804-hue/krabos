#!/usr/bin/env python3
"""KrabPanel — lightweight Ubuntu-style Top Bar + Left Dock + App Drawer for KrabOS Aurora.

Optimized for low-spec hardware (e.g. Celeron G1610 + 2 GB DDR3):
- Zero subprocess forks in the periodic UI timer (pure Python /proc/meminfo & SIOCGIFADDR ioctl).
- Audio volume queried asynchronously off the GTK main thread.
- Dynamic monitor geometry & resolution resize handling.
- Reusable power menu, static CSS classes, proper widget destruction (no leaks).
"""

import datetime
import fcntl
import re
import signal
import socket
import struct
import subprocess
import threading
from pathlib import Path

import gi

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, GLib, Gtk

TOP_H = 30
DOCK_W = 58
SIOCGIFADDR = 0x8915

CSS = b"""
window, .background {
    background-color: #090E1A;
    color: #E2E8F0;
    font-family: "DejaVu Sans", sans-serif;
}
.topbar {
    background-color: #090E1A;
    border-bottom: 1px solid #1E293B;
}
.dock {
    background-color: #0B1120;
    border-right: 1px solid #1E293B;
}
.top-btn {
    background: transparent;
    color: #E2E8F0;
    border: none;
    border-radius: 6px;
    padding: 2px 10px;
    font-size: 11px;
    font-weight: bold;
}
.top-btn:hover {
    background-color: #1E293B;
    color: #22D3EE;
}
.clock-lbl {
    color: #F8FAFC;
    font-size: 11px;
    font-weight: bold;
}
.sys-lbl {
    color: #94A3B8;
    font-size: 10px;
}
.dock-btn {
    background-color: #131D33;
    color: #F8FAFC;
    border: 1px solid #1E293B;
    border-radius: 12px;
    font-size: 12px;
    font-weight: bold;
    min-width: 42px;
    min-height: 42px;
    padding: 0;
}
.dock-btn:hover {
    border-color: #22D3EE;
    background-color: #1A2947;
}
.dock-ff { color: #FB923C; }
.dock-ks { color: #22D3EE; }
.dock-fm { color: #38BDF8; }
.dock-vs { color: #60A5FA; }
.dock-ca { color: #818CF8; }
.dock-in { color: #2DD4BF; }
.dock-tm { color: #34D399; }
.apps-btn {
    background-color: #0E2942;
    color: #22D3EE;
    border: 1px solid #22D3EE;
    border-radius: 12px;
    font-size: 15px;
    font-weight: bold;
    min-width: 42px;
    min-height: 42px;
    padding: 0;
}
.apps-btn:hover {
    background-color: #0284C7;
    color: #FFFFFF;
}
.drawer {
    background-color: #0B1120;
    border: 1px solid #22D3EE;
    border-radius: 16px;
}
.drawer-title {
    color: #22D3EE;
    font-size: 16px;
    font-weight: bold;
}
.drawer-search {
    background-color: #111A2E;
    color: #F8FAFC;
    border: 1px solid #1E293B;
    border-radius: 10px;
    padding: 8px 12px;
}
.drawer-search:focus {
    border-color: #22D3EE;
}
.tile {
    background-color: #0F172A;
    border: 1px solid #1E293B;
    border-radius: 12px;
    padding: 10px;
    color: #F8FAFC;
    font-size: 11px;
    font-weight: bold;
}
.tile:hover {
    border-color: #22D3EE;
    background-color: #162440;
}
"""

DOCK_APPS = [
    ("FF", "Firefox ESR", "dock-ff", "firefox"),
    ("KS", "KrabStore (Магазин)", "dock-ks", "/opt/krabos-store.sh"),
    ("FM", "Файлы (PCManFM)", "dock-fm", "pcmanfm"),
    ("VS", "VS Code / Установить", "dock-vs",
     "sh -c 'if [ -x /usr/local/bin/code ]; then exec /usr/local/bin/code; else exec /opt/krabos-store.sh; fi'"),
    ("CA", "Калькулятор", "dock-ca", "galculator"),
    ("IN", "Установить KrabOS на USB/диск", "dock-in", "/opt/krabos-install.sh"),
    ("TM", "Терминал", "dock-tm", "aterm -bg '#0B1120' -fg '#E2E8F0' -cr '#22D3EE'"),
]

DRAWER_APPS = [
    ("Firefox ESR", "Браузер", "firefox"),
    ("KrabStore", "Магазин приложений", "/opt/krabos-store.sh"),
    ("Файлы", "PCManFM", "pcmanfm"),
    ("VS Code", "Редактор кода",
     "sh -c 'if [ -x /usr/local/bin/code ]; then exec /usr/local/bin/code; else exec /opt/krabos-store.sh; fi'"),
    ("Калькулятор", "Galculator", "galculator"),
    ("Установка ОС", "На USB / диск", "/opt/krabos-install.sh"),
    ("Терминал", "ATerm", "aterm -bg '#0B1120' -fg '#E2E8F0' -cr '#22D3EE'"),
    ("VLC Player", "Медиаплеер", "sh -c 'which vlc >/dev/null 2>&1 && exec vlc || exec /opt/krabos-store.sh'"),
    ("GIMP", "Редактор фото", "sh -c 'which gimp >/dev/null 2>&1 && exec gimp || exec /opt/krabos-store.sh'"),
    ("LibreOffice", "Офис", "sh -c 'which libreoffice >/dev/null 2>&1 && exec libreoffice || exec /opt/krabos-store.sh'"),
    ("Перезагрузка", "Система", "sudo reboot"),
    ("Выключение", "Система", "sudo poweroff"),
]

_PCT_RE = re.compile(r"\[(\d+)%\]")
_AUDIO_MIXERS = ("Master", "PCM", "Front", "Speaker")


def get_monitor_size() -> tuple[int, int]:
    """Return primary monitor (width, height) using non-deprecated Gdk 3.22+ API."""
    try:
        disp = Gdk.Display.get_default()
        if disp is not None:
            mon = disp.get_primary_monitor() or disp.get_monitor(0)
            if mon is not None:
                geo = mon.get_geometry()
                if geo.width > 0 and geo.height > 0:
                    return geo.width, geo.height
    except Exception:
        pass
    return 1280, 800


def run_bg(cmd: str):
    """Spawn a detached process without leaving zombie shell children."""
    try:
        subprocess.Popen(
            cmd,
            shell=True,
            start_new_session=True,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            close_fds=True,
        )
    except Exception:
        pass


def read_ip() -> str:
    """Read active IPv4 address directly via SIOCGIFADDR ioctl (0 forks)."""
    try:
        net_dir = Path("/sys/class/net")
        ifaces = [p.name for p in sorted(net_dir.iterdir()) if p.name != "lo"] if net_dir.exists() else ["eth0"]
    except Exception:
        ifaces = ["eth0"]

    sock = None
    try:
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        for iface in ifaces:
            try:
                ifreq = struct.pack("256s", iface[:15].encode("ascii", errors="ignore"))
                res = fcntl.ioctl(sock.fileno(), SIOCGIFADDR, ifreq)
                ip = socket.inet_ntoa(res[20:24])
                if ip and not ip.startswith("127."):
                    return ip
            except OSError:
                continue
    except Exception:
        pass
    finally:
        if sock is not None:
            try:
                sock.close()
            except Exception:
                pass
    return "offline"


def read_ram() -> str:
    """Read used/total RAM directly from /proc/meminfo (0 forks)."""
    try:
        total = 0
        avail = 0
        with open("/proc/meminfo", "r", encoding="ascii", errors="ignore") as f:
            for line in f:
                if line.startswith("MemTotal:"):
                    total = int(line.split()[1]) // 1024
                elif line.startswith("MemAvailable:"):
                    avail = int(line.split()[1]) // 1024
                if total and avail:
                    break
        if total > 0:
            used = max(0, total - avail)
            return f"RAM {used}/{total}M"
    except Exception:
        pass
    return "RAM --"


def query_volume() -> tuple[str, str]:
    """Return (label, mixer_name). Run off the GTK main thread."""
    for mixer in _AUDIO_MIXERS:
        try:
            r = subprocess.run(
                ["amixer", "get", mixer],
                capture_output=True,
                text=True,
                timeout=2,
            )
            if r.returncode != 0 or not r.stdout:
                continue
            out = r.stdout
            m = _PCT_RE.search(out)
            if not m:
                continue
            muted = "[off]" in out
            return ("MUTE" if muted else f"VOL {m.group(1)}%"), mixer
        except Exception:
            continue
    return "VOL --", "Master"


def set_dock_geometry(win: Gtk.Window, x: int, y: int, w: int, h: int):
    win.set_default_size(w, h)
    win.set_size_request(w, h)
    win.resize(w, h)
    win.move(x, y)


class AppDrawer(Gtk.Window):
    def __init__(self):
        super().__init__(type=Gtk.WindowType.TOPLEVEL)
        self.set_wmclass("krabpanel", "KrabPanel")
        self.set_role("krab-drawer")
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_default_size(640, 420)
        self.set_position(Gtk.WindowPosition.CENTER)
        self.get_style_context().add_class("drawer")

        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        box.set_margin_start(18)
        box.set_margin_end(18)
        box.set_margin_top(16)
        box.set_margin_bottom(16)
        self.add(box)

        hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        title = Gtk.Label(label="Приложения — KrabOS Aurora")
        title.set_xalign(0)
        title.get_style_context().add_class("drawer-title")
        hdr.pack_start(title, True, True, 0)
        close_btn = Gtk.Button(label="×")
        close_btn.get_style_context().add_class("top-btn")
        close_btn.connect("clicked", lambda _b: self.hide())
        hdr.pack_end(close_btn, False, False, 0)
        box.pack_start(hdr, False, False, 0)

        self.search = Gtk.Entry()
        self.search.set_placeholder_text("Поиск приложения...")
        self.search.get_style_context().add_class("drawer-search")
        self.search.connect("changed", lambda _e: self.render())
        box.pack_start(self.search, False, False, 0)

        scroll = Gtk.ScrolledWindow()
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        box.pack_start(scroll, True, True, 0)

        self.flow = Gtk.FlowBox()
        self.flow.set_max_children_per_line(4)
        self.flow.set_min_children_per_line(3)
        self.flow.set_selection_mode(Gtk.SelectionMode.NONE)
        self.flow.set_column_spacing(10)
        self.flow.set_row_spacing(10)
        self.flow.set_valign(Gtk.Align.START)
        scroll.add(self.flow)

        self.connect("key-press-event", self.on_key)
        self.connect("focus-out-event", self.on_focus_out)
        self.render()

    def open_drawer(self):
        self.search.set_text("")
        self.set_position(Gtk.WindowPosition.CENTER)
        self.show_all()
        self.present()
        self.search.grab_focus()

    def on_key(self, _w, ev):
        if ev.keyval == Gdk.KEY_Escape:
            self.hide()
            return True
        return False

    def on_focus_out(self, _w, _ev):
        self.hide()
        return False

    def render(self):
        for c in self.flow.get_children():
            c.destroy()
        q = self.search.get_text().strip().lower()
        for name, sub, cmd in DRAWER_APPS:
            if q and q not in name.lower() and q not in sub.lower():
                continue
            b = Gtk.Button(label=f"{name}\n{sub}")
            b.get_style_context().add_class("tile")
            b.set_size_request(136, 72)
            b.connect("clicked", self.launch, cmd)
            self.flow.add(b)
        self.flow.show_all()

    def launch(self, _b, cmd: str):
        self.hide()
        run_bg(cmd)


class TopBar(Gtk.Window):
    def __init__(self, sw: int, drawer: AppDrawer):
        super().__init__(type=Gtk.WindowType.TOPLEVEL)
        self.drawer = drawer
        self._sw = sw
        self._tick = 0
        self._mixer = "Master"
        self._vol_busy = False
        self._power_menu = None

        self.set_wmclass("krabpanel", "KrabPanel")
        self.set_role("krab-topbar")
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_accept_focus(False)
        self.set_type_hint(Gdk.WindowTypeHint.DOCK)
        self.stick()
        set_dock_geometry(self, 0, 0, sw, TOP_H)
        self.get_style_context().add_class("topbar")

        row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        row.set_margin_start(8)
        row.set_margin_end(10)
        self.add(row)

        act = Gtk.Button(label="Обзор")
        act.get_style_context().add_class("top-btn")
        act.connect("clicked", self.toggle_drawer)
        row.pack_start(act, False, False, 0)

        self.clock = Gtk.Label(label="--:--")
        self.clock.get_style_context().add_class("clock-lbl")
        row.set_center_widget(self.clock)

        pwr = Gtk.Button(label="⏻")
        pwr.set_tooltip_text("Выключить / Перезагрузить")
        pwr.get_style_context().add_class("top-btn")
        pwr.connect("clicked", self.show_power_menu)
        row.pack_end(pwr, False, False, 0)

        self.vol_btn = Gtk.Button(label="VOL --")
        self.vol_btn.set_tooltip_text("Нажми, чтобы выкл/вкл звук")
        self.vol_btn.get_style_context().add_class("top-btn")
        self.vol_btn.connect("clicked", self.toggle_mute)
        row.pack_end(self.vol_btn, False, False, 0)

        self.net_lbl = Gtk.Label(label="LAN")
        self.net_lbl.get_style_context().add_class("sys-lbl")
        row.pack_end(self.net_lbl, False, False, 4)

        self.ram_lbl = Gtk.Label(label="RAM")
        self.ram_lbl.get_style_context().add_class("sys-lbl")
        row.pack_end(self.ram_lbl, False, False, 4)

        self.connect("map-event", lambda _w, _e: self.apply_layout(self._sw))

        self.update_stats()
        self.refresh_volume_async()
        # Tick every 4s instead of 2s (0 forks per tick for clock/RAM/IP).
        GLib.timeout_add_seconds(4, self.update_stats)

    def apply_layout(self, sw: int):
        self._sw = sw
        set_dock_geometry(self, 0, 0, sw, TOP_H)

    def toggle_drawer(self, _b):
        if self.drawer.get_visible():
            self.drawer.hide()
        else:
            self.drawer.open_drawer()

    def refresh_volume_async(self):
        if self._vol_busy:
            return
        self._vol_busy = True

        def worker():
            try:
                lbl, mixer = query_volume()
                GLib.idle_add(self._apply_volume, lbl, mixer)
            finally:
                self._vol_busy = False

        threading.Thread(target=worker, daemon=True).start()

    def _apply_volume(self, lbl: str, mixer: str):
        self._mixer = mixer
        self.vol_btn.set_label(lbl)
        return False

    def toggle_mute(self, _b):
        def worker():
            try:
                subprocess.run(
                    ["amixer", "set", self._mixer, "toggle"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    timeout=2,
                )
            except Exception:
                pass
            lbl, mixer = query_volume()
            GLib.idle_add(self._apply_volume, lbl, mixer)

        threading.Thread(target=worker, daemon=True).start()

    def show_power_menu(self, widget):
        if self._power_menu is None:
            menu = Gtk.Menu()
            for label, cmd in [("Перезагрузить", "sudo reboot"), ("Выключить ПК", "sudo poweroff")]:
                mi = Gtk.MenuItem(label=label)
                mi.connect("activate", lambda _m, c=cmd: run_bg(c))
                menu.append(mi)
            menu.show_all()
            self._power_menu = menu
        self._power_menu.popup_at_widget(widget, Gdk.Gravity.SOUTH, Gdk.Gravity.NORTH, None)

    def update_stats(self):
        now = datetime.datetime.now()
        self.clock.set_text(now.strftime("%H:%M  •  %d.%m.%Y"))
        self.ram_lbl.set_text(read_ram())
        self.net_lbl.set_text(f"LAN {read_ip()}")
        self._tick += 1
        # Poll ALSA volume in background roughly every 16 seconds.
        if self._tick % 4 == 0:
            self.refresh_volume_async()
        return True


class LeftDock(Gtk.Window):
    def __init__(self, sh: int, drawer: AppDrawer):
        super().__init__(type=Gtk.WindowType.TOPLEVEL)
        self.drawer = drawer
        self._sh = sh

        self.set_wmclass("krabpanel", "KrabPanel")
        self.set_role("krab-dock")
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_accept_focus(False)
        self.set_type_hint(Gdk.WindowTypeHint.DOCK)
        self.stick()
        set_dock_geometry(self, 0, TOP_H, DOCK_W, max(300, sh - TOP_H))
        self.get_style_context().add_class("dock")

        col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        col.set_margin_top(12)
        col.set_margin_bottom(12)
        col.set_margin_start(7)
        col.set_margin_end(7)
        self.add(col)

        for badge, tip, cls, cmd in DOCK_APPS:
            btn = Gtk.Button(label=badge)
            btn.set_tooltip_text(tip)
            ctx = btn.get_style_context()
            ctx.add_class("dock-btn")
            ctx.add_class(cls)
            btn.connect("clicked", lambda _b, c=cmd: run_bg(c))
            col.pack_start(btn, False, False, 0)

        apps_btn = Gtk.Button(label="⊞")
        apps_btn.set_tooltip_text("Все приложения")
        apps_btn.get_style_context().add_class("apps-btn")
        apps_btn.connect("clicked", self.toggle_drawer)
        col.pack_end(apps_btn, False, False, 0)

        self.connect("map-event", lambda _w, _e: self.apply_layout(self._sh))

    def apply_layout(self, sh: int):
        self._sh = sh
        set_dock_geometry(self, 0, TOP_H, DOCK_W, max(300, sh - TOP_H))

    def toggle_drawer(self, _b):
        if self.drawer.get_visible():
            self.drawer.hide()
        else:
            self.drawer.open_drawer()


def main():
    # Single-instance guard so panel never duplicates on re-launch.
    lock_fd = open("/tmp/krabpanel.lock", "w")
    try:
        fcntl.flock(lock_fd.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        return

    signal.signal(signal.SIGTERM, lambda _s, _f: Gtk.main_quit())

    sw, sh = get_monitor_size()
    screen = Gdk.Screen.get_default()

    prov = Gtk.CssProvider()
    prov.load_from_data(CSS)
    if screen is not None:
        Gtk.StyleContext.add_provider_for_screen(screen, prov, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)

    drawer = AppDrawer()
    top = TopBar(sw, drawer)
    dock = LeftDock(sh, drawer)

    if screen is not None:
        def on_size_changed(_scr):
            nw, nh = get_monitor_size()
            top.apply_layout(nw)
            dock.apply_layout(nh)

        screen.connect("size-changed", on_size_changed)

    top.show_all()
    dock.show_all()
    Gtk.main()


if __name__ == "__main__":
    main()
