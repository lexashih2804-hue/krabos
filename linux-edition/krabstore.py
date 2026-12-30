#!/usr/bin/env python3
"""KrabStore — modern dark-glass GTK3 App Store for KrabOS Aurora Linux Desktop.

Installs featured apps (VS Code, VLC, GIMP, Geany, Chromium, Brave, LibreOffice,
Inkscape, Audacity, Git, Node.js, FileZilla, Transmission, htop) and searches
3,300+ TinyCore 15.x x86_64 packages via tce-load.
"""

import gzip
import os
import shutil
import subprocess
import threading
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
    background: transparent;
    color: #CBD5E1;
    border: 1px solid transparent;
    border-radius: 10px;
    padding: 9px 12px;
    font-size: 12px;
}
.cat-btn:hover {
    background-color: #131E35;
    color: #FFFFFF;
}
.cat-btn-active {
    background-color: #0E2942;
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
    color: #FFFFFF;
    border: 1px solid #38BDF8;
    border-radius: 9px;
    padding: 6px 14px;
    font-size: 11px;
    font-weight: bold;
}
button.install-btn:hover {
    background-color: #0EA5E9;
}
button.open-btn {
    background-color: #0F2F2E;
    color: #2DD4BF;
    border: 1px solid #14B8A6;
    border-radius: 9px;
    padding: 6px 14px;
    font-size: 11px;
    font-weight: bold;
}
button.open-btn:hover {
    background-color: #115E59;
    color: #FFFFFF;
}
.status-bar {
    background-color: #0B1120;
    border-top: 1px solid #1E293B;
    padding: 8px 16px;
}
.status-label {
    color: #94A3B8;
    font-size: 11px;
}
progressbar trough {
    background-color: #1E293B;
    border-radius: 4px;
    min-height: 6px;
}
progressbar progress {
    background-color: #22D3EE;
    border-radius: 4px;
    min-height: 6px;
}
"""

# Featured catalog: (id, name, category, desc, kind, source, launch_cmd, badge_text, badge_bg)
FEATURED = [
    ("vscode", "VS Code", "Разработка", "Редактор кода от Microsoft (офиц. Linux x64)", "tar_gz",
     "https://code.visualstudio.com/sha/download?build=stable&os=linux-x64",
     "/usr/local/bin/code", "VS", "#38BDF8"),
    ("firefox", "Firefox ESR", "Браузеры", "Быстрый браузер с тёмной темой Aurora", "tcz",
     "firefox-ESR.tcz", "firefox", "FF", "#FB923C"),
    ("chromium", "Chromium", "Браузеры", "Браузер с открытым кодом на базе Chrome", "tcz",
     "chromium-browser.tcz", "chromium", "CR", "#60A5FA"),
    ("brave", "Brave Browser", "Браузеры", "Приватный браузер с блокировкой рекламы", "tcz",
     "brave-browser.tcz", "brave-browser", "BR", "#F97316"),
    ("geany", "Geany IDE", "Разработка", "Лёгкая и быстрая среда разработки (C/Python/Web)", "tcz",
     "geany.tcz", "geany", "GE", "#FACC15"),
    ("git", "Git", "Разработка", "Система контроля версий для проектов", "tcz",
     "git.tcz", "aterm -bg '#0B1120' -fg '#E2E8F0' -e sh -c 'git --version; exec sh'", "GT", "#F87171"),
    ("node", "Node.js", "Разработка", "Среда выполнения JavaScript и npm", "tcz",
     "node.tcz", "aterm -bg '#0B1120' -fg '#E2E8F0' -e sh -c 'node -v; exec sh'", "JS", "#4ADE80"),
    ("vlc", "VLC Player", "Медиа", "Видео- и аудиоплеер для всех форматов", "tcz",
     "vlc.tcz", "vlc", "VL", "#FB923C"),
    ("gimp", "GIMP", "Медиа", "Мощный графический редактор изображений", "tcz",
     "gimp.tcz", "gimp", "GM", "#A78BFA"),
    ("inkscape", "Inkscape", "Медиа", "Векторный графический редактор SVG", "tcz",
     "inkscape.tcz", "inkscape", "IK", "#E2E8F0"),
    ("audacity", "Audacity", "Медиа", "Запись и монтаж звука", "tcz",
     "audacity.tcz", "audacity", "AU", "#38BDF8"),
    ("libreoffice", "LibreOffice", "Офис", "Документы, таблицы и презентации", "tcz",
     "libreoffice.tcz", "libreoffice", "LO", "#2DD4BF"),
    ("filezilla", "FileZilla", "Офис", "FTP / SFTP клиент для серверов", "tcz",
     "filezilla.tcz", "filezilla", "FZ", "#F87171"),
    ("transmission", "Transmission", "Офис", "Лёгкий торрент-клиент", "tcz",
     "transmission.tcz", "transmission-gtk", "TR", "#FB7185"),
    ("pcmanfm", "PCManFM", "Утилиты", "Быстрый файловый менеджер", "tcz",
     "pcmanfm.tcz", "pcmanfm", "FM", "#22D3EE"),
    ("galculator", "Calculator", "Утилиты", "Инженерный калькулятор", "tcz",
     "galculator.tcz", "galculator", "CA", "#818CF8"),
    ("htop", "htop", "Утилиты", "Монитор процессов, CPU и памяти", "tcz",
     "htop.tcz", "aterm -bg '#0B1120' -fg '#E2E8F0' -e htop", "HT", "#34D399"),
]

CATEGORIES = ["Все", "Разработка", "Браузеры", "Медиа", "Офис", "Утилиты", "Все 3300+"]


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


class KrabStore(Gtk.Window):
    def __init__(self):
        super().__init__(title="KrabStore — Магазин приложений KrabOS")
        self.set_default_size(940, 610)
        self.set_position(Gtk.WindowPosition.CENTER)

        self.active_cat = "Все"
        self.busy = False
        self.repo_pkgs: list[str] = []
        self.cat_buttons: dict[str, Gtk.Button] = {}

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

        t2 = Gtk.Label(label="KrabOS Aurora • Linux x64")
        t2.set_xalign(0)
        t2.get_style_context().add_class("brand-sub")
        sb.pack_start(t2, False, False, 10)

        for cat in CATEGORIES:
            btn = Gtk.Button(label=cat)
            btn.get_style_context().add_class("cat-btn")
            btn.set_alignment(0.0, 0.5)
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
        self.search.connect("changed", lambda _e: self.render_grid())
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

        # Status bar
        status = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        status.get_style_context().add_class("status-bar")
        main.pack_start(status, False, False, 0)

        self.status_lbl = Gtk.Label(label="Готово. Нажми «Установить» на любом приложении.")
        self.status_lbl.set_xalign(0)
        self.status_lbl.get_style_context().add_class("status-label")
        status.pack_start(self.status_lbl, True, True, 0)

        self.pbar = Gtk.ProgressBar()
        self.pbar.set_size_request(160, -1)
        self.pbar.set_fraction(0.0)
        status.pack_end(self.pbar, False, False, 0)

        self.load_repo_index()
        self.render_grid()
        self.connect("destroy", Gtk.main_quit)

    def highlight_cat(self):
        for cat, btn in self.cat_buttons.items():
            ctx = btn.get_style_context()
            if cat == self.active_cat:
                ctx.add_class("cat-btn-active")
            else:
                ctx.remove_class("cat-btn-active")

    def on_category(self, _btn, cat: str):
        self.active_cat = cat
        self.highlight_cat()
        self.render_grid()

    def on_refresh(self, _btn):
        def worker():
            GLib.idle_add(self.set_status, "Обновляю индекс репозитория...", 0.3)
            subprocess.run(
                ["wget", "-q", "-T", "10", "-O", str(INFO_LST_GZ),
                 "http://repo.tinycorelinux.net/15.x/x86_64/tcz/info.lst.gz"],
                check=False,
            )
            self.load_repo_index()
            GLib.idle_add(self.render_grid)
            GLib.idle_add(self.set_status, f"Индекс обновлён: {len(self.repo_pkgs)} пакетов.", 0.0)

        threading.Thread(target=worker, daemon=True).start()

    def load_repo_index(self):
        if INFO_LST_GZ.exists():
            try:
                raw = gzip.open(INFO_LST_GZ, "rb").read().decode("utf-8", errors="ignore")
                pkgs = [l.strip() for l in raw.splitlines() if l.strip().endswith(".tcz")]
                self.repo_pkgs = sorted(set(pkgs))
            except Exception:
                self.repo_pkgs = []

    def set_status(self, text: str, frac: float):
        self.status_lbl.set_text(text)
        self.pbar.set_fraction(frac)

    def render_grid(self):
        for child in self.grid_wrap.get_children():
            self.grid_wrap.remove(child)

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
                        "tcz", pkg, "", name[:2].upper(), "#38BDF8"
                    ))
        else:
            for item in FEATURED:
                app_id, name, cat, desc, kind, src, lcmd, btxt, bbg = item
                if self.active_cat != "Все" and cat != self.active_cat:
                    continue
                if q and q not in name.lower() and q not in desc.lower() and q not in cat.lower():
                    continue
                flow.add(self.make_card(app_id, name, cat, desc, kind, src, lcmd, btxt, bbg))

        self.grid_wrap.show_all()

    def make_card(self, app_id, name, cat, desc, kind, src, lcmd, btxt, bbg):
        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        card.set_size_request(210, 128)
        card.get_style_context().add_class("card")

        top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        badge = Gtk.Label(label=btxt)
        badge.set_size_request(42, 42)
        badge.get_style_context().add_class("badge")
        bprov = Gtk.CssProvider()
        bprov.load_from_data(f"label {{ background-color: {bbg}; }}".encode())
        badge.get_style_context().add_provider(bprov, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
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

        installed = is_installed(kind, src, app_id)
        if installed:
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
        self.set_status(f"Запускаю {name}...", 0.0)
        subprocess.Popen(["sh", "-c", f"{lcmd} >/dev/null 2>&1 &"])

    def on_install(self, _btn, app_id, name, kind, src, lcmd):
        if self.busy:
            self.set_status("Подожди завершения текущей установки...", 0.5)
            return
        self.busy = True

        def pulse():
            if not self.busy:
                return False
            self.pbar.pulse()
            return True

        GLib.timeout_add(120, pulse)

        def worker():
            try:
                if app_id == "vscode":
                    GLib.idle_add(self.set_status, "Скачиваю VS Code (официальный Linux x64)...", 0.2)
                    APPS_DIR.mkdir(parents=True, exist_ok=True)
                    tgz = Path("/tmp/vscode-linux-x64.tar.gz")
                    r = subprocess.run(
                        ["wget", "-q", "-O", str(tgz), src],
                        capture_output=True, text=True
                    )
                    if r.returncode != 0 or not tgz.exists() or tgz.stat().st_size < 1_000_000:
                        GLib.idle_add(self.set_status, "Ошибка загрузки VS Code (проверь интернет).", 0.0)
                        return
                    GLib.idle_add(self.set_status, "Распаковываю VS Code в /opt/krabapps...", 0.65)
                    subprocess.run(["sudo", "mkdir", "-p", "/opt/krabapps"], check=False)
                    subprocess.run(["sudo", "tar", "-xzf", str(tgz), "-C", "/opt/krabapps"], check=True)
                    tgz.unlink(missing_ok=True)
                    wrapper = "#!/bin/sh\nexec /opt/krabapps/VSCode-linux-x64/bin/code --no-sandbox --disable-gpu-sandbox \"$@\"\n"
                    Path("/tmp/krab_code").write_text(wrapper, encoding="utf-8")
                    subprocess.run(["sudo", "cp", "/tmp/krab_code", "/usr/local/bin/code"], check=True)
                    subprocess.run(["sudo", "chmod", "755", "/usr/local/bin/code"], check=True)
                    create_desktop_shortcut("VS Code", "/usr/local/bin/code", "text-editor")
                    GLib.idle_add(self.set_status, "VS Code установлен! Нажми «Открыть».", 1.0)
                else:
                    GLib.idle_add(self.set_status, f"Устанавливаю {name} ({src})...", 0.35)
                    r = subprocess.run(
                        ["tce-load", "-wi", src],
                        capture_output=True, text=True
                    )
                    if r.returncode == 0 or is_installed(kind, src, app_id):
                        if lcmd and "aterm" not in lcmd:
                            create_desktop_shortcut(name, lcmd)
                        GLib.idle_add(self.set_status, f"{name} успешно установлен!", 1.0)
                    else:
                        msg = (r.stderr or r.stdout or "ошибка tce-load").strip().splitlines()[-1]
                        GLib.idle_add(self.set_status, f"Ошибка {name}: {msg[:70]}", 0.0)
            except Exception as e:
                GLib.idle_add(self.set_status, f"Ошибка: {e}", 0.0)
            finally:
                self.busy = False
                GLib.idle_add(self.render_grid)

        threading.Thread(target=worker, daemon=True).start()


def main():
    win = KrabStore()
    win.show_all()
    Gtk.main()


if __name__ == "__main__":
    main()
