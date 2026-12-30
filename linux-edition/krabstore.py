#!/usr/bin/env python3
"""KrabStore — modern dark-glass GTK3 App Store for KrabOS Aurora Linux Desktop.

Features a Steam-style live download panel (Cairo speed graph, MB/s, peak speed,
downloaded/total MB, ETA, percentage, stage indicator) for VS Code and 3,300+
TinyCore 15.x x86_64 packages.
"""

from __future__ import annotations

import fcntl
import gzip
import os
import shutil
import subprocess
import threading
import time
from collections import deque
from pathlib import Path

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk

DESKTOP_DIR = Path("/home/tc/Desktop")
APPS_DIR = Path("/opt/krabapps")
INFO_LST_GZ = Path("/tmp/tce/info.lst.gz")

CSS = b"""
window, .background {
    background-color: #070C18;
    color: #E2E8F0;
    font-family: "DejaVu Sans", sans-serif;
}
.sidebar {
    background-color: #0B1120;
    border-right: 1px solid #1E293B;
    padding: 14px 10px;
}
.brand-title {
    color: #22D3EE;
    font-size: 19px;
    font-weight: bold;
}
.brand-sub {
    color: #64748B;
    font-size: 10px;
}
.cat-btn {
    background-color: transparent;
    background-image: none;
    color: #CBD5E1;
    border: 1px solid transparent;
    border-radius: 10px;
    padding: 9px 12px;
    font-size: 12px;
    box-shadow: none;
}
.cat-btn:hover {
    background-color: #131E35;
    background-image: none;
    color: #FFFFFF;
}
.cat-btn-active {
    background-color: #0E2942;
    background-image: none;
    border: 1px solid #22D3EE;
    color: #22D3EE;
    font-weight: bold;
}
.header-bar {
    background-color: #0B1120;
    border-bottom: 1px solid #1E293B;
    padding: 12px 18px;
}
entry.search {
    background-color: #111A2E;
    color: #F8FAFC;
    border: 1px solid #1E293B;
    border-radius: 10px;
    padding: 8px 12px;
    font-size: 12px;
}
entry.search:focus {
    border-color: #22D3EE;
}
.card {
    background-color: #0F172A;
    border: 1px solid #1E293B;
    border-radius: 14px;
    padding: 14px;
}
.card:hover {
    border-color: #38BDF8;
    background-color: #131D33;
}
.badge {
    border-radius: 12px;
    font-size: 16px;
    font-weight: bold;
    color: #070C18;
    padding: 10px;
}
.badge-cyan { background-color: #22D3EE; }
.badge-sky { background-color: #38BDF8; }
.badge-blue { background-color: #60A5FA; }
.badge-orange { background-color: #FB923C; }
.badge-amber { background-color: #F97316; }
.badge-yellow { background-color: #FACC15; }
.badge-red { background-color: #F87171; }
.badge-green { background-color: #4ADE80; }
.badge-violet { background-color: #A78BFA; }
.badge-light { background-color: #E2E8F0; }
.badge-teal { background-color: #2DD4BF; }
.badge-rose { background-color: #FB7185; }
.badge-indigo { background-color: #818CF8; }
.badge-emerald { background-color: #34D399; }
button.cancel-btn {
    background-color: #3B1219;
    color: #FCA5A5;
    border: 1px solid #EF4444;
    border-radius: 8px;
    padding: 3px 10px;
    font-size: 10px;
    font-weight: bold;
}
button.cancel-btn:hover {
    background-color: #7F1D1D;
    color: #FFFFFF;
}
.app-name {
    color: #F8FAFC;
    font-size: 14px;
    font-weight: bold;
}
.app-tag {
    color: #22D3EE;
    font-size: 10px;
    font-weight: bold;
}
.app-desc {
    color: #94A3B8;
    font-size: 11px;
}
button.install-btn {
    background-color: #0284C7;
    background-image: none;
    color: #FFFFFF;
    border: 1px solid #38BDF8;
    border-radius: 9px;
    padding: 6px 14px;
    font-size: 11px;
    font-weight: bold;
    box-shadow: none;
}
button.install-btn:hover {
    background-color: #0EA5E9;
    background-image: none;
}
button.open-btn {
    background-color: #0F2F2E;
    background-image: none;
    color: #2DD4BF;
    border: 1px solid #14B8A6;
    border-radius: 9px;
    padding: 6px 14px;
    font-size: 11px;
    font-weight: bold;
    box-shadow: none;
}
button.open-btn:hover {
    background-color: #115E59;
    background-image: none;
    color: #FFFFFF;
}
.dl-panel {
    background-color: #0B1120;
    border-top: 2px solid #22D3EE;
    padding: 10px 16px;
}
.dl-title {
    color: #F8FAFC;
    font-size: 12px;
    font-weight: bold;
}
.dl-stage {
    color: #22D3EE;
    font-size: 10px;
    font-weight: bold;
}
.dl-metric-lbl {
    color: #64748B;
    font-size: 9px;
}
.dl-metric-val {
    color: #F8FAFC;
    font-size: 12px;
    font-weight: bold;
}
progressbar trough {
    background-color: #1E293B;
    border-radius: 4px;
    min-height: 7px;
}
progressbar progress {
    background-color: #22D3EE;
    border-radius: 4px;
    min-height: 7px;
}
"""

FEATURED = [
    ("vscode", "VS Code", "Разработка", "Редактор кода от Microsoft (офиц. Linux x64)", "tar_gz",
     "https://code.visualstudio.com/sha/download?build=stable&os=linux-x64",
     "/usr/local/bin/code", "VS", "badge-sky"),
    ("firefox", "Firefox ESR", "Браузеры", "Быстрый браузер с тёмной темой Aurora", "tcz",
     "firefox-ESR.tcz", "firefox", "FF", "badge-orange"),
    ("chromium", "Chromium", "Браузеры", "Браузер с открытым кодом на базе Chrome", "tcz",
     "chromium-browser.tcz", "chromium", "CR", "badge-blue"),
    ("brave", "Brave Browser", "Браузеры", "Приватный браузер с блокировкой рекламы", "tcz",
     "brave-browser.tcz", "brave-browser", "BR", "badge-amber"),
    ("geany", "Geany IDE", "Разработка", "Лёгкая и быстрая среда разработки (C/Python/Web)", "tcz",
     "geany.tcz", "geany", "GE", "badge-yellow"),
    ("git", "Git", "Разработка", "Система контроля версий для проектов", "tcz",
     "git.tcz", "aterm -bg '#0B1120' -fg '#E2E8F0' -e sh -c 'git --version; exec sh'", "GT", "badge-red"),
    ("node", "Node.js", "Разработка", "Среда выполнения JavaScript и npm", "tcz",
     "node.tcz", "aterm -bg '#0B1120' -fg '#E2E8F0' -e sh -c 'node -v; exec sh'", "JS", "badge-green"),
    ("vlc", "VLC Player", "Медиа", "Видео- и аудиоплеер для всех форматов", "tcz",
     "vlc.tcz", "vlc", "VL", "badge-orange"),
    ("gimp", "GIMP", "Медиа", "Мощный графический редактор изображений", "tcz",
     "gimp.tcz", "gimp", "GM", "badge-violet"),
    ("inkscape", "Inkscape", "Медиа", "Векторный графический редактор SVG", "tcz",
     "inkscape.tcz", "inkscape", "IK", "badge-light"),
    ("audacity", "Audacity", "Медиа", "Запись и монтаж звука", "tcz",
     "audacity.tcz", "audacity", "AU", "badge-sky"),
    ("libreoffice", "LibreOffice", "Офис", "Документы, таблицы и презентации", "tcz",
     "libreoffice.tcz", "libreoffice", "LO", "badge-teal"),
    ("filezilla", "FileZilla", "Офис", "FTP / SFTP клиент для серверов", "tcz",
     "filezilla.tcz", "filezilla", "FZ", "badge-red"),
    ("transmission", "Transmission", "Офис", "Лёгкий торрент-клиент", "tcz",
     "transmission.tcz", "transmission-gtk", "TR", "badge-rose"),
    ("pcmanfm", "PCManFM", "Утилиты", "Быстрый файловый менеджер", "tcz",
     "pcmanfm.tcz", "pcmanfm", "FM", "badge-cyan"),
    ("galculator", "Calculator", "Утилиты", "Инженерный калькулятор", "tcz",
     "galculator.tcz", "galculator", "CA", "badge-indigo"),
    ("htop", "htop", "Утилиты", "Монитор процессов, CPU и памяти", "tcz",
     "htop.tcz", "aterm -bg '#0B1120' -fg '#E2E8F0' -e htop", "HT", "badge-emerald"),
]

CATEGORIES = ["Все", "Разработка", "Браузеры", "Медиа", "Офис", "Утилиты", "Все 3300+"]


def fmt_speed(bps: float) -> str:
    if bps >= 1024 * 1024:
        return f"{bps / (1024 * 1024):.2f} MB/s"
    if bps >= 1024:
        return f"{bps / 1024:.0f} KB/s"
    return f"{bps:.0f} B/s"


def fmt_size(b: float) -> str:
    if b >= 1024 * 1024:
        return f"{b / (1024 * 1024):.1f} MB"
    if b >= 1024:
        return f"{b / 1024:.0f} KB"
    return f"{int(b)} B"


def fmt_eta(sec: float | None) -> str:
    if sec is None or sec < 0 or sec > 36000:
        return "--:--"
    m, s = divmod(int(sec), 60)
    return f"{m:02d}:{s:02d}"


def is_installed(kind: str, source: str, app_id: str) -> bool:
    if app_id == "vscode":
        return Path("/usr/local/bin/code").exists()
    if kind == "tcz":
        base = source[:-4] if source.endswith(".tcz") else source
        return Path(f"/usr/local/tce.installed/{base}").exists()
    return False


def create_desktop_shortcut(name: str, cmd: str, icon: str = "application-x-executable"):
    try:
        DESKTOP_DIR.mkdir(parents=True, exist_ok=True)
        fname = "".join(c for c in name if c.isalnum() or c in ("-", "_")) or "App"
        path = DESKTOP_DIR / f"{fname}.desktop"
        path.write_text(
            f"[Desktop Entry]\nType=Application\nName={name}\nExec={cmd}\nIcon={icon}\nTerminal=false\n",
            encoding="utf-8",
        )
        os.chmod(path, 0o755)
    except Exception:
        pass


def probe_content_length(url: str) -> int:
    try:
        r = subprocess.run(["wget", "--spider", "-S", url], capture_output=True, text=True, timeout=12)
        last_val = 0
        for line in (r.stderr or "").splitlines():
            low = line.lower().strip()
            if low.startswith("content-length:"):
                val = int(low.split(":", 1)[1].strip())
                if val > 100_000:
                    last_val = val
        return last_val
    except Exception:
        return 0


class SpeedGraph(Gtk.DrawingArea):
    """Steam-style real-time download speed area chart."""

    def __init__(self):
        super().__init__()
        self.set_size_request(260, 56)
        self.samples: deque[float] = deque([0.0] * 48, maxlen=48)
        self.peak = 1024.0
        self.connect("draw", self.on_draw)

    def push(self, bps: float):
        self.samples.append(max(0.0, bps))
        self.peak = max(1024.0, max(self.samples) * 1.15)
        self.queue_draw()

    def reset(self):
        self.samples = deque([0.0] * 48, maxlen=48)
        self.peak = 1024.0
        self.queue_draw()

    def on_draw(self, _widget, cr):
        alloc = self.get_allocation()
        w = float(alloc.width)
        h = float(alloc.height)

        # Dark chart background
        cr.set_source_rgb(0.03, 0.05, 0.10)
        cr.rectangle(0, 0, w, h)
        cr.fill()

        # Subtle horizontal grid lines
        cr.set_source_rgba(0.12, 0.16, 0.25, 0.9)
        cr.set_line_width(1.0)
        for frac in (0.25, 0.5, 0.75):
            yy = h * frac
            cr.move_to(0, yy)
            cr.line_to(w, yy)
            cr.stroke()

        vals = list(self.samples)
        if not vals:
            return
        step = w / max(1, len(vals) - 1)

        # Filled cyan area (Steam style)
        cr.move_to(0, h)
        for i, v in enumerate(vals):
            x = i * step
            y = h - (v / self.peak) * (h - 6.0) - 2.0
            cr.line_to(x, y)
        cr.line_to(w, h)
        cr.close_path()
        cr.set_source_rgba(0.13, 0.83, 0.93, 0.28)
        cr.fill()

        # Crisp cyan line on top
        cr.set_source_rgb(0.13, 0.83, 0.93)
        cr.set_line_width(2.0)
        for i, v in enumerate(vals):
            x = i * step
            y = h - (v / self.peak) * (h - 6.0) - 2.0
            if i == 0:
                cr.move_to(x, y)
            else:
                cr.line_to(x, y)
        cr.stroke()


class KrabStore(Gtk.Window):
    def __init__(self):
        super().__init__(title="KrabStore — Магазин приложений KrabOS")
        self.set_default_size(980, 650)
        self.set_position(Gtk.WindowPosition.CENTER)

        self.active_cat = "Все"
        self.busy = False
        self.refresh_busy = False
        self.active_proc = None
        self.cancel_req = False
        self._search_timer = 0
        self.repo_pkgs: list[str] = []
        self.cat_buttons: dict[str, Gtk.Button] = {}
        self.peak_bps = 0.0

        provider = Gtk.CssProvider()
        provider.load_from_data(CSS)
        Gtk.StyleContext.add_provider_for_screen(
            self.get_screen(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
        )

        root = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL)
        self.add(root)

        # Sidebar
        sb = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        sb.set_size_request(190, -1)
        sb.get_style_context().add_class("sidebar")
        root.pack_start(sb, False, False, 0)

        t1 = Gtk.Label(label="KrabStore")
        t1.set_xalign(0)
        t1.get_style_context().add_class("brand-title")
        sb.pack_start(t1, False, False, 0)

        t2 = Gtk.Label(label="KrabOS Aurora • Steam Stats")
        t2.set_xalign(0)
        t2.get_style_context().add_class("brand-sub")
        sb.pack_start(t2, False, False, 10)

        for cat in CATEGORIES:
            btn = Gtk.Button()
            lbl = Gtk.Label(label=cat)
            lbl.set_xalign(0.0)
            btn.add(lbl)
            btn.get_style_context().add_class("cat-btn")
            btn.connect("clicked", self.on_category, cat)
            self.cat_buttons[cat] = btn
            sb.pack_start(btn, False, False, 0)
        self.highlight_cat()

        # Right area
        main = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        root.pack_start(main, True, True, 0)

        hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        hdr.get_style_context().add_class("header-bar")
        main.pack_start(hdr, False, False, 0)

        self.search = Gtk.Entry()
        self.search.set_placeholder_text("Поиск: VS Code, VLC, GIMP, Git, Python, 3300+ пакетов...")
        self.search.get_style_context().add_class("search")
        self.search.connect("changed", self.on_search_changed)
        hdr.pack_start(self.search, True, True, 0)

        self.refresh_btn = Gtk.Button(label="Обновить")
        self.refresh_btn.get_style_context().add_class("install-btn")
        self.refresh_btn.connect("clicked", self.on_refresh)
        hdr.pack_start(self.refresh_btn, False, False, 0)

        scroll = Gtk.ScrolledWindow()
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        main.pack_start(scroll, True, True, 0)

        self.grid_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        self.grid_wrap.set_margin_start(16)
        self.grid_wrap.set_margin_end(16)
        self.grid_wrap.set_margin_top(16)
        self.grid_wrap.set_margin_bottom(16)
        scroll.add(self.grid_wrap)

        # Steam-style Download Manager Panel
        dl = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=16)
        dl.get_style_context().add_class("dl-panel")
        main.pack_start(dl, False, False, 0)

        self.graph = SpeedGraph()
        dl.pack_start(self.graph, False, False, 0)

        right_dl = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        dl.pack_start(right_dl, True, True, 0)

        top_dl = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        self.dl_title = Gtk.Label(label="Нет активных загрузок")
        self.dl_title.set_xalign(0)
        self.dl_title.get_style_context().add_class("dl-title")
        self.dl_stage = Gtk.Label(label="ОЖИДАНИЕ")
        self.dl_stage.get_style_context().add_class("dl-stage")
        self.cancel_btn = Gtk.Button(label="Отмена")
        self.cancel_btn.get_style_context().add_class("cancel-btn")
        self.cancel_btn.set_sensitive(False)
        self.cancel_btn.connect("clicked", self.on_cancel)
        top_dl.pack_start(self.dl_title, True, True, 0)
        top_dl.pack_end(self.cancel_btn, False, False, 0)
        top_dl.pack_end(self.dl_stage, False, False, 6)
        right_dl.pack_start(top_dl, False, False, 0)

        self.pbar = Gtk.ProgressBar()
        self.pbar.set_fraction(0.0)
        right_dl.pack_start(self.pbar, False, False, 0)

        metrics = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=20)
        self.m_speed = self._make_metric(metrics, "СКОРОСТЬ", "0 B/s")
        self.m_peak = self._make_metric(metrics, "ПИК", "0 B/s")
        self.m_size = self._make_metric(metrics, "ЗАГРУЖЕНО", "0 MB / --")
        self.m_pct = self._make_metric(metrics, "ПРОГРЕСС", "0%")
        self.m_eta = self._make_metric(metrics, "ОСТАЛОСЬ", "--:--")
        right_dl.pack_start(metrics, False, False, 0)

        self.load_repo_index()
        self.render_grid()
        self.connect("destroy", Gtk.main_quit)

    def _make_metric(self, parent, title: str, val: str) -> Gtk.Label:
        b = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1)
        tl = Gtk.Label(label=title)
        tl.set_xalign(0)
        tl.get_style_context().add_class("dl-metric-lbl")
        vl = Gtk.Label(label=val)
        vl.set_xalign(0)
        vl.get_style_context().add_class("dl-metric-val")
        b.pack_start(tl, False, False, 0)
        b.pack_start(vl, False, False, 0)
        parent.pack_start(b, False, False, 0)
        return vl

    def update_dl_stats(self, title=None, stage=None, speed=None, downloaded=None, total=None, frac=None, eta=None):
        if title is not None:
            self.dl_title.set_text(title)
        if stage is not None:
            self.dl_stage.set_text(stage)
        if speed is not None:
            if speed > self.peak_bps:
                self.peak_bps = speed
            self.m_speed.set_text(fmt_speed(speed))
            self.m_peak.set_text(fmt_speed(self.peak_bps))
            self.graph.push(speed)
        if downloaded is not None:
            tot_s = fmt_size(total) if total and total > 0 else "--"
            self.m_size.set_text(f"{fmt_size(downloaded)} / {tot_s}")
        if frac is not None:
            f = max(0.0, min(1.0, frac))
            self.pbar.set_fraction(f)
            self.m_pct.set_text(f"{f * 100:.1f}%")
        if eta is not None:
            self.m_eta.set_text(fmt_eta(eta))

    def highlight_cat(self):
        for cat, btn in self.cat_buttons.items():
            ctx = btn.get_style_context()
            ctx.add_class("cat-btn-active") if cat == self.active_cat else ctx.remove_class("cat-btn-active")

    def on_category(self, _btn, cat: str):
        self.active_cat = cat
        self.highlight_cat()
        self.render_grid()

    def on_search_changed(self, _e):
        if self._search_timer:
            GLib.source_remove(self._search_timer)
        self._search_timer = GLib.timeout_add(150, self._debounced_render)

    def _debounced_render(self):
        self._search_timer = 0
        self.render_grid()
        return False

    def on_cancel(self, _b):
        if not self.busy:
            return
        self.cancel_req = True
        proc = self.active_proc
        if proc is not None and proc.poll() is None:
            try:
                proc.terminate()
            except Exception:
                pass
        self.update_dl_stats(stage="ОТМЕНЯЕТСЯ...", speed=0.0)

    def on_refresh(self, _btn):
        if self.refresh_busy:
            return
        self.refresh_busy = True

        def worker():
            try:
                GLib.idle_add(self.update_dl_stats, "Индекс репозитория", "ОБНОВЛЕНИЕ", 0.0, 0, 0, 0.3, None)
                subprocess.run(
                    ["wget", "-q", "-T", "10", "-O", str(INFO_LST_GZ),
                     "http://repo.tinycorelinux.net/15.x/x86_64/tcz/info.lst.gz"],
                    check=False,
                )
                self.load_repo_index()
                GLib.idle_add(self.render_grid)
                GLib.idle_add(self.update_dl_stats, f"Индекс: {len(self.repo_pkgs)} пакетов", "ГОТОВО", 0.0, 0, 0, 1.0, None)
            finally:
                self.refresh_busy = False

        threading.Thread(target=worker, daemon=True).start()

    def load_repo_index(self):
        if INFO_LST_GZ.exists():
            try:
                raw = gzip.open(INFO_LST_GZ, "rb").read().decode("utf-8", errors="ignore")
                self.repo_pkgs = sorted(set(l.strip() for l in raw.splitlines() if l.strip().endswith(".tcz")))
            except Exception:
                self.repo_pkgs = []

    def render_grid(self):
        for child in self.grid_wrap.get_children():
            child.destroy()

        q = self.search.get_text().strip().lower()
        flow = Gtk.FlowBox()
        flow.set_valign(Gtk.Align.START)
        flow.set_selection_mode(Gtk.SelectionMode.NONE)
        flow.set_max_children_per_line(3)
        flow.set_min_children_per_line(2)
        flow.set_column_spacing(12)
        flow.set_row_spacing(12)
        self.grid_wrap.pack_start(flow, False, False, 0)

        if self.active_cat == "Все 3300+":
            if not self.repo_pkgs:
                lbl = Gtk.Label(label="Индекс пуст. Нажми «Обновить» при подключённом интернете.")
                lbl.get_style_context().add_class("app-desc")
                self.grid_wrap.pack_start(lbl, False, False, 8)
            else:
                hits = [p for p in self.repo_pkgs if not q or q in p.lower()][:60]
                for pkg in hits:
                    name = pkg[:-4]
                    flow.add(self.make_card(
                        name, name, "Репозиторий", "Пакет TinyCore 15.x x86_64",
                        "tcz", pkg, "", name[:2].upper(), "badge-sky"
                    ))
        else:
            for item in FEATURED:
                app_id, name, cat, desc, kind, src, lcmd, btxt, bcls = item
                if self.active_cat != "Все" and cat != self.active_cat:
                    continue
                if q and q not in name.lower() and q not in desc.lower() and q not in cat.lower():
                    continue
                flow.add(self.make_card(app_id, name, cat, desc, kind, src, lcmd, btxt, bcls))

        self.grid_wrap.show_all()

    def make_card(self, app_id, name, cat, desc, kind, src, lcmd, btxt, bcls):
        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        card.set_size_request(210, 128)
        card.get_style_context().add_class("card")

        top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        badge = Gtk.Label(label=btxt)
        badge.set_size_request(42, 42)
        bctx = badge.get_style_context()
        bctx.add_class("badge")
        bctx.add_class(bcls)
        top.pack_start(badge, False, False, 0)

        meta = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
        nl = Gtk.Label(label=name)
        nl.set_xalign(0)
        nl.get_style_context().add_class("app-name")
        cl = Gtk.Label(label=cat)
        cl.set_xalign(0)
        cl.get_style_context().add_class("app-tag")
        meta.pack_start(nl, False, False, 0)
        meta.pack_start(cl, False, False, 0)
        top.pack_start(meta, True, True, 0)
        card.pack_start(top, False, False, 0)

        dl = Gtk.Label(label=desc)
        dl.set_xalign(0)
        dl.set_line_wrap(True)
        dl.set_max_width_chars(28)
        dl.get_style_context().add_class("app-desc")
        card.pack_start(dl, True, True, 0)

        if is_installed(kind, src, app_id):
            btn = Gtk.Button(label="Открыть" if lcmd else "Установлено")
            btn.get_style_context().add_class("open-btn")
            if lcmd:
                btn.connect("clicked", self.on_open, name, lcmd)
            else:
                btn.set_sensitive(False)
        else:
            btn = Gtk.Button(label="Установить")
            btn.get_style_context().add_class("install-btn")
            btn.connect("clicked", self.on_install, app_id, name, kind, src, lcmd)

        card.pack_end(btn, False, False, 0)
        return card

    def on_open(self, _btn, name: str, lcmd: str):
        self.update_dl_stats(title=f"Запущено: {name}", stage="ЗАПУСК")
        subprocess.Popen(
            lcmd,
            shell=True,
            start_new_session=True,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            close_fds=True,
        )

    def on_install(self, _btn, app_id, name, kind, src, lcmd):
        if self.busy:
            self.update_dl_stats(stage="ОЖИДАНИЕ ОЧЕРЕДИ")
            return
        self.busy = True
        self.cancel_req = False
        self.peak_bps = 0.0
        self.graph.reset()
        self.cancel_btn.set_sensitive(True)

        def worker():
            try:
                if app_id == "vscode":
                    APPS_DIR.mkdir(parents=True, exist_ok=True)
                    free_mb = shutil.disk_usage(APPS_DIR).free // (1024 * 1024)
                    if free_mb < 600:
                        GLib.idle_add(self.update_dl_stats, f"Мало места: {free_mb} MB (нужно 600 MB)", "НЕХВАТКА RAM/ДИСКА", 0.0, 0, 0, 0.0, None)
                        return
                    GLib.idle_add(self.update_dl_stats, name, "ПОДКЛЮЧЕНИЕ...", 0.0, 0, 0, 0.02, None)
                    total = probe_content_length(src)
                    tgz = Path("/tmp/vscode-linux-x64.tar.gz")
                    tgz.unlink(missing_ok=True)
                    proc = subprocess.Popen(["wget", "-q", "-O", str(tgz), src])
                    self.active_proc = proc
                    prev_sz = 0
                    prev_t = time.time()
                    spd = 0.0
                    while proc.poll() is None:
                        time.sleep(0.5)
                        now = time.time()
                        sz = tgz.stat().st_size if tgz.exists() else 0
                        dt = max(0.1, now - prev_t)
                        raw_spd = max(0.0, (sz - prev_sz) / dt)
                        spd = raw_spd if prev_sz == 0 else (spd * 0.4 + raw_spd * 0.6)
                        if total > 0:
                            frac = min(0.99, sz / total)
                            eta = ((total - sz) / spd) if spd > 1000 else None
                        else:
                            frac = min(0.85, sz / (110 * 1024 * 1024))
                            eta = None
                        GLib.idle_add(self.update_dl_stats, name, "СКАЧИВАНИЕ", spd, sz, total, frac, eta)
                        prev_sz, prev_t = sz, now

                    if self.cancel_req:
                        tgz.unlink(missing_ok=True)
                        GLib.idle_add(self.update_dl_stats, name, "ОТМЕНЕНО", 0.0, 0, total, 0.0, None)
                        return
                    if proc.returncode != 0 or not tgz.exists() or tgz.stat().st_size < 1_000_000:
                        GLib.idle_add(self.update_dl_stats, name, "ОШИБКА СЕТИ", 0.0, 0, total, 0.0, None)
                        return
                    sz = tgz.stat().st_size
                    GLib.idle_add(self.update_dl_stats, name, "РАСПАКОВКА", 0.0, sz, sz, 0.92, None)
                    subprocess.run(["sudo", "mkdir", "-p", "/opt/krabapps"], check=False)
                    subprocess.run(["sudo", "tar", "-xzf", str(tgz), "-C", "/opt/krabapps"], check=True)
                    tgz.unlink(missing_ok=True)
                    wrapper = "#!/bin/sh\nexec /opt/krabapps/VSCode-linux-x64/bin/code --no-sandbox --disable-gpu-sandbox \"$@\"\n"
                    Path("/tmp/krab_code").write_text(wrapper, encoding="utf-8")
                    subprocess.run(["sudo", "cp", "/tmp/krab_code", "/usr/local/bin/code"], check=True)
                    subprocess.run(["sudo", "chmod", "755", "/usr/local/bin/code"], check=True)
                    create_desktop_shortcut("VS Code", "/usr/local/bin/code", "text-editor")
                    GLib.idle_add(self.update_dl_stats, name, "УСТАНОВЛЕНО", 0.0, sz, sz, 1.0, 0)
                else:
                    # Measure live tcedir/optional growth without PIPE deadlock
                    tcedir = Path("/etc/sysconfig/tcedir")
                    opt_dir = (tcedir.resolve() / "optional") if tcedir.exists() else Path("/tmp/tce/optional")
                    opt_dir.mkdir(parents=True, exist_ok=True)

                    def opt_size() -> int:
                        total_b = 0
                        try:
                            with os.scandir(opt_dir) as it:
                                for entry in it:
                                    if entry.name.endswith(".tcz") and entry.is_file():
                                        total_b += entry.stat().st_size
                        except OSError:
                            pass
                        return total_b

                    base_sz = opt_size()
                    prev_sz = base_sz
                    prev_t = time.time()
                    GLib.idle_add(self.update_dl_stats, name, "СКАЧИВАНИЕ TCZ", 0.0, 0, 0, 0.1, None)
                    with open("/tmp/krabstore_tce.log", "w", encoding="utf-8") as logf:
                        proc = subprocess.Popen(["tce-load", "-wi", src], stdout=logf, stderr=logf)
                        self.active_proc = proc
                        while proc.poll() is None:
                            time.sleep(0.6)
                            now = time.time()
                            cur = opt_size()
                            dt = max(0.1, now - prev_t)
                            spd = max(0.0, (cur - prev_sz) / dt)
                            dl_bytes = max(0, cur - base_sz)
                            frac = min(0.9, 0.1 + dl_bytes / (25 * 1024 * 1024))
                            GLib.idle_add(self.update_dl_stats, name, "СКАЧИВАНИЕ / УСТАНОВКА", spd, dl_bytes, 0, frac, None)
                            prev_sz, prev_t = cur, now
                    dl_bytes = max(0, opt_size() - base_sz)
                    if self.cancel_req:
                        GLib.idle_add(self.update_dl_stats, name, "ОТМЕНЕНО", 0.0, dl_bytes, 0, 0.0, None)
                    elif proc.returncode == 0 or is_installed(kind, src, app_id):
                        if lcmd and "aterm" not in lcmd:
                            create_desktop_shortcut(name, lcmd)
                        GLib.idle_add(self.update_dl_stats, name, "УСТАНОВЛЕНО", 0.0, dl_bytes, dl_bytes, 1.0, 0)
                    else:
                        GLib.idle_add(self.update_dl_stats, name, "ОШИБКА", 0.0, dl_bytes, 0, 0.0, None)
            except Exception as e:
                GLib.idle_add(self.update_dl_stats, f"Ошибка: {e}", "ОШИБКА", 0.0, 0, 0, 0.0, None)
            finally:
                self.active_proc = None
                self.busy = False
                GLib.idle_add(self.cancel_btn.set_sensitive, False)
                GLib.idle_add(self.render_grid)

        threading.Thread(target=worker, daemon=True).start()


def main():
    lock_fd = open("/tmp/krabstore.lock", "w")
    try:
        fcntl.flock(lock_fd.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        return
    win = KrabStore()
    win.show_all()
    Gtk.main()


if __name__ == "__main__":
    main()
