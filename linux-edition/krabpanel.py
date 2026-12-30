#!/usr/bin/env python3
"""KrabPanel — lightweight Ubuntu-style Top Bar + Left Dock + App Drawer for KrabOS Aurora.

Uses existing Python 3.9 + GTK3 (0 extra MB added to the OS image).
"""

import datetime
import subprocess
from pathlib import Path

import gi

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, GLib, Gtk

TOP_H = 30
DOCK_W = 58

CSS = b"""
window, .background {
    background-color: #090E1A;
    color: #E2E8F0;
    font-family: "DejaVu Sans", sans-serif;
}
.topbar {
    background-color: #090E1A;
    border-bottom: 1px solid #1E293B;
    padding: 0 10px;
}
.dock {
    background-color: #0B1120;
    border-right: 1px solid #1E293B;
    padding: 8px 4px;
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
    padding: 18px;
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
    ("FF", "Firefox ESR", "#FB923C", "firefox"),
    ("KS", "KrabStore (Магазин)", "#22D3EE", "/opt/krabos-store.sh"),
    ("FM", "Файлы (PCManFM)", "#38BDF8", "pcmanfm"),
    ("VS", "VS Code / Установить", "#60A5FA", "sh -c 'if [ -x /usr/local/bin/code ]; then exec /usr/local/bin/code; else exec /opt/krabos-store.sh; fi'"),
    ("CA", "Калькулятор", "#818CF8", "galculator"),
    ("IN", "Установить KrabOS на USB/диск", "#2DD4BF", "/opt/krabos-install.sh"),
    ("TM", "Терминал", "#34D399", "aterm -bg '#0B1120' -fg '#E2E8F0' -cr '#22D3EE'"),
]

DRAWER_APPS = [
    ("Firefox ESR", "Браузер", "firefox"),
    ("KrabStore", "Магазин приложений", "/opt/krabos-store.sh"),
    ("Файлы", "PCManFM", "pcmanfm"),
    ("VS Code", "Редактор кода", "sh -c 'if [ -x /usr/local/bin/code ]; then exec /usr/local/bin/code; else exec /opt/krabos-store.sh; fi'"),
    ("Калькулятор", "Galculator", "galculator"),
    ("Установка ОС", "На USB / диск", "/opt/krabos-install.sh"),
    ("Терминал", "ATerm", "aterm -bg '#0B1120' -fg '#E2E8F0' -cr '#22D3EE'"),
    ("VLC Player", "Медиаплеер", "sh -c 'which vlc >/dev/null 2>&1 && exec vlc || exec /opt/krabos-store.sh'"),
    ("GIMP", "Редактор фото", "sh -c 'which gimp >/dev/null 2>&1 && exec gimp || exec /opt/krabos-store.sh'"),
    ("LibreOffice", "Офис", "sh -c 'which libreoffice >/dev/null 2>&1 && exec libreoffice || exec /opt/krabos-store.sh'"),
    ("Перезагрузка", "Система", "sudo reboot"),
    ("Выключение", "Система", "sudo poweroff"),
]


def run_bg(cmd: str):
    subprocess.Popen(["sh", "-c", f"{cmd} >/dev/null 2>&1 &"])


def read_ip() -> str:
    try:
        out = subprocess.check_output(["ifconfig", "eth0"], text=True, stderr=subprocess.DEVNULL)
        for tok in out.split():
            if tok.startswith("addr:"):
                return tok[5:]
    except Exception:
        pass
    return "offline"


def read_ram() -> str:
    try:
        mem = {}
        for line in Path("/proc/meminfo").read_text().splitlines():
            parts = line.split()
            if len(parts) >= 2:
                mem[parts[0].rstrip(":")] = int(parts[1])
        total = mem.get("MemTotal", 0) // 1024
        avail = mem.get("MemAvailable", 0) // 1024
        used = max(0, total - avail)
        return f"RAM {used}/{total}M"
    except Exception:
        return "RAM --"


def read_vol() -> str:
    try:
        out = subprocess.check_output(["amixer", "get", "Master"], text=True, stderr=subprocess.DEVNULL)
        muted = "[off]" in out
        for tok in out.split():
            if tok.startswith("[") and tok.endswith("%]"):
                return "MUTE" if muted else f"VOL {tok[1:-2]}%"
    except Exception:
        pass
    return "VOL --"


class AppDrawer(Gtk.Window):
    def __init__(self):
        super().__init__(type=Gtk.WindowType.TOPLEVEL)
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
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

        self.flow = Gtk.FlowBox()
        self.flow.set_max_children_per_line(4)
        self.flow.set_min_children_per_line(3)
        self.flow.set_selection_mode(Gtk.SelectionMode.NONE)
        self.flow.set_column_spacing(10)
        self.flow.set_row_spacing(10)
        box.pack_start(self.flow, True, True, 0)

        self.connect("key-press-event", self.on_key)
        self.render()

    def on_key(self, _w, ev):
        if ev.keyval == Gdk.KEY_Escape:
            self.hide()
            return True
        return False

    def render(self):
        for c in self.flow.get_children():
            self.flow.remove(c)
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
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_type_hint(Gdk.WindowTypeHint.DOCK)
        self.set_default_size(sw, TOP_H)
        self.move(0, 0)
        self.set_size_request(sw, TOP_H)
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

        self.update_stats()
        GLib.timeout_add_seconds(2, self.update_stats)

    def toggle_drawer(self, _b):
        if self.drawer.get_visible():
            self.drawer.hide()
        else:
            self.drawer.show_all()
            self.drawer.present()

    def toggle_mute(self, _b):
        subprocess.run(["amixer", "set", "Master", "toggle"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.update_stats()

    def show_power_menu(self, widget):
        menu = Gtk.Menu()
        for label, cmd in [("Перезагрузить", "sudo reboot"), ("Выключить ПК", "sudo poweroff")]:
            mi = Gtk.MenuItem(label=label)
            mi.connect("activate", lambda _m, c=cmd: run_bg(c))
            menu.append(mi)
        menu.show_all()
        menu.popup_at_widget(widget, Gdk.Gravity.SOUTH, Gdk.Gravity.NORTH, None)

    def update_stats(self):
        now = datetime.datetime.now()
        self.clock.set_text(now.strftime("%H:%M  •  %d.%m.%Y"))
        self.net_lbl.set_text(f"LAN {read_ip()}")
        self.ram_lbl.set_text(read_ram())
        self.vol_btn.set_label(read_vol())
        return True


class LeftDock(Gtk.Window):
    def __init__(self, sh: int, drawer: AppDrawer):
        super().__init__(type=Gtk.WindowType.TOPLEVEL)
        self.drawer = drawer
        self.set_decorated(False)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_skip_pager_hint(True)
        self.set_type_hint(Gdk.WindowTypeHint.DOCK)
        dock_h = max(300, sh - TOP_H)
        self.set_default_size(DOCK_W, dock_h)
        self.set_size_request(DOCK_W, dock_h)
        self.move(0, TOP_H)
        self.get_style_context().add_class("dock")

        col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        col.set_margin_top(12)
        col.set_margin_bottom(12)
        col.set_margin_start(7)
        col.set_margin_end(7)
        self.add(col)

        for badge, tip, color, cmd in DOCK_APPS:
            btn = Gtk.Button(label=badge)
            btn.set_tooltip_text(tip)
            btn.get_style_context().add_class("dock-btn")
            p = Gtk.CssProvider()
            p.load_from_data(f"button {{ color: {color}; }}".encode())
            btn.get_style_context().add_provider(p, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
            btn.connect("clicked", lambda _b, c=cmd: run_bg(c))
            col.pack_start(btn, False, False, 0)

        # Bottom Ubuntu 9-dot Show Apps button
        apps_btn = Gtk.Button(label="⊞")
        apps_btn.set_tooltip_text("Все приложения")
        apps_btn.get_style_context().add_class("apps-btn")
        apps_btn.connect("clicked", self.toggle_drawer)
        col.pack_end(apps_btn, False, False, 0)

    def toggle_drawer(self, _b):
        if self.drawer.get_visible():
            self.drawer.hide()
        else:
            self.drawer.show_all()
            self.drawer.present()


def main():
    screen = Gdk.Screen.get_default()
    sw = screen.get_width() if screen else 1280
    sh = screen.get_height() if screen else 800

    prov = Gtk.CssProvider()
    prov.load_from_data(CSS)
    Gtk.StyleContext.add_provider_for_screen(screen, prov, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)

    drawer = AppDrawer()
    top = TopBar(sw, drawer)
    dock = LeftDock(sh, drawer)
    top.show_all()
    dock.show_all()
    Gtk.main()


if __name__ == "__main__":
    main()
