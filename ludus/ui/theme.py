"""Dark theme palette, ttk styling and logo drawing."""
from __future__ import annotations
import tkinter as tk
from tkinter import ttk

THEME = {
    "BG": "#151A32",
    "PANEL": "#1D2444",
    "CARD": "#232C52",
    "CARD_SEL": "#2F3C6E",
    "BORDER": "#323D6B",
    "ACCENT": "#25E3C2",
    "ACCENT_DIM": "#19B89C",
    "TEXT": "#EDF1FF",
    "MUTED": "#8B95BA",
    "DANGER": "#FF4D7D",
    "WARN": "#FFC857",
}


def draw_logo(canvas: tk.Canvas, cx: int, cy: int, r: int = 17) -> None:
    c = THEME["ACCENT"]
    canvas.create_oval(cx - r, cy - r, cx + r, cy + r, outline=c, width=4)
    canvas.create_arc(cx - r + 4, cy - r + 4, cx + r - 4, cy + r - 4, start=305, extent=250, outline=c, width=4)
    canvas.create_line(cx, cy - 2, cx, cy + r + 5, fill=c, width=4)


def apply_style(root: tk.Tk) -> None:
    s = ttk.Style(root)
    s.theme_use("clam")
    t = THEME
    s.configure("TFrame", background=t["BG"])
    s.configure("Panel.TFrame", background=t["PANEL"])
    s.configure("Card.TFrame", background=t["CARD"])
    s.configure("TLabel", background=t["BG"], foreground=t["TEXT"], font=("Segoe UI", 10))
    s.configure("Panel.TLabel", background=t["PANEL"], foreground=t["TEXT"], font=("Segoe UI", 10))
    s.configure("Muted.TLabel", background=t["PANEL"], foreground=t["MUTED"], font=("Segoe UI", 9))
    s.configure("Card.TLabel", background=t["CARD"], foreground=t["TEXT"], font=("Segoe UI", 10))
    s.configure("CardMuted.TLabel", background=t["CARD"], foreground=t["MUTED"], font=("Segoe UI", 9))
    s.configure("Title.TLabel", background=t["BG"], foreground=t["TEXT"], font=("Segoe UI Semibold", 22))
    s.configure("H2.TLabel", background=t["PANEL"], foreground=t["TEXT"], font=("Segoe UI Semibold", 14))
    s.configure("TButton", background=t["CARD"], foreground=t["TEXT"], borderwidth=0, padding=(12, 7), font=("Segoe UI", 10))
    s.map("TButton", background=[("active", t["CARD_SEL"])], foreground=[("disabled", t["MUTED"])])
    s.configure("Accent.TButton", background=t["ACCENT"], foreground="#0B1628", borderwidth=0, padding=(14, 8), font=("Segoe UI Semibold", 10))
    s.map("Accent.TButton", background=[("active", t["ACCENT_DIM"]), ("disabled", t["BORDER"])], foreground=[("disabled", t["MUTED"])])
    s.configure("Danger.TButton", background=t["DANGER"], foreground="#FFFFFF", borderwidth=0, padding=(14, 8), font=("Segoe UI Semibold", 10))
    s.map("Danger.TButton", background=[("active", "#D93B67"), ("disabled", t["BORDER"])], foreground=[("disabled", t["MUTED"])])
    s.configure("TEntry", fieldbackground=t["CARD"], foreground=t["TEXT"], insertcolor=t["TEXT"], bordercolor=t["BORDER"], padding=6)
    s.configure("Treeview", background=t["CARD"], fieldbackground=t["CARD"], foreground=t["TEXT"], rowheight=32, borderwidth=0, font=("Segoe UI", 10))
    s.configure("Treeview.Heading", background=t["PANEL"], foreground=t["MUTED"], borderwidth=0, font=("Segoe UI Semibold", 9))
    s.map("Treeview", background=[("selected", t["CARD_SEL"])], foreground=[("selected", t["TEXT"])])
    s.configure("Horizontal.TProgressbar", background=t["ACCENT"], troughcolor=t["CARD"], borderwidth=0, thickness=6)
