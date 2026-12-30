#!/usr/bin/env python3
"""KrabPanel — Windows 11 style bottom taskbar & Start Menu for KrabOS Aurora.

Zero extra MB (Python 3.9 + GTK3 + Cairo vector icons), zero subprocess forks
in the periodic timer, optimized for Celeron G1610 + 2 GB DDR3.
"""

import datetime
import fcntl
import math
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

TASKBAR_H = 44
SIOCGIFADDR = 0x8915

# background-image: none; is REQUIRED so Adwaita:dark doesn't paint grey gradients over buttons.
CSS = b"""
window, .background {
    background-color: #090E1A;
    background-image: none;
    color: #F1F5F9;
    font-family: "DejaVu Sans", sans-serif;
}
.taskbar {
    background-color: #0B1120;
    background-image: none;
    border-top: 1px solid #22304A;
}
button.tb-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    padding: 0;
    min-width: 38px;
    min-height: 36px;
    box-shadow: none;
}
button.tb-btn:hover {
    background-color: #1A2742;
    background-image: none;
    border-color: #2A3F66;
}
button.tb-btn:active {
    background-color: #0E3A5C;
    background-image: none;
    border-color: #22D3EE;
}
button.tray-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 6px;
    color: #E2E8F0;
    padding: 2px 8px;
    font-size: 11px;
    box-shadow: none;
}
button.tray-btn:hover {
    background-color: #1A2742;
    background-image: none;
    color: #22D3EE;
}
button.pwr-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 6px;
    color: #F8FAFC;
    padding: 2px 9px;
    font-size: 13px;
    font-weight: bold;
    box-shadow: none;
}
button.pwr-btn:hover {
    background-color: #7F1D1D;
    background-image: none;
    border-color: #EF4444;
    color: #FFFFFF;
}
.tray-ram {
    color: #94A3B8;
    font-size: 10px;
}
.clock-time {
    color: #F8FAFC;
    font-size: 11px;
    font-weight: bold;
}
.clock-date {
    color: #94A3B8;
    font-size: 9px;
}
.start-menu {
    background-color: #0B1120;
    background-image: none;
    border: 1px solid #22D3EE;
    border-radius: 14px;
}
.start-title {
    color: #F1F5F9;
    font-size: 12px;
    font-weight: bold;
}
.start-search {
    background-color: #111A2E;
    background-image: none;
    color: #F8FAFC;
    border: 1px solid #22304A;
    border-radius: 9px;
    padding: 8px 12px;
    font-size: 12px;
}
.start-search:focus {
    border-color: #22D3EE;
}
button.start-tile {
    background-color: #111B30;
    background-image: none;
    border: 1px solid #1E2D4A;
    border-radius: 10px;
    color: #F1F5F9;
    padding: 8px 6px;
    font-size: 10px;
    font-weight: bold;
    box-shadow: none;
}
button.start-tile:hover {
    background-color: #192947;
    background-image: none;
    border-color: #22D3EE;
}
.start-footer {
    background-color: #080D18;
    border-top: 1px solid #1E293B;
    border-radius: 0 0 13px 13px;
}
.start-user {
    color: #CBD5E1;
    font-size: 11px;
    font-weight: bold;
}
tooltip, tooltip.background {
    background-color: #0F172A;
    color: #F8FAFC;
    border: 1px solid #22D3EE;
    border-radius: 6px;
}
menu {
    background-color: #0F172A;
    background-image: none;
    color: #F1F5F9;
    border: 1px solid #22D3EE;
}
menuitem {
    background-color: transparent;
    color: #F1F5F9;
    padding: 6px 14px;
}
menuitem:hover {
    background-color: #0284C7;
    color: #FFFFFF;
}
"""

PINNED_APPS = [
    ("firefox", "Firefox ESR", "Браузер", "firefox"),
    ("store", "KrabStore", "Магазин приложений", "/opt/krabos-store.sh"),
    ("files", "Проводник", "PCManFM", "pcmanfm"),
    ("vscode", "VS Code", "Редактор кода",
     "sh -c 'if [ -x /usr/local/bin/code ]; then exec /usr/local/bin/code; else exec /opt/krabos-store.sh; fi'"),
    ("calc", "Калькулятор", "Galculator", "galculator"),
    ("term", "Терминал", "ATerm", "aterm -bg '#0B1120' -fg '#E2E8F0' -cr '#22D3EE'"),
    ("install", "Установка ОС", "На USB / диск", "/opt/krabos-install.sh"),
]

START_EXTRA_APPS = [
    ("vlc", "VLC Player", "Медиаплеер", "sh -c 'which vlc >/dev/null 2>&1 && exec vlc || exec /opt/krabos-store.sh'"),
    ("gimp", "GIMP", "Редактор фото", "sh -c 'which gimp >/dev/null 2>&1 && exec gimp || exec /opt/krabos-store.sh'"),
    ("office", "LibreOffice", "Офис", "sh -c 'which libreoffice >/dev/null 2>&1 && exec libreoffice || exec /opt/krabos-store.sh'"),
    ("reboot", "Перезагрузка", "Система", "sudo reboot"),
    ("power", "Выключение", "Система", "sudo poweroff"),
]

_PCT_RE = re.compile(r"\[(\d+)%\]")
_AUDIO_MIXERS = ("Master", "PCM", "Front", "Speaker")


def get_monitor_size() -> tuple[int, int]:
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
            return f"RAM {max(0, total - avail)}/{total}M"
    except Exception:
        pass
    return "RAM --"


def query_volume() -> tuple[str, str]:
    for mixer in _AUDIO_MIXERS:
        try:
            r = subprocess.run(["amixer", "get", mixer], capture_output=True, text=True, timeout=2)
            if r.returncode != 0 or not r.stdout:
                continue
            m = _PCT_RE.search(r.stdout)
            if not m:
                continue
            muted = "[off]" in r.stdout
            return ("MUTE" if muted else f"{m.group(1)}%"), mixer
        except Exception:
            continue
    return "--", "Master"


def _round_rect(cr, x: float, y: float, w: float, h: float, r: float):
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 3 * math.pi / 2)
    cr.close_path()


def draw_icon(cr, kind: str, size: float):
    """Draw crisp Windows-11-style vector icons with Cairo (0 image files needed)."""
    s = size
    cx, cy = s / 2.0, s / 2.0

    if kind == "start":
        # Glowing 4-pane Windows 11 / KrabOS logo
        gap = s * 0.08
        pw = s * 0.30
        x0 = cx - pw - gap / 2
        y0 = cy - pw - gap / 2
        colors = [
            (0.13, 0.83, 0.93),  # top-left cyan
            (0.22, 0.74, 0.97),  # top-right sky
            (0.06, 0.65, 0.91),  # bottom-left blue
            (0.13, 0.83, 0.93),  # bottom-right cyan
        ]
        coords = [(x0, y0), (x0 + pw + gap, y0), (x0, y0 + pw + gap), (x0 + pw + gap, y0 + pw + gap)]
        for (rx, ry), (r, g, b) in zip(coords, colors):
            cr.set_source_rgb(r, g, b)
            _round_rect(cr, rx, ry, pw, pw, s * 0.06)
            cr.fill()

    elif kind == "search":
        cr.set_source_rgb(0.80, 0.86, 0.94)
        cr.set_line_width(s * 0.09)
        cr.arc(cx - s * 0.07, cy - s * 0.07, s * 0.22, 0, math.tau)
        cr.stroke()
        cr.set_line_cap(1)  # ROUND
        cr.move_to(cx + s * 0.09, cy + s * 0.09)
        cr.line_to(cx + s * 0.28, cy + s * 0.28)
        cr.stroke()

    elif kind == "firefox":
        # Vivid orange/blue browser globe
        cr.set_source_rgb(0.98, 0.52, 0.16)
        cr.arc(cx, cy, s * 0.38, 0, math.tau)
        cr.fill()
        cr.set_source_rgb(0.15, 0.45, 0.92)
        cr.arc(cx + s * 0.04, cy + s * 0.02, s * 0.24, 0, math.tau)
        cr.fill()
        cr.set_source_rgb(1.0, 0.78, 0.25)
        cr.set_line_width(s * 0.09)
        cr.arc(cx, cy, s * 0.33, math.pi * 0.85, math.pi * 1.95)
        cr.stroke()

    elif kind == "store":
        # Cyan shopping bag
        cr.set_source_rgb(0.13, 0.83, 0.93)
        _round_rect(cr, s * 0.18, s * 0.30, s * 0.64, s * 0.54, s * 0.10)
        cr.fill()
        cr.set_line_width(s * 0.08)
        cr.set_source_rgb(0.45, 0.92, 0.98)
        cr.arc(cx, s * 0.32, s * 0.16, math.pi, 0)
        cr.stroke()
        cr.set_source_rgb(0.04, 0.07, 0.14)
        cr.set_line_width(s * 0.08)
        cr.move_to(cx - s * 0.11, s * 0.50)
        cr.line_to(cx, s * 0.62)
        cr.line_to(cx + s * 0.13, s * 0.47)
        cr.stroke()

    elif kind == "files":
        # Windows 11 warm amber folder
        cr.set_source_rgb(0.95, 0.68, 0.15)
        _round_rect(cr, s * 0.14, s * 0.24, s * 0.32, s * 0.20, s * 0.05)
        cr.fill()
        cr.set_source_rgb(0.98, 0.78, 0.24)
        _round_rect(cr, s * 0.14, s * 0.32, s * 0.72, s * 0.48, s * 0.08)
        cr.fill()
        cr.set_source_rgb(0.99, 0.88, 0.48)
        cr.rectangle(s * 0.14, s * 0.36, s * 0.72, s * 0.06)
        cr.fill()

    elif kind == "vscode":
        # Blue VS Code rounded tile with crisp </>
        cr.set_source_rgb(0.08, 0.48, 0.89)
        _round_rect(cr, s * 0.14, s * 0.14, s * 0.72, s * 0.72, s * 0.16)
        cr.fill()
        cr.set_source_rgb(1.0, 1.0, 1.0)
        cr.set_line_width(s * 0.08)
        cr.set_line_cap(1)
        cr.set_line_join(1)
        cr.move_to(s * 0.38, s * 0.34)
        cr.line_to(s * 0.24, s * 0.50)
        cr.line_to(s * 0.38, s * 0.66)
        cr.stroke()
        cr.move_to(s * 0.62, s * 0.34)
        cr.line_to(s * 0.76, s * 0.50)
        cr.line_to(s * 0.62, s * 0.66)
        cr.stroke()
        cr.move_to(s * 0.54, s * 0.30)
        cr.line_to(s * 0.46, s * 0.70)
        cr.stroke()

    elif kind == "calc":
        cr.set_source_rgb(0.39, 0.40, 0.95)
        _round_rect(cr, s * 0.20, s * 0.12, s * 0.60, s * 0.76, s * 0.11)
        cr.fill()
        cr.set_source_rgb(0.88, 0.92, 1.0)
        _round_rect(cr, s * 0.28, s * 0.20, s * 0.44, s * 0.18, s * 0.04)
        cr.fill()
        for row in range(2):
            for col in range(3):
                cr.rectangle(s * (0.29 + col * 0.15), s * (0.47 + row * 0.16), s * 0.10, s * 0.10)
                cr.fill()

    elif kind == "term":
        cr.set_source_rgb(0.06, 0.12, 0.20)
        _round_rect(cr, s * 0.14, s * 0.18, s * 0.72, s * 0.64, s * 0.10)
        cr.fill()
        cr.set_source_rgb(0.20, 0.83, 0.60)
        cr.set_line_width(s * 0.07)
        cr.rectangle(s * 0.14, s * 0.18, s * 0.72, s * 0.64)
        cr.stroke()
        cr.set_line_cap(1)
        cr.move_to(s * 0.28, s * 0.38)
        cr.line_to(s * 0.44, s * 0.50)
        cr.line_to(s * 0.28, s * 0.62)
        cr.stroke()
        cr.move_to(s * 0.50, s * 0.62)
        cr.line_to(s * 0.70, s * 0.62)
        cr.stroke()

    elif kind == "install":
        cr.set_source_rgb(0.18, 0.83, 0.75)
        _round_rect(cr, s * 0.22, s * 0.16, s * 0.56, s * 0.68, s * 0.10)
        cr.fill()
        cr.set_source_rgb(0.04, 0.07, 0.14)
        cr.set_line_width(s * 0.09)
        cr.set_line_cap(1)
        cr.move_to(cx, s * 0.30)
        cr.line_to(cx, s * 0.60)
        cr.stroke()
        cr.move_to(cx - s * 0.15, s * 0.48)
        cr.line_to(cx, s * 0.63)
        cr.line_to(cx + s * 0.15, s * 0.48)
        cr.stroke()

    elif kind == "vlc":
        cr.set_source_rgb(0.98, 0.45, 0.09)
        cr.move_to(cx, s * 0.14)
        cr.line_to(s * 0.78, s * 0.82)
        cr.line_to(s * 0.22, s * 0.82)
        cr.close_path()
        cr.fill()
        cr.set_source_rgb(1.0, 1.0, 1.0)
        cr.rectangle(s * 0.35, s * 0.48, s * 0.30, s * 0.10)
        cr.fill()

    elif kind == "gimp":
        cr.set_source_rgb(0.65, 0.55, 0.98)
        cr.arc(cx, cy, s * 0.36, 0, math.tau)
        cr.fill()
        cr.set_source_rgb(1.0, 1.0, 1.0)
        cr.arc(cx - s * 0.12, cy - s * 0.08, s * 0.09, 0, math.tau)
        cr.arc(cx + s * 0.12, cy - s * 0.08, s * 0.09, 0, math.tau)
        cr.fill()

    elif kind == "office":
        cr.set_source_rgb(0.18, 0.83, 0.75)
        _round_rect(cr, s * 0.20, s * 0.12, s * 0.60, s * 0.76, s * 0.08)
        cr.fill()
        cr.set_source_rgb(0.05, 0.12, 0.20)
        for ry in (0.34, 0.48, 0.62):
            cr.rectangle(s * 0.30, s * ry, s * 0.40, s * 0.06)
            cr.fill()

    else:
        cr.set_source_rgb(0.94, 0.27, 0.27) if kind == "power" else cr.set_source_rgb(0.22, 0.74, 0.97)
        cr.set_line_width(s * 0.09)
        cr.set_line_cap(1)
        cr.arc(cx, cy + s * 0.04, s * 0.26, -math.pi * 0.3, math.pi * 1.3)
        cr.stroke()
        cr.move_to(cx, s * 0.18)
        cr.line_to(cx, cy + s * 0.02)
        cr.stroke()


def make_icon_widget(kind: str, px: int = 24) -> Gtk.DrawingArea:
    da = Gtk.DrawingArea()
    da.set_size_request(px, px)
    da.connect("draw", lambda _w, cr: draw_icon(cr, kind, float(px)))
    return da


class StartMenu(Gtk.Window):
    def __init__(self):
        super().__init__(type=Gtk.WindowType.TOPLEVEL)
        self.set_role("krab-startmenu")
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_default_size(520, 430)
        self.get_style_context().add_class("start-menu")

        outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.add(outer)

        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        body.set_margin_start(18)
        body.set_margin_end(18)
        body.set_margin_top(16)
        body.set_margin_bottom(14)
        outer.pack_start(body, True, True, 0)

        self.search = Gtk.Entry()
        self.search.set_placeholder_text("Поиск приложений...")
        self.search.get_style_context().add_class("start-search")
        self.search.connect("changed", lambda _e: self.render())
        body.pack_start(self.search, False, False, 0)

        lbl = Gtk.Label(label="Закреплённые приложения")
        lbl.set_xalign(0)
        lbl.get_style_context().add_class("start-title")
        body.pack_start(lbl, False, False, 0)

        scroll = Gtk.ScrolledWindow()
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        body.pack_start(scroll, True, True, 0)

        self.flow = Gtk.FlowBox()
        self.flow.set_max_children_per_line(4)
        self.flow.set_min_children_per_line(4)
        self.flow.set_selection_mode(Gtk.SelectionMode.NONE)
        self.flow.set_column_spacing(8)
        self.flow.set_row_spacing(8)
        self.flow.set_valign(Gtk.Align.START)
        scroll.add(self.flow)

        # Windows 11 style footer with user & power actions
        footer = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        footer.get_style_context().add_class("start-footer")
        footer.set_margin_start(18)
        footer.set_margin_end(14)
        footer.set_margin_top(8)
        footer.set_margin_bottom(8)
        outer.pack_end(footer, False, False, 0)

        user_lbl = Gtk.Label(label="KrabOS Aurora  •  tc")
        user_lbl.set_xalign(0)
        user_lbl.get_style_context().add_class("start-user")
        footer.pack_start(user_lbl, True, True, 0)

        reb = Gtk.Button(label="Перезагрузка")
        reb.get_style_context().add_class("tray-btn")
        reb.connect("clicked", lambda _b: self._launch_cmd("sudo reboot"))
        footer.pack_end(reb, False, False, 0)

        pwr = Gtk.Button(label="⏻ Выкл")
        pwr.get_style_context().add_class("pwr-btn")
        pwr.connect("clicked", lambda _b: self._launch_cmd("sudo poweroff"))
        footer.pack_end(pwr, False, False, 0)

        self.connect("key-press-event", self.on_key)
        self.connect("focus-out-event", lambda _w, _e: (self.hide(), False)[1])
        self.render()

    def _launch_cmd(self, cmd: str):
        self.hide()
        run_bg(cmd)

    def open_menu(self, sw: int, sh: int, focus_search: bool = False):
        self.search.set_text("")
        self.render()
        w, h = 520, 430
        x = max(8, (sw - w) // 2)
        y = max(8, sh - TASKBAR_H - h - 8)
        self.resize(w, h)
        self.move(x, y)
        self.show_all()
        self.present()
        if focus_search:
            self.search.grab_focus()

    def on_key(self, _w, ev):
        if ev.keyval == Gdk.KEY_Escape:
            self.hide()
            return True
        return False

    def render(self):
        for c in self.flow.get_children():
            c.destroy()
        q = self.search.get_text().strip().lower()
        for icon, name, sub, cmd in PINNED_APPS + START_EXTRA_APPS:
            if q and q not in name.lower() and q not in sub.lower():
                continue
            btn = Gtk.Button()
            btn.get_style_context().add_class("start-tile")
            btn.set_size_request(112, 76)
            vb = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=5)
            vb.set_halign(Gtk.Align.CENTER)
            vb.set_valign(Gtk.Align.CENTER)
            vb.pack_start(make_icon_widget(icon, 28), False, False, 0)
            nl = Gtk.Label(label=name)
            vb.pack_start(nl, False, False, 0)
            btn.add(vb)
            btn.connect("clicked", lambda _b, c=cmd: self._launch_cmd(c))
            self.flow.add(btn)
        self.flow.show_all()


class Taskbar(Gtk.Window):
    def __init__(self, sw: int, sh: int, start_menu: StartMenu):
        super().__init__(type=Gtk.WindowType.TOPLEVEL)
        self.start_menu = start_menu
        self._sw = sw
        self._sh = sh
        self._tick = 0
        self._mixer = "Master"
        self._vol_busy = False
        self._power_menu = None

        self.set_role("krab-taskbar")
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_accept_focus(False)
        self.set_type_hint(Gdk.WindowTypeHint.DOCK)
        self.stick()
        self.get_style_context().add_class("taskbar")
        self.apply_layout(sw, sh)

        row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        row.set_margin_start(10)
        row.set_margin_end(8)
        self.add(row)

        # Left subtle branding label
        brand = Gtk.Label(label="KrabOS")
        brand.get_style_context().add_class("tray-ram")
        row.pack_start(brand, False, False, 4)

        # Center Windows 11 style icon strip
        center = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        center.set_valign(Gtk.Align.CENTER)
        row.set_center_widget(center)

        start_btn = Gtk.Button()
        start_btn.set_tooltip_text("Пуск — приложения")
        start_btn.get_style_context().add_class("tb-btn")
        start_btn.add(make_icon_widget("start", 24))
        start_btn.connect("clicked", lambda _b: self.toggle_start(False))
        center.pack_start(start_btn, False, False, 0)

        search_btn = Gtk.Button()
        search_btn.set_tooltip_text("Поиск")
        search_btn.get_style_context().add_class("tb-btn")
        search_btn.add(make_icon_widget("search", 20))
        search_btn.connect("clicked", lambda _b: self.toggle_start(True))
        center.pack_start(search_btn, False, False, 0)

        for icon, name, _sub, cmd in PINNED_APPS:
            b = Gtk.Button()
            b.set_tooltip_text(name)
            b.get_style_context().add_class("tb-btn")
            b.add(make_icon_widget(icon, 24))
            b.connect("clicked", lambda _b, c=cmd: run_bg(c))
            center.pack_start(b, False, False, 0)

        # Right Windows 11 system tray
        pwr_btn = Gtk.Button(label="⏻")
        pwr_btn.set_tooltip_text("Питание")
        pwr_btn.get_style_context().add_class("pwr-btn")
        pwr_btn.connect("clicked", self.show_power_menu)
        row.pack_end(pwr_btn, False, False, 0)

        clock_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        clock_box.set_valign(Gtk.Align.CENTER)
        self.clock_time = Gtk.Label(label="--:--")
        self.clock_time.get_style_context().add_class("clock-time")
        self.clock_date = Gtk.Label(label="--.--.----")
        self.clock_date.get_style_context().add_class("clock-date")
        clock_box.pack_start(self.clock_time, False, False, 0)
        clock_box.pack_start(self.clock_date, False, False, 0)
        row.pack_end(clock_box, False, False, 8)

        self.vol_btn = Gtk.Button(label="VOL --")
        self.vol_btn.set_tooltip_text("Звук (клик — выкл/вкл)")
        self.vol_btn.get_style_context().add_class("tray-btn")
        self.vol_btn.connect("clicked", self.toggle_mute)
        row.pack_end(self.vol_btn, False, False, 0)

        self.net_lbl = Gtk.Label(label="LAN")
        self.net_lbl.get_style_context().add_class("tray-ram")
        row.pack_end(self.net_lbl, False, False, 6)

        self.ram_lbl = Gtk.Label(label="RAM")
        self.ram_lbl.get_style_context().add_class("tray-ram")
        row.pack_end(self.ram_lbl, False, False, 6)

        self.connect("map-event", lambda _w, _e: self.apply_layout(self._sw, self._sh))

        self.update_stats()
        self.refresh_volume_async()
        GLib.timeout_add_seconds(4, self.update_stats)

    def apply_layout(self, sw: int, sh: int):
        self._sw = sw
        self._sh = sh
        self.set_default_size(sw, TASKBAR_H)
        self.set_size_request(sw, TASKBAR_H)
        self.resize(sw, TASKBAR_H)
        self.move(0, max(0, sh - TASKBAR_H))

    def toggle_start(self, focus_search: bool):
        if self.start_menu.get_visible():
            self.start_menu.hide()
        else:
            self.start_menu.open_menu(self._sw, self._sh, focus_search=focus_search)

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
        self.vol_btn.set_label(lbl if lbl == "MUTE" else f"VOL {lbl}")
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
        self._power_menu.popup_at_widget(widget, Gdk.Gravity.NORTH, Gdk.Gravity.SOUTH, None)

    def update_stats(self):
        now = datetime.datetime.now()
        self.clock_time.set_text(now.strftime("%H:%M"))
        self.clock_date.set_text(now.strftime("%d.%m.%Y"))
        self.ram_lbl.set_text(read_ram())
        self.net_lbl.set_text(read_ip())
        self._tick += 1
        if self._tick % 4 == 0:
            self.refresh_volume_async()
        return True


def main():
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

    start_menu = StartMenu()
    bar = Taskbar(sw, sh, start_menu)

    if screen is not None:
        def on_size_changed(_scr):
            nw, nh = get_monitor_size()
            bar.apply_layout(nw, nh)

        screen.connect("size-changed", on_size_changed)

    bar.show_all()
    Gtk.main()


if __name__ == "__main__":
    main()
