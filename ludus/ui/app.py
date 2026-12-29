"""Ludus desktop UI: dark theme, serial task queue, auto backup and tray support."""
from __future__ import annotations

import ctypes
import os
import queue
import threading
from collections import deque
from pathlib import Path
import tkinter as tk
from tkinter import messagebox, ttk
from .theme import THEME, apply_style, draw_logo
from .icons import world_icon
from ..application.app_service import AppService
from ..domain import CloudWorldInfo, WorldInfo

def _enable_dpi_awareness() -> None:
    if os.name != "nt":
        return
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(2)  # Per-Monitor DPI Aware V2
    except Exception:
        try:
            ctypes.windll.user32.SetProcessDPIAware()
        except Exception:
            pass


_enable_dpi_awareness()


class App:
    def __init__(self, root: tk.Tk):
        self.root = root
        self.root.title("Ludus · 游戏存档库")
        self.root.geometry("1360x860")
        self.root.minsize(1160, 740)
        self.root.configure(bg=THEME["BG"])
        dpi = self.root.winfo_fpixels("1i")
        self.root.tk.call("tk", "scaling", dpi / 72.0)
        apply_style(root)

        self.svc = AppService()
        self.cfg = self.svc.get_config()
        self.state = self.svc.get_state()
        self.worlds: list[WorldInfo] = []
        self._worlds_by_key: dict[str, WorldInfo] = {}
        self.selected: WorldInfo | None = None
        self.detail_image: tk.PhotoImage | None = None
        self._icon_cache: dict[tuple, tk.PhotoImage] = {}
        self.hist_rows: list[dict] = []
        self.cloud_worlds: list[CloudWorldInfo] = []
        self.selected_cloud: CloudWorldInfo | None = None
        self.cloud_loaded = False
        self._cloud_loading = False
        self.q: queue.Queue = queue.Queue()
        self._pending: deque = deque()
        self._poll_job = None
        self.busy = False
        self._running_label: str | None = None
        self._closing = False
        self._game_probe_running = False
        self._game_tick_job = None
        self._deleting_keys: set[str] = set()
        self.view = "overview"
        self._cards: dict[str, dict] = {}
        self._card_cols = 0
        self._max_cols = 0
        self._empty_label = None
        self._card_selected_key = None
        self._table_rows = None
        self._auto_job = None
        self._tray = None
        self._tray_poll_job = None
        self._in_tray = False

        self._build_topbar()
        self._build_views()
        self._build_statusbar()
        self._ensure_view("overview")
        self.reload_worlds()
        self._update_nav_styles()
        self.root.protocol("WM_DELETE_WINDOW", self._on_close)
        self.root.after(60, self._probe_game_status)
        self._game_tick_job = self.root.after(8000, self._game_tick)
        self._schedule_auto_backup(announce=self._auto_config()[0])

    # ---------- top bar ----------
    def _build_topbar(self) -> None:
        bar = tk.Frame(self.root, bg=THEME["PANEL"], height=66)
        bar.pack(fill="x")
        bar.pack_propagate(False)
        logo = tk.Canvas(bar, width=48, height=48, bg=THEME["PANEL"], highlightthickness=0)
        logo.pack(side="left", padx=(22, 8))
        draw_logo(logo, 24, 23, 16)
        tk.Label(bar, text="Ludus", bg=THEME["PANEL"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 15)).pack(side="left")

        nav = tk.Frame(bar, bg=THEME["PANEL"])
        nav.pack(side="left", padx=(36, 0))
        self.nav_buttons = {}
        for key, label in [("overview", "存档库"), ("worlds", "本地存档"), ("cloud", "云端存档"), ("history", "历史快照"), ("settings", "设置")]:
            btn = tk.Button(nav, text=label, bg=THEME["PANEL"], fg=THEME["MUTED"], activebackground=THEME["PANEL"],
                            activeforeground=THEME["TEXT"], relief="flat", font=("Segoe UI", 11), padx=14, pady=6,
                            command=lambda k=key: self._nav(k))
            btn.pack(side="left", padx=4)
            self.nav_buttons[key] = btn

        self.repo_chip = tk.Label(bar, text="", bg=THEME["CARD"], fg=THEME["ACCENT"], font=("Segoe UI", 10), padx=12, pady=6)
        self.repo_chip.pack(side="right", padx=20)
        if os.name == "nt":
            self.tray_btn = ttk.Button(bar, text="隐藏到托盘", command=self._hide_to_tray)
            self.tray_btn.pack(side="right", padx=(8, 0))
        self._update_repo_chip()

    def _update_repo_chip(self) -> None:
        repo = self.cfg.get("repo") or "未配置仓库"
        self.repo_chip.configure(text="GitHub · " + repo)

    def _update_nav_styles(self) -> None:
        for key, btn in self.nav_buttons.items():
            active = key == self.view
            btn.configure(fg=THEME["ACCENT"] if active else THEME["MUTED"], font=("Segoe UI Semibold", 11) if active else ("Segoe UI", 11))

    def _ensure_view(self, name: str) -> tk.Frame:
        frame = self.views.get(name)
        if frame is None:
            frame = tk.Frame(self.view_container, bg=THEME["BG"])
            frame.place(in_=self.view_container, x=0, y=0, relwidth=1, relheight=1)
            self.views[name] = frame
            getattr(self, "_build_" + name)(frame)
            if name == "worlds" and self.busy:
                self.table_backup_btn.configure(state="disabled")
        return frame

    def _nav(self, name: str) -> None:
        if name == self.view and name in self.views:
            return
        self.view = name
        self._update_nav_styles()
        frame = self._ensure_view(name)
        frame.tkraise()
        if name == "overview":
            pass
        elif name == "worlds":
            self._render_table()
        elif name == "cloud":
            self._ensure_cloud_content()
        elif name == "history":
            self._refresh_history_selector()
        elif name == "settings":
            self._load_settings_form()

    def _on_close(self) -> None:
        if os.name == "nt" and self.cfg.get("close_to_tray", True):
            self._hide_to_tray()
        else:
            self._really_quit()

    def _really_quit(self) -> None:
        if self._closing:
            return
        self._closing = True
        for attr in ("_poll_job", "_game_tick_job", "_auto_job", "_tray_poll_job"):
            job = getattr(self, attr, None)
            if job is not None:
                try:
                    self.root.after_cancel(job)
                except Exception:
                    pass
                setattr(self, attr, None)
        tray = self._tray
        self._tray = None
        if tray is not None:
            try:
                tray.remove()
            except Exception:
                pass
        try:
            self.root.destroy()
        except Exception:
            pass

    def _hide_to_tray(self) -> None:
        if self._closing:
            return
        if os.name != "nt":
            self.root.iconify()
            return
        try:
            if self._tray is None or not self._tray.available:
                from .tray import TrayIcon
                self._tray = TrayIcon()
            if not self._tray.available:
                raise RuntimeError(self._tray.error or "托盘不可用")
        except Exception as exc:
            self._tray = None
            self._log("托盘创建失败，已最小化到任务栏：" + str(exc))
            self.root.iconify()
            return
        self._in_tray = True
        if self._game_tick_job is not None:
            try:
                self.root.after_cancel(self._game_tick_job)
            except Exception:
                pass
            self._game_tick_job = None
        self.root.withdraw()
        self._log("已隐藏到托盘后台；自动备份会继续运行，右键托盘图标可退出。")
        self._schedule_tray_poll()

    def _show_from_tray(self) -> None:
        if self._closing:
            return
        self._cancel_tray_poll()
        self._in_tray = False
        tray = self._tray
        self._tray = None
        if tray is not None:
            try:
                tray.remove()
            except Exception:
                pass
        self.root.deiconify()
        self.root.state("normal")
        self.root.lift()
        try:
            self.root.focus_force()
        except Exception:
            pass
        self._probe_game_status()
        if self._game_tick_job is None:
            self._game_tick_job = self.root.after(8000, self._game_tick)

    def _cancel_tray_poll(self) -> None:
        job = self._tray_poll_job
        self._tray_poll_job = None
        if job is not None:
            try:
                self.root.after_cancel(job)
            except Exception:
                pass

    def _schedule_tray_poll(self, delay: int = 250) -> None:
        if self._closing or not self._in_tray or self._tray_poll_job is not None:
            return
        self._tray_poll_job = self.root.after(delay, self._poll_tray)

    def _poll_tray(self) -> None:
        self._tray_poll_job = None
        if self._closing or not self._in_tray:
            return
        action = self._tray.poll() if self._tray is not None else None
        if action == "show":
            self._show_from_tray()
            return
        if action == "quit":
            self._really_quit()
            return
        if action == "backup":
            self._auto_backup_tick(manual=True)
        self._schedule_tray_poll(250)

    # ---------- views ----------
    def _build_views(self) -> None:
        self.view_container = tk.Frame(self.root, bg=THEME["BG"])
        self.view_container.pack(fill="both", expand=True)
        self.views: dict[str, tk.Frame] = {}

    # ---------- overview ----------
    def _build_overview(self, parent: tk.Frame) -> None:
        head = tk.Frame(parent, bg=THEME["BG"])
        head.pack(fill="x", padx=24, pady=(20, 10))
        tk.Label(head, text="存档库", bg=THEME["BG"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 22)).pack(side="left")
        tk.Label(head, text="  游戏存档 · 自动备份 · Git 增量同步", bg=THEME["BG"], fg=THEME["MUTED"], font=("Segoe UI", 10)).pack(side="left", pady=(8, 0))
        ttk.Button(head, text="刷新", command=self.reload_worlds).pack(side="right", padx=6)
        self.backup_all_btn = ttk.Button(head, text="备份全部", style="Accent.TButton", command=self.backup_all)
        self.backup_all_btn.pack(side="right")

        body = tk.Frame(parent, bg=THEME["BG"])
        body.pack(fill="both", expand=True, padx=24, pady=(0, 12))

        left = tk.Frame(body, bg=THEME["PANEL"], width=780)
        left.pack(side="left", fill="both", expand=True, padx=(0, 14))
        left.pack_propagate(False)
        tk.Label(left, text="本地存档", bg=THEME["PANEL"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 12)).pack(anchor="w", padx=16, pady=(12, 6))
        self.cards_canvas = tk.Canvas(left, bg=THEME["PANEL"], highlightthickness=0)
        self.cards_canvas.pack(side="left", fill="both", expand=True, padx=(12, 0), pady=(0, 12))
        sb = ttk.Scrollbar(left, orient="vertical", command=self.cards_canvas.yview)
        sb.pack(side="right", fill="y", pady=(0, 12), padx=(0, 8))
        self.cards_canvas.configure(yscrollcommand=sb.set)
        self.cards_frame = tk.Frame(self.cards_canvas, bg=THEME["PANEL"])
        self._cards_win = self.cards_canvas.create_window((0, 0), window=self.cards_frame, anchor="nw")
        self.cards_frame.bind("<Configure>", lambda e: self.cards_canvas.configure(scrollregion=self.cards_canvas.bbox("all")))
        self.cards_canvas.bind("<Configure>", self._on_cards_resize)

        self.detail = tk.Frame(body, bg=THEME["PANEL"], width=360)
        self.detail.pack(side="right", fill="both", padx=(0, 0))
        self.detail.pack_propagate(False)
        self._build_detail(self.detail)

        logbar = tk.Frame(parent, bg=THEME["PANEL"], height=118)
        logbar.pack(fill="x", padx=24, pady=(0, 14))
        logbar.pack_propagate(False)
        top = tk.Frame(logbar, bg=THEME["PANEL"])
        top.pack(fill="x", padx=12, pady=(8, 2))
        tk.Label(top, text="同步日志", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI Semibold", 9)).pack(side="left")
        self.progress = ttk.Progressbar(top, mode="indeterminate", length=180)
        self.progress.pack_forget()
        self.log = tk.Text(logbar, bg=THEME["BG"], fg=THEME["MUTED"], relief="flat", height=4, font=("Consolas", 9), wrap="word", state="disabled")
        self.log.pack(fill="both", expand=True, padx=12, pady=(0, 8))

    def _build_detail(self, parent: tk.Frame) -> None:
        self.detail_icon = tk.Label(parent, bg=THEME["PANEL"])
        self.detail_icon.pack(pady=(6, 2))
        self.detail_name = tk.Label(parent, text="", bg=THEME["PANEL"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 15))
        self.detail_name.pack()
        self.detail_badge = tk.Label(parent, text="", bg=THEME["CARD"], fg=THEME["ACCENT"], font=("Segoe UI", 9), padx=8, pady=3)
        self.detail_badge.pack(pady=(2, 6))
        self.detail_meta = tk.Label(parent, text="", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9), justify="left", wraplength=320)
        self.detail_meta.pack(anchor="w", padx=18)
        self.detail_status = tk.Label(parent, text="", bg=THEME["PANEL"], fg=THEME["WARN"], font=("Segoe UI Semibold", 10), justify="left", wraplength=320)
        self.detail_status.pack(anchor="w", padx=18, pady=(4, 0))
        btns = tk.Frame(parent, bg=THEME["PANEL"])
        btns.pack(fill="x", padx=18, pady=(6, 0))
        self.backup_sel_btn = ttk.Button(btns, text="立即备份", style="Accent.TButton", command=self.backup_selected)
        self.backup_sel_btn.pack(fill="x", pady=2)
        ttk.Button(btns, text="查看历史 / 恢复", command=lambda: self._nav("history")).pack(fill="x", pady=2)
        ttk.Button(btns, text="打开本地文件夹", command=self.open_selected_folder).pack(fill="x", pady=2)
        self.delete_cloud_btn = ttk.Button(btns, text="删除云端存档", style="Danger.TButton", command=self.delete_selected_cloud)
        self.delete_cloud_btn.pack(fill="x", pady=2)

    def _status_for(self, key: str) -> tuple[str, str]:
        info = self.state.get("worlds", {}).get(key)
        if info:
            return "已同步  " + str(info.get("last_commit", ""))[:8], THEME["ACCENT"]
        return "未备份", THEME["WARN"]

    def _get_world_icon(self, world: WorldInfo, size: int = 64) -> tk.PhotoImage:
        icon_file = world.source / "icon.png"
        if icon_file.is_file():
            try:
                stamp = icon_file.stat().st_mtime_ns
            except OSError:
                stamp = 0
            key = (world.key, size, stamp)
        else:
            key = ("__fallback__", size, 0)
        img = self._icon_cache.get(key)
        if img is None:
            img = world_icon(self.root, world, size)
            self._icon_cache[key] = img
            if key[0] != "__fallback__":
                stale = [k for k in self._icon_cache if k[0] == world.key and k[1] == size and k != key]
                for k in stale:
                    self._icon_cache.pop(k, None)
        return img

    def _on_cards_resize(self, event) -> None:
        """Reflow existing cards only when the column count really changes."""
        self.cards_canvas.itemconfigure(self._cards_win, width=event.width)
        cols = max(2, int(event.width / 340))
        if cols != self._card_cols:
            self._layout_cards(cols)

    def _layout_cards(self, cols: int) -> None:
        self._card_cols = cols
        max_cols = max(self._max_cols, cols, 1)
        for c in range(max_cols):
            self.cards_frame.columnconfigure(c, weight=1 if c < cols else 0)
        self._max_cols = cols
        for idx, w in enumerate(self.worlds):
            slot = self._cards.get(w.key)
            if slot is not None:
                slot["card"].grid(row=idx // cols, column=idx % cols, sticky="ew", padx=8, pady=8)

    def _destroy_cards(self) -> None:
        for slot in self._cards.values():
            slot["card"].destroy()
        self._cards.clear()
        self._card_selected_key = None
        if self._empty_label is not None:
            self._empty_label.destroy()
            self._empty_label = None

    def _create_card(self, w: WorldInfo) -> dict:
        card = tk.Frame(self.cards_frame, bg=THEME["CARD"], cursor="hand2", padx=10, pady=8, highlightthickness=2, highlightbackground=THEME["CARD"], highlightcolor=THEME["CARD"])
        icon = tk.Label(card, bg=THEME["CARD"])
        icon.grid(row=0, column=0, rowspan=3, padx=(0, 12))
        name = tk.Label(card, text=w.name, bg=THEME["CARD"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 11), anchor="w")
        name.grid(row=0, column=1, sticky="w")
        meta = tk.Label(card, text="", bg=THEME["CARD"], fg=THEME["MUTED"], font=("Segoe UI", 9), anchor="w")
        meta.grid(row=1, column=1, sticky="w", pady=(2, 0))
        status = tk.Label(card, text="", bg=THEME["CARD"], fg=THEME["WARN"], font=("Segoe UI", 9), anchor="w")
        status.grid(row=2, column=1, sticky="w", pady=(4, 0))
        for widget in (card, icon, name, meta, status):
            widget.bind("<Button-1>", lambda e, ww=w: self._select_world(ww))
        return {"card": card, "icon": icon, "name": name, "meta": meta, "status": status}

    def _update_card_data(self, w: WorldInfo) -> None:
        slot = self._cards.get(w.key)
        if slot is None:
            return
        slot["icon"].configure(image=self._get_world_icon(w, 64))
        slot["name"].configure(text=w.name)
        count, _size = self.svc.world_stats(w)
        slot["meta"].configure(text=w.instance + "  ·  " + str(count) + " 文件")
        st, col = self._status_for(w.key)
        slot["status"].configure(text=st, fg=col)

    def _apply_card_selection(self) -> None:
        sel_key = self.selected.key if self.selected else None
        if sel_key == self._card_selected_key:
            return
        for key in (self._card_selected_key, sel_key):
            slot = self._cards.get(key) if key else None
            if slot is not None:
                slot["card"].configure(highlightbackground=THEME["ACCENT"] if key == sel_key else THEME["CARD"])
        self._card_selected_key = sel_key

    def _sync_card_widgets(self) -> None:
        """Create cards only when world set changes; otherwise update labels in place."""
        keys = [w.key for w in self.worlds]
        if keys != list(self._cards.keys()):
            self._destroy_cards()
            if not keys:
                self._empty_label = tk.Label(self.cards_frame, text="未发现本地存档；如云端已有备份，请到顶部「云端存档」查看并恢复", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 11))
                self._empty_label.pack(padx=20, pady=40)
                return
            for w in self.worlds:
                self._cards[w.key] = self._create_card(w)
            cols = max(2, int(self.cards_canvas.winfo_width() / 340))
            self._layout_cards(cols)
        for w in self.worlds:
            self._update_card_data(w)
        self._apply_card_selection()

    def _select_world(self, w: WorldInfo) -> None:
        w = self._worlds_by_key.get(w.key, w)
        if self.selected is not None and self.selected.key == w.key:
            return
        self.selected = w
        self._update_detail()
        self._apply_card_selection()

    def _update_detail(self) -> None:
        w = self.selected
        if not w:
            self.detail_name.configure(text="未选择存档")
            self.detail_badge.configure(text="")
            self.detail_meta.configure(text="")
            self.detail_status.configure(text="")
            self.delete_cloud_btn.configure(state="disabled")
            return
        img = self._get_world_icon(w, 64)
        self.detail_image = img
        self.detail_icon.configure(image=img)
        self.detail_name.configure(text=w.name)
        self.detail_badge.configure(text=w.instance)
        count, size = self.svc.world_stats(w)
        self.detail_meta.configure(text=f"大小：{size:.1f} MB / {count} 个文件\n本地路径：\n{w.source}")
        st, col = self._status_for(w.key)
        extra = ""
        info = self.state.get("worlds", {}).get(w.key)
        if info:
            extra = "\n最近备份：" + str(info.get("last_backup_at", ""))[:16].replace("T", " ")
        self.detail_status.configure(text=st + extra, fg=col)
        self.delete_cloud_btn.configure(state="normal" if info else "disabled")

    # ---------- worlds table ----------
    def _build_worlds(self, parent: tk.Frame) -> None:
        head = tk.Frame(parent, bg=THEME["BG"])
        head.pack(fill="x", padx=24, pady=(20, 10))
        tk.Label(head, text="存档列表", bg=THEME["BG"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 22)).pack(side="left")
        ttk.Button(head, text="刷新", command=self.reload_worlds).pack(side="right", padx=6)
        self.table_backup_btn = ttk.Button(head, text="备份选中", style="Accent.TButton", command=self.backup_table_selected)
        self.table_backup_btn.pack(side="right")
        ttk.Button(head, text="全选", command=lambda: self.table.selection_set(self.table.get_children())).pack(side="right", padx=6)

        wrap = tk.Frame(parent, bg=THEME["PANEL"])
        wrap.pack(fill="both", expand=True, padx=24, pady=(0, 18))
        cols = ("name", "instance", "size", "files", "status", "path")
        self.table = ttk.Treeview(wrap, columns=cols, show="headings", selectmode="extended")
        for c, title, width in [("name", "存档", 180), ("instance", "实例 / 版本", 170), ("size", "大小", 90), ("files", "文件", 70), ("status", "状态", 130), ("path", "本地路径", 460)]:
            self.table.heading(c, text=title)
            self.table.column(c, width=width, anchor="w")
        self.table.pack(side="left", fill="both", expand=True, padx=(10, 0), pady=10)
        sb = ttk.Scrollbar(wrap, orient="vertical", command=self.table.yview)
        self.table.configure(yscrollcommand=sb.set)
        sb.pack(side="right", fill="y", padx=(0, 10), pady=10)
        self.table.bind("<<TreeviewSelect>>", self._on_table_select)

    def _render_table(self) -> None:
        rows = []
        for w in self.worlds:
            count, size = self.svc.world_stats(w)
            st, _ = self._status_for(w.key)
            rows.append((w.key, (w.name, w.instance, f"{size:.1f} MB", count, st, str(w.source))))
        if rows == self._table_rows:
            desired = (self.selected.key,) if self.selected and any(w.key == self.selected.key for w in self.worlds) else ()
            if tuple(self.table.selection()) != desired:
                if desired:
                    self.table.selection_set(desired[0])
                else:
                    self.table.selection_remove(*self.table.selection())
            return
        self._table_rows = rows
        for item in self.table.get_children():
            self.table.delete(item)
        for key, values in rows:
            self.table.insert("", "end", iid=key, values=values)
            if self.selected and self.selected.key == key:
                self.table.selection_add(key)

    def _on_table_select(self, event=None) -> None:
        sel = self.table.selection()
        if len(sel) == 1:
            match = [w for w in self.worlds if w.key == sel[0]]
            if match:
                self.selected = match[0]
                self._update_detail()
                self._apply_card_selection()

    # ---------- history ----------
    def _build_history(self, parent: tk.Frame) -> None:
        head = tk.Frame(parent, bg=THEME["BG"])
        head.pack(fill="x", padx=24, pady=(20, 10))
        tk.Label(head, text="历史快照", bg=THEME["BG"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 22)).pack(side="left")
        self.hist_world = ttk.Combobox(head, state="readonly", width=40)
        self.hist_world.pack(side="right", padx=8)
        self.hist_world.bind("<<ComboboxSelected>>", lambda e: self._load_history())

        wrap = tk.Frame(parent, bg=THEME["PANEL"])
        wrap.pack(fill="both", expand=True, padx=24, pady=(0, 18))
        self.hist_list = tk.Listbox(wrap, bg=THEME["CARD"], fg=THEME["TEXT"], selectbackground=THEME["CARD_SEL"],
                                    selectforeground=THEME["TEXT"], relief="flat", font=("Consolas", 10), highlightthickness=0)
        self.hist_list.pack(side="left", fill="both", expand=True, padx=(12, 0), pady=12)
        right = tk.Frame(wrap, bg=THEME["PANEL"], width=260)
        right.pack(side="right", fill="y", padx=12, pady=12)
        right.pack_propagate(False)
        tk.Label(right, text="恢复选项", bg=THEME["PANEL"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 12)).pack(anchor="w", pady=(6, 12))
        self.hist_info = tk.Label(right, text="选择一条快照", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9), justify="left", wraplength=230)
        self.hist_info.pack(anchor="w")
        ttk.Button(right, text="恢复到新目录", style="Accent.TButton", command=lambda: self.restore_history(False)).pack(fill="x", pady=(20, 4))
        ttk.Button(right, text="替换现有存档", command=lambda: self.restore_history(True)).pack(fill="x", pady=4)

    def _refresh_history_selector(self, load: bool = True) -> None:
        values = [w.key for w in self.worlds]
        self.hist_world.configure(values=values)
        if self.selected and self.selected.key in values:
            self.hist_world.set(self.selected.key)
        elif values:
            self.hist_world.set(values[0])
        else:
            self.hist_world.set("")
        if load:
            self._load_history()
        else:
            self.hist_rows = []
            self.hist_list.delete(0, "end")
            self.hist_info.configure(text="选择一条快照")

    def _hist_world_obj(self) -> WorldInfo | None:
        key = self.hist_world.get()
        return next((w for w in self.worlds if w.key == key), None)

    def _load_history(self) -> None:
        """Fetch history in a worker thread so the UI stays responsive."""
        w = self._hist_world_obj()
        self.hist_rows = []
        self.hist_list.delete(0, "end")
        self.hist_info.configure(text="选择一条快照")
        if not w:
            return
        self.hist_list.insert("end", "正在从云端读取历史快照...")
        result: dict = {}
        def task(log):
            result["rows"] = self.svc.history(w, limit=30)
        def done():
            cur = self._hist_world_obj()
            if not cur or cur.key != w.key:
                return
            self.hist_list.delete(0, "end")
            rows = result.get("rows", [])
            self.hist_rows = rows
            for r in rows:
                self.hist_list.insert("end", f"{r['sha'][:8]}   {r['date']}   {r['message']}")
            if rows:
                self.hist_list.selection_set(0)
            else:
                self.hist_list.insert("end", "暂无云端快照")
        self._run_async(task, on_success=done, label="读取历史快照")

    # ---------- cloud archives (independent of local saves) ----------
    def _build_cloud(self, parent: tk.Frame) -> None:
        head = tk.Frame(parent, bg=THEME["BG"])
        head.pack(fill="x", padx=24, pady=(20, 10))
        tk.Label(head, text="云端存档", bg=THEME["BG"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 22)).pack(side="left")
        tk.Label(head, text="  来自 GitHub 私有仓库；即使本地存档丢失也可恢复", bg=THEME["BG"], fg=THEME["MUTED"], font=("Segoe UI", 10)).pack(side="left", pady=(8, 0))
        self.cloud_refresh_btn = ttk.Button(head, text="刷新云端", command=self._load_cloud_worlds)
        self.cloud_refresh_btn.pack(side="right", padx=6)

        wrap = tk.Frame(parent, bg=THEME["PANEL"])
        wrap.pack(fill="both", expand=True, padx=24, pady=(0, 18))
        table_frame = tk.Frame(wrap, bg=THEME["PANEL"])
        table_frame.pack(side="left", fill="both", expand=True, padx=(10, 0), pady=10)
        cols = ("name", "instance", "last", "local", "commit")
        self.cloud_table = ttk.Treeview(table_frame, columns=cols, show="headings", selectmode="browse")
        for c, title, width in [("name", "存档", 170), ("instance", "实例 / 版本", 140), ("last", "最近备份", 150), ("local", "本地状态", 90), ("commit", "快照", 90)]:
            self.cloud_table.heading(c, text=title)
            self.cloud_table.column(c, width=width, anchor="w")
        self.cloud_table.tag_configure("missing", foreground=THEME["WARN"])
        self.cloud_table.pack(side="left", fill="both", expand=True)
        sb = ttk.Scrollbar(table_frame, orient="vertical", command=self.cloud_table.yview)
        self.cloud_table.configure(yscrollcommand=sb.set)
        sb.pack(side="right", fill="y")
        self.cloud_table.bind("<<TreeviewSelect>>", self._on_cloud_select)

        right = tk.Frame(wrap, bg=THEME["PANEL"], width=320)
        right.pack(side="right", fill="y", padx=12, pady=12)
        right.pack_propagate(False)
        tk.Label(right, text="云端恢复", bg=THEME["PANEL"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 12)).pack(anchor="w", pady=(6, 10))
        self.cloud_detail_name = tk.Label(right, text="未选择", bg=THEME["PANEL"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 13))
        self.cloud_detail_name.pack(anchor="w")
        self.cloud_detail_badge = tk.Label(right, text="", bg=THEME["CARD"], fg=THEME["ACCENT"], font=("Segoe UI", 9), padx=8, pady=3)
        self.cloud_detail_badge.pack(anchor="w", pady=(4, 8))
        self.cloud_detail_meta = tk.Label(right, text="", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9), justify="left", wraplength=260)
        self.cloud_detail_meta.pack(anchor="w")
        self.cloud_detail_status = tk.Label(right, text="", bg=THEME["PANEL"], fg=THEME["WARN"], font=("Segoe UI Semibold", 9), justify="left", wraplength=260)
        self.cloud_detail_status.pack(anchor="w", pady=(6, 0))
        self.cloud_restore_btn = ttk.Button(right, text="从云端恢复到本地", style="Accent.TButton", command=self.restore_selected_cloud)
        self.cloud_restore_btn.pack(fill="x", pady=(16, 4))
        self.cloud_restore_btn.configure(state="disabled")
        tk.Label(right, text="本地原目录不存在时直接恢复回原位置；若已存在则另存为 _restored_时间 的新目录，绝不覆盖现有存档。", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9), justify="left", wraplength=260).pack(anchor="w", pady=(4, 0))

    def _ensure_cloud_content(self) -> None:
        if not self.cloud_loaded and not self._cloud_loading:
            self._load_cloud_worlds()
        elif self.cloud_loaded:
            self._render_cloud_table()

    def _load_cloud_worlds(self) -> None:
        if not self.cfg.get("repo"):
            messagebox.showwarning("未配置", "请先在「设置」中填写 GitHub 私有仓库", parent=self.root)
            self._nav("settings")
            return
        if self._cloud_loading:
            return
        self._cloud_loading = True
        self.cloud_loaded = False
        self.cloud_restore_btn.configure(state="disabled")
        self.cloud_refresh_btn.configure(state="disabled")
        for item in self.cloud_table.get_children():
            self.cloud_table.delete(item)
        self.cloud_table.insert("", "end", iid="loading", values=("正在从云端读取存档列表...", "", "", "", ""))
        self.cloud_detail_name.configure(text="正在读取云端存档...")
        self.cloud_detail_badge.configure(text="")
        self.cloud_detail_meta.configure(text="")
        self.cloud_detail_status.configure(text="", fg=THEME["MUTED"])
        result: dict = {"worlds": None}
        state: dict = {"ok": False}
        def task(log):
            result["worlds"] = self.svc.list_cloud_worlds(self.cfg, progress=log)
        def done():
            self.cloud_worlds = result["worlds"] or []
            self.cloud_loaded = True
            state["ok"] = True
            self._render_cloud_table()
        def finished():
            self._cloud_loading = False
            self.cloud_refresh_btn.configure(state="normal")
            if not state["ok"]:
                self._render_cloud_table()
        self._run_async(task, on_success=done, on_done=finished, label="读取云端存档列表")

    def _render_cloud_table(self) -> None:
        if not hasattr(self, "cloud_table"):
            return
        for item in self.cloud_table.get_children():
            self.cloud_table.delete(item)
        if not self.cloud_worlds:
            self.cloud_table.insert("", "end", iid="empty", values=("云端暂无存档（或尚未读取成功）", "", "", "", ""))
            self.selected_cloud = None
            self._update_cloud_detail()
            return
        local_keys = {w.key for w in self.worlds}
        chosen_key = self.selected_cloud.key if self.selected_cloud else None
        chosen_idx = 0
        for idx, cw in enumerate(self.cloud_worlds):
            exists = cw.key in local_keys
            last = (cw.last_backup_at or "").replace("T", " ")[:16] or "—"
            tags = () if exists else ("missing",)
            self.cloud_table.insert("", "end", iid=str(idx), values=(cw.name, cw.instance, last, "本地存在" if exists else "本地缺失", (cw.last_commit or "—")[:8]), tags=tags)
            if cw.key == chosen_key:
                chosen_idx = idx
        self.selected_cloud = self.cloud_worlds[chosen_idx]
        self.cloud_table.selection_set(str(chosen_idx))
        self._update_cloud_detail()

    def _on_cloud_select(self, event=None) -> None:
        sel = self.cloud_table.selection()
        if len(sel) != 1:
            return
        try:
            idx = int(sel[0])
        except ValueError:
            return
        if 0 <= idx < len(self.cloud_worlds):
            self.selected_cloud = self.cloud_worlds[idx]
            self._update_cloud_detail()

    def _update_cloud_detail(self) -> None:
        cw = self.selected_cloud
        if not cw:
            self.cloud_detail_name.configure(text="未选择云端存档")
            self.cloud_detail_badge.configure(text="")
            self.cloud_detail_meta.configure(text="")
            self.cloud_detail_status.configure(text="")
            self.cloud_restore_btn.configure(state="disabled")
            return
        exists = any(w.key == cw.key for w in self.worlds)
        last = (cw.last_backup_at or "").replace("T", " ")[:16] or "未知"
        self.cloud_detail_name.configure(text=cw.name)
        self.cloud_detail_badge.configure(text=cw.instance)
        self.cloud_detail_meta.configure(text=f"最近备份：{last}\n最新快照：{(cw.last_commit or '—')[:8]}\n本地状态：{'本地存在' if exists else '本地缺失'}\n恢复目录：\n{cw.target_parent}")
        self.cloud_detail_status.configure(text="本地缺失：可从云端直接恢复到原位置" if not exists else "本地存在；可另存为新目录", fg=THEME["WARN"] if not exists else THEME["ACCENT"])
        self.cloud_restore_btn.configure(state="normal")

    def restore_selected_cloud(self) -> None:
        cw = self.selected_cloud
        if not cw:
            messagebox.showwarning("未选择", "请先在列表中选择一个云端存档", parent=self.root)
            return
        msg = f"将从云端最新快照恢复《{cw.name}》。\n\n恢复目录：{cw.target_parent}\n本地原目录不存在时会直接恢复回原位置；若已存在则另存为 _restored_时间 的目录，不会覆盖现有存档。\n\n确定继续吗？"
        if not messagebox.askyesno("从云端恢复到本地", msg, parent=self.root, icon="question"):
            return
        result: dict = {}
        def task(log):
            r = self.svc.restore_cloud_world(cw, progress=log)
            result.update(r)
            log("恢复完成：" + r["path"])
        def done():
            self.reload_worlds()
            if "cloud" in self.views:
                self._render_cloud_table()
            path = result.get("path", "")
            self._log("云端存档已恢复到本地：" + path)
            messagebox.showinfo("恢复完成", f"《{cw.name}》已从云端恢复到：\n{path}\n\n本地存档列表已刷新。", parent=self.root)
        self._run_async(task, on_success=done, label="从云端恢复：" + cw.name)

    # ---------- settings ----------
    def _build_settings(self, parent: tk.Frame) -> None:
        head = tk.Frame(parent, bg=THEME["BG"])
        head.pack(fill="x", padx=24, pady=(20, 10))
        tk.Label(head, text="设置", bg=THEME["BG"], fg=THEME["TEXT"], font=("Segoe UI Semibold", 22)).pack(side="left")

        wrap = tk.Frame(parent, bg=THEME["PANEL"])
        wrap.pack(fill="both", expand=True, padx=24, pady=(0, 18))
        inner = tk.Frame(wrap, bg=THEME["PANEL"])
        inner.pack(fill="both", expand=True, padx=24, pady=20)

        tk.Label(inner, text="GitHub 仓库（owner/repo）", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI Semibold", 9)).pack(anchor="w", pady=(0, 4))
        self.set_repo = ttk.Entry(inner, width=60)
        self.set_repo.pack(fill="x")
        tk.Label(inner, text="分支", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI Semibold", 9)).pack(anchor="w", pady=(12, 4))
        self.set_branch = ttk.Entry(inner, width=20)
        self.set_branch.pack(anchor="w")
        tk.Label(inner, text="Fine-grained PAT（留空保持现有 Token；仅授予该私有仓库 Contents 读写）", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI Semibold", 9)).pack(anchor="w", pady=(12, 4))
        self.set_token = ttk.Entry(inner, show="*", width=60)
        self.set_token.pack(fill="x")

        tk.Label(inner, text="游戏根目录（每行一个；留空自动发现常见位置）", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI Semibold", 9)).pack(anchor="w", pady=(14, 4))
        self.set_roots = tk.Text(inner, height=5, bg=THEME["CARD"], fg=THEME["TEXT"], insertbackground=THEME["TEXT"], relief="flat", font=("Consolas", 10))
        self.set_roots.pack(fill="x")
        root_btns = tk.Frame(inner, bg=THEME["PANEL"])
        root_btns.pack(anchor="w", pady=6)
        ttk.Button(root_btns, text="浏览添加目录...", command=self._browse_root).pack(side="left", padx=(0, 8))

        auto_row = tk.Frame(inner, bg=THEME["PANEL"])
        auto_row.pack(fill="x", pady=(12, 0))
        self.auto_enabled_var = tk.BooleanVar(value=False)
        tk.Checkbutton(auto_row, text="启用自动备份", variable=self.auto_enabled_var, bg=THEME["PANEL"], fg=THEME["TEXT"], activebackground=THEME["PANEL"], activeforeground=THEME["ACCENT"], selectcolor=THEME["CARD"], highlightthickness=0, bd=0, font=("Segoe UI Semibold", 10)).pack(side="left")
        tk.Label(auto_row, text="  每隔", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 10)).pack(side="left")
        self.auto_interval_var = tk.StringVar(value="15")
        ttk.Entry(auto_row, textvariable=self.auto_interval_var, width=6).pack(side="left", padx=(6, 6))
        tk.Label(auto_row, text="分钟（1–1440）", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 10)).pack(side="left")
        self.close_to_tray_var = tk.BooleanVar(value=True)
        tk.Checkbutton(inner, text="关闭窗口时隐藏到托盘（后台继续自动备份；右键托盘图标退出）", variable=self.close_to_tray_var, bg=THEME["PANEL"], fg=THEME["TEXT"], activebackground=THEME["PANEL"], activeforeground=THEME["ACCENT"], selectcolor=THEME["CARD"], highlightthickness=0, bd=0, font=("Segoe UI", 10)).pack(anchor="w", pady=(8, 0))
        tk.Label(inner, text="自动备份只更新已备份过的存档；新存档请先手动备份一次；检测到游戏运行或文件无变化时会跳过。", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9), justify="left", wraplength=760).pack(anchor="w", pady=(4, 0))

        self.set_note = tk.Label(inner, text="Token 使用 Windows DPAPI 加密保存在本机，不会写入 Git 仓库。", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9), justify="left", wraplength=700)
        self.set_note.pack(anchor="w", pady=(12, 0))
        act = tk.Frame(inner, bg=THEME["PANEL"])
        act.pack(anchor="w", pady=16)
        ttk.Button(act, text="保存设置", style="Accent.TButton", command=self.save_settings).pack(side="left", padx=(0, 10))
        ttk.Button(act, text="测试连接", command=self.test_connection).pack(side="left")

    def _browse_root(self) -> None:
        from tkinter import filedialog
        d = filedialog.askdirectory(parent=self.root, title="选择 .minecraft 或包含 saves/versions 的游戏根目录")
        if d:
            cur = self.set_roots.get("1.0", "end").strip()
            lines = [x for x in cur.splitlines() if x.strip()]
            if d not in lines: lines.append(d)
            self.set_roots.delete("1.0", "end")
            self.set_roots.insert("1.0", "\n".join(lines))

    def _load_settings_form(self) -> None:
        cfg = self.svc.get_config()
        self.set_repo.delete(0, "end"); self.set_repo.insert(0, cfg.get("repo", ""))
        self.set_branch.delete(0, "end"); self.set_branch.insert(0, cfg.get("branch", "main"))
        self.set_token.delete(0, "end")
        self.set_roots.delete("1.0", "end")
        self.set_roots.insert("1.0", "\n".join(cfg.get("roots", [])))
        auto = cfg.get("auto_backup") or {}
        self.auto_enabled_var.set(bool(auto.get("enabled", False)))
        self.auto_interval_var.set(str(auto.get("interval_minutes", 15)))
        self.close_to_tray_var.set(bool(cfg.get("close_to_tray", True)))
        self.set_note.configure(text="Token 状态：" + self.svc.mask_token(cfg) + "  ·  使用 Windows DPAPI 加密保存在本机，不会写入 Git 仓库。")

    def save_settings(self) -> None:
        if self.busy:
            messagebox.showinfo("正在执行", "请等待当前任务完成后再保存设置。", parent=self.root)
            return
        raw_interval = self.auto_interval_var.get().strip()
        try:
            minutes = int(raw_interval)
        except ValueError:
            minutes = 0
        if not 1 <= minutes <= 1440:
            messagebox.showwarning("间隔无效", "自动备份间隔请输入 1–1440 之间的整数分钟。", parent=self.root)
            return
        token = self.set_token.get().strip() or None
        self.cfg = self.svc.save_settings(self.set_repo.get(), self.set_branch.get(), self.set_roots.get("1.0", "end").splitlines(), token)
        self.cfg = self.svc.set_auto_backup(bool(self.auto_enabled_var.get()), minutes)
        self.cfg = self.svc.set_close_to_tray(bool(self.close_to_tray_var.get()))
        self._update_repo_chip()
        self.set_token.delete(0, "end")
        self.cloud_loaded = False
        self.cloud_worlds = []
        self.selected_cloud = None
        self.reload_worlds()
        self._load_settings_form()
        self._schedule_auto_backup(announce=True)
        self._log("设置已保存")
        messagebox.showinfo("已保存", "设置已保存，存档列表已刷新；自动备份定时器已按新设置更新。", parent=self.root)

    def test_connection(self) -> None:
        if self.busy:
            messagebox.showinfo("正在执行", "请等待当前任务完成后再测试连接。", parent=self.root)
            return
        cfg = self.svc.get_config()
        cfg["repo"] = self.set_repo.get().strip()
        cfg["branch"] = self.set_branch.get().strip() or "main"
        self.svc.save_settings(cfg["repo"], cfg["branch"], cfg.get("roots", []))
        token = self.set_token.get().strip()
        if token: self.svc.set_token(token)
        self.cloud_loaded = False
        self.cloud_worlds = []
        self.selected_cloud = None
        def task(log):
            log("正在测试远端连接...")
            self.svc.test_connection(progress=log)
        self._run_async(task, on_success=lambda: self._load_settings_form(), label="测试连接")

    # ---------- actions ----------
    def reload_worlds(self) -> None:
        self.cfg = self.svc.get_config()
        self.state = self.svc.get_state()
        self.worlds = self.svc.list_worlds(self.cfg)
        self._worlds_by_key = {w.key: w for w in self.worlds}
        current = self._worlds_by_key.get(self.selected.key) if self.selected else None
        if current is None:
            current = self.worlds[0] if self.worlds else None
        self.selected = current
        self._update_repo_chip()
        self._update_detail()
        self._sync_card_widgets()
        if self.view == "worlds":
            if "worlds" in self.views:
                self._render_table()
        elif self.view == "cloud":
            if "cloud" in self.views and self.cloud_loaded:
                self._render_cloud_table()
        elif self.view == "history":
            if "history" in self.views:
                self._refresh_history_selector(load=not (self.busy or bool(self._pending)))
        self._update_statusbar()

    def backup_selected(self) -> None:
        if self.selected: self._backup_worlds([self.selected])

    def backup_all(self) -> None:
        self._backup_worlds(self.worlds)

    def backup_table_selected(self) -> None:
        ids = set(self.table.selection())
        selected = [w for w in self.worlds if w.key in ids]
        if selected: self._backup_worlds(selected)
        else: messagebox.showwarning("未选择", "请先在表格中选中至少一个存档", parent=self.root)

    def _backup_worlds(self, worlds: list[WorldInfo]) -> None:
        if not self.cfg.get("repo"):
            messagebox.showwarning("未配置", "请先在「设置」中填写 GitHub 私有仓库", parent=self.root)
            self._nav("settings")
            return
        pids = self.svc.game_running()
        if pids and not messagebox.askyesno("游戏仍在运行", f"检测到 Minecraft（javaw.exe PID {pids}）。建议退出后备份以避免坏档。\n仍要强制继续吗？", parent=self.root):
            return
        label = ("备份 " + worlds[0].name) if len(worlds) == 1 else f"备份全部（{len(worlds)} 个存档）"
        def task(log):
            res = self.svc.backup(worlds, force=bool(pids), progress=log)
            if res.get("conflict_copy"):
                log("已保存冲突副本，未覆盖云端主线。")
        self._run_async(task, on_success=self.reload_worlds, label=label)

    def _ask_world_name_confirm(self, world: WorldInfo) -> str | None:
        dlg = tk.Toplevel(self.root)
        dlg.withdraw()
        dlg.title("删除云端存档 · 第 2 步确认")
        dlg.configure(bg=THEME["PANEL"])
        dlg.resizable(False, False)
        wrap = tk.Frame(dlg, bg=THEME["PANEL"], padx=24, pady=18)
        wrap.pack(fill="both", expand=True)
        tk.Label(wrap, text="请输入下方存档名称以确认删除云端存档：", bg=THEME["PANEL"], fg=THEME["TEXT"], font=("Segoe UI", 10), wraplength=520, justify="left").pack(anchor="w")
        name_row = tk.Frame(wrap, bg=THEME["PANEL"])
        name_row.pack(fill="x", pady=(8, 2))
        tk.Label(name_row, text=world.name, bg=THEME["CARD"], fg=THEME["ACCENT"], font=("Segoe UI Semibold", 12), padx=12, pady=6).pack(side="left")
        ttk.Button(name_row, text="复制存档名", command=lambda: copy_name()).pack(side="left", padx=(10, 0))
        tk.Label(wrap, text="本地存档不会被删除；此操作仅移除 GitHub 仓库中的副本。", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9), wraplength=520, justify="left").pack(anchor="w", pady=(6, 10))
        var = tk.StringVar()
        entry = ttk.Entry(wrap, textvariable=var, width=46)
        entry.pack(fill="x")
        hint = tk.Label(wrap, text="提示：点击「复制存档名」后在输入框按 Ctrl+V 粘贴", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9))
        hint.pack(anchor="w", pady=(6, 0))
        def set_hint(text: str, color: str) -> None:
            hint.configure(text=text, fg=color)
        def copy_name() -> None:
            try:
                dlg.clipboard_clear()
                dlg.clipboard_append(world.name)
                dlg.update()
                set_hint(f"已复制「{world.name}」，在输入框按 Ctrl+V 粘贴即可", THEME["ACCENT"])
            except Exception:
                set_hint("复制失败，请手动选中上方存档名称复制", THEME["DANGER"])
            entry.focus_set()
        menu = tk.Menu(dlg, tearoff=0, bg=THEME["CARD"], fg=THEME["TEXT"], activebackground=THEME["CARD_SEL"], activeforeground=THEME["TEXT"])
        def paste_text() -> None:
            try:
                text = dlg.clipboard_get()
            except Exception:
                return
            if entry.selection_present():
                entry.delete("sel.first", "sel.last")
            entry.insert("insert", text)
            entry.focus_set()
        def clear_entry() -> None:
            entry.delete(0, "end")
            entry.focus_set()
        def select_all() -> None:
            entry.select_range(0, "end")
            entry.icursor("end")
        menu.add_command(label="粘贴", command=paste_text)
        menu.add_command(label="清空", command=clear_entry)
        menu.add_command(label="全选", command=select_all)
        def popup_menu(event):
            try:
                menu.tk_popup(event.x_root, event.y_root)
            finally:
                menu.grab_release()
        entry.bind("<Button-3>", popup_menu)
        result = {"value": None}
        def confirm(event=None):
            val = var.get().strip()
            if val != world.name:
                if not val:
                    set_hint("请先输入存档名称（可点击「复制存档名」后粘贴）", THEME["DANGER"])
                else:
                    set_hint(f"名称不匹配，请准确输入「{world.name}」", THEME["DANGER"])
                entry.focus_set()
                return
            result["value"] = val
            dlg.destroy()
        def cancel(event=None):
            result["value"] = None
            dlg.destroy()
        bar = tk.Frame(wrap, bg=THEME["PANEL"])
        bar.pack(fill="x", pady=(12, 0))
        ttk.Button(bar, text="确认删除", style="Danger.TButton", command=confirm).pack(side="right")
        ttk.Button(bar, text="取消", command=cancel).pack(side="right", padx=(0, 8))
        dlg.protocol("WM_DELETE_WINDOW", cancel)
        dlg.bind("<Return>", confirm)
        dlg.bind("<Escape>", cancel)
        dlg.transient(self.root)
        dlg.update_idletasks()
        self.root.update_idletasks()
        w = dlg.winfo_reqwidth()
        h = dlg.winfo_reqheight()
        x = self.root.winfo_rootx() + max(0, (self.root.winfo_width() - w) // 2)
        y = self.root.winfo_rooty() + max(0, (self.root.winfo_height() - h) // 2)
        dlg.geometry(f"{w}x{h}+{x}+{y}")
        dlg.deiconify()
        dlg.lift()
        try:
            dlg.attributes("-topmost", True)
        except Exception:
            pass
        dlg.grab_set()
        dlg.after(120, entry.focus_force)
        self.root.wait_window(dlg)
        return result["value"]

    def delete_selected_cloud(self) -> None:
        w = self.selected
        if not w or not self.state.get("worlds", {}).get(w.key):
            return
        if w.key in self._deleting_keys:
            self._log(f"《{w.name}》已在删除队列中，请勿重复操作")
            return
        repo = self.cfg.get("repo", "")
        self._log(f"打开删除云端确认：{w.name}")
        ok = messagebox.askyesno(
            "删除云端存档 · 第 1 步确认",
            f"将删除《{w.name}》在 GitHub 仓库 {repo} 中的云端副本。\n\n"
            "• 本地存档不会被删除\n"
            "• Git 历史中仍可能留存旧快照，可通过历史恢复\n\n"
            "确定要继续吗？",
            parent=self.root,
            icon="warning",
        )
        if not ok:
            self._log("已取消删除云端存档")
            return
        typed = self._ask_world_name_confirm(w)
        if typed != w.name:
            self._log("二次确认未通过，已取消删除")
            return
        self._deleting_keys.add(w.key)
        def task(log):
            self.svc.delete_cloud_world(w, progress=log)
        def done():
            self._deleting_keys.discard(w.key)
        self._run_async(task, on_success=self.reload_worlds, label=f"删除云端：{w.name}", on_done=done)

    def open_selected_folder(self) -> None:
        if self.selected and self.selected.source.is_dir():
            os.startfile(str(self.selected.source))

    def restore_history(self, replace: bool) -> None:
        w = self._hist_world_obj()
        sel = self.hist_list.curselection()
        if not w or not sel or not getattr(self, "hist_rows", None):
            messagebox.showwarning("未选择", "请先选择一条快照", parent=self.root)
            return
        sha = self.hist_rows[sel[0]]["sha"]
        msg = "将用该快照替换现有存档，原存档会自动备份到同级目录。确定吗？" if replace else "将恢复到同级的新目录，不会覆盖当前存档。确定吗？"
        if not messagebox.askyesno("确认恢复", msg, parent=self.root, icon="warning"): return
        def task(log):
            r = self.svc.restore(w, commit=sha, replace=replace, progress=log)
            log("恢复完成：" + r["path"])
            if replace: log("原存档备份：" + r["backup"])
        self._run_async(task, on_success=self.reload_worlds, label="恢复存档")

    # ---------- auto backup ----------
    def _auto_config(self) -> tuple[bool, int]:
        raw = self.cfg.get("auto_backup") or {}
        try:
            minutes = int(raw.get("interval_minutes", 15))
        except (TypeError, ValueError):
            minutes = 15
        return bool(raw.get("enabled", False)), max(1, min(1440, minutes))

    def _cancel_auto_job(self) -> None:
        job = self._auto_job
        self._auto_job = None
        if job is not None:
            try:
                self.root.after_cancel(job)
            except Exception:
                pass

    def _schedule_auto_backup(self, *, announce: bool = True) -> None:
        if self._closing:
            return
        self._cancel_auto_job()
        enabled, minutes = self._auto_config()
        if not enabled:
            if announce:
                self._log("自动备份已关闭")
            return
        self._auto_job = self.root.after(max(100, minutes * 60 * 1000), self._auto_backup_tick)
        if announce:
            self._log(f"自动备份已启用：每 {minutes} 分钟检查一次（最小化 / 托盘后台仍会继续）")

    def _schedule_next_auto(self, minutes: int) -> None:
        if self._closing:
            return
        self._cancel_auto_job()
        self._auto_job = self.root.after(max(1000, minutes * 60 * 1000), self._auto_backup_tick)

    def _auto_backup_tick(self, manual: bool = False) -> None:
        self._cancel_auto_job()
        if self._closing:
            return
        self.cfg = self.svc.get_config()
        enabled, minutes = self._auto_config()
        if not manual and not enabled:
            return
        if not self.cfg.get("repo"):
            self._log("自动备份跳过：尚未配置 GitHub 仓库")
            if enabled:
                self._schedule_next_auto(minutes)
            return
        if self.busy or self._pending:
            self._log("自动备份延后：当前有任务尚未完成，稍后重试")
            if enabled:
                self._auto_job = self.root.after(30000, self._auto_backup_tick)
            return
        pids = self.svc.game_running()
        if pids:
            self._log(f"自动备份跳过：检测到 Minecraft 运行中（PID {pids}）")
            if enabled:
                self._schedule_next_auto(minutes)
            return
        self.state = self.svc.get_state()
        worlds = self.svc.list_worlds(self.cfg)
        candidates = self.svc.auto_backup_candidates(worlds, self.state)
        if not candidates:
            self._log("自动备份：检查完成，已同步的存档没有文件变化")
            if enabled:
                self._schedule_next_auto(minutes)
            return
        names = "、".join(w.name for w in candidates[:4]) + ("…" if len(candidates) > 4 else "")
        self._log(f"自动备份：发现 {len(candidates)} 个存档有变化（{names}）")
        def task(log):
            res = self.svc.backup(candidates, force=False, progress=log)
            if res.get("conflict_copy"):
                log("已保存冲突副本，未覆盖云端主线。")
        def done():
            if enabled and not self._closing:
                self._schedule_next_auto(minutes)
        self._run_async(task, on_success=self.reload_worlds, label=f"自动备份（{len(candidates)} 个）", on_done=done, quiet=True)

    # ---------- async task queue / log / status ----------
    def _set_backup_buttons(self, state: str) -> None:
        for attr in ("backup_all_btn", "backup_sel_btn", "table_backup_btn"):
            btn = getattr(self, attr, None)
            if btn is not None:
                try:
                    btn.configure(state=state)
                except tk.TclError:
                    pass

    def _run_async(self, task_fn, on_success=None, *, label: str = "任务", on_done=None, quiet: bool = False) -> None:
        """Serialize all background work. Requests arriving while busy are queued, never dropped."""
        self._pending.append((label, task_fn, on_success, on_done, quiet))
        if self.busy:
            self._log(f"已加入队列：{label}（等待 {len(self._pending)} 项）")
            self._update_statusbar()
            return
        self._start_next_task()

    def _start_next_task(self) -> None:
        if self.busy or not self._pending:
            return
        label, task_fn, on_success, on_done, quiet = self._pending.popleft()
        self.busy = True
        self._running_label = label
        self.progress.pack(side="right")
        self.progress.start(12)
        self._set_backup_buttons("disabled")
        self._log(f"开始：{label}")
        self._update_statusbar()
        def worker():
            try:
                task_fn(lambda m: self.q.put(("log", m)))
                self.q.put(("done", on_success, None, on_done, quiet))
            except Exception as exc:
                self.q.put(("log", "错误：" + str(exc)))
                self.q.put(("done", None, str(exc), on_done, quiet))
        threading.Thread(target=worker, daemon=True).start()
        self._schedule_poll(30)

    def _finish_task(self, on_success, error: str | None, on_done, quiet: bool = False) -> None:
        self.busy = False
        self._running_label = None
        if error:
            if quiet:
                self._log("后台任务失败：" + error)
            else:
                messagebox.showerror("操作失败", error, parent=self.root)
        elif on_success is not None:
            try:
                on_success()
            except Exception as exc:
                self._log("刷新界面失败：" + str(exc))
        if on_done is not None:
            try:
                on_done()
            except Exception:
                pass
        if not self.busy:
            if self._pending:
                self._start_next_task()
            else:
                self.progress.stop()
                self.progress.pack_forget()
                self._set_backup_buttons("normal")
                self._update_statusbar()
                if not self._in_tray:
                    self._probe_game_status()

    def _schedule_poll(self, delay: int = 40) -> None:
        if self._closing or self._poll_job is not None:
            return
        self._poll_job = self.root.after(delay, self._poll)

    def _poll(self) -> None:
        """Drain worker messages; no timer runs while the application is idle."""
        self._poll_job = None
        if self._closing:
            return
        try:
            while True:
                item = self.q.get_nowait()
                kind = item[0]
                if kind == "log":
                    self._log(item[1])
                elif kind == "game":
                    self._game_probe_running = False
                    self._update_game_status(item[1])
                elif kind == "done":
                    self._finish_task(item[1], item[2], item[3], item[4] if len(item) > 4 else False)
        except queue.Empty:
            pass
        if self.busy or not self.q.empty() or self._game_probe_running:
            self._schedule_poll(35)

    def _probe_game_status(self) -> None:
        if self._closing or self._game_probe_running:
            return
        self._game_probe_running = True
        def worker():
            try:
                pids = self.svc.game_running()
            except Exception:
                pids = []
            self.q.put(("game", pids))
        threading.Thread(target=worker, daemon=True).start()
        self._schedule_poll(30)

    def _game_tick(self) -> None:
        if self._closing:
            return
        self._probe_game_status()
        self._game_tick_job = self.root.after(8000, self._game_tick)

    def _update_game_status(self, pids: list[int]) -> None:
        self.status_right.configure(
            text="● Minecraft 运行中（请退出后备份）" if pids else "● Minecraft 未运行，可安全备份",
            fg=THEME["DANGER"] if pids else THEME["ACCENT"],
        )

    def _log(self, msg: str) -> None:
        self.log.configure(state="normal")
        try:
            if int(self.log.index("end-1c").split(".")[0]) > 400:
                self.log.delete("1.0", "2.0")
        except Exception:
            pass
        self.log.insert("end", msg + "\n")
        self.log.see("end")
        self.log.configure(state="disabled")

    def _build_statusbar(self) -> None:
        bar = tk.Frame(self.root, bg=THEME["PANEL"], height=28)
        bar.pack(fill="x", side="bottom")
        bar.pack_propagate(False)
        self.status_left = tk.Label(bar, text="", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9))
        self.status_left.pack(side="left", padx=18)
        self.status_right = tk.Label(bar, text="● 正在检测 Minecraft 状态...", bg=THEME["PANEL"], fg=THEME["MUTED"], font=("Segoe UI", 9))
        self.status_right.pack(side="right", padx=18)
        self._update_statusbar()

    def _update_statusbar(self) -> None:
        last = self.state.get("last_backup_at") or "从未备份"
        text = f"设备 {self.cfg.get('device_id', '')}  ·  最近同步：{last}  ·  {len(self.worlds)} 个存档"
        enabled, minutes = self._auto_config()
        if enabled:
            text += f"  ·  自动备份：{minutes} 分钟"
        if self.busy and self._running_label:
            text += f"  ·  正在：{self._running_label}"
            if self._pending:
                text += f"（队列 {len(self._pending)} 项）"
        self.status_left.configure(text=text)


_mutex_handle = None


def _acquire_app_mutex() -> None:
    """Hold a named mutex so the installer can detect/close a running instance."""
    global _mutex_handle
    if os.name != "nt":
        return
    try:
        k32 = ctypes.windll.kernel32
        k32.CreateMutexW.restype = ctypes.c_void_p
        k32.CreateMutexW.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_wchar_p]
        _mutex_handle = k32.CreateMutexW(None, 0, "Local\\Ludus.App")
    except Exception:
        _mutex_handle = None


def main() -> None:
    _acquire_app_mutex()
    root = tk.Tk()
    App(root)
    root.mainloop()


if __name__ == "__main__":
    main()
