"""World thumbnails using only Tk PhotoImage (no Pillow runtime dependency)."""
from __future__ import annotations
import tkinter as tk
from ..domain import WorldInfo

_GRASS = ("#6FAD4C", "#79B856", "#659E44")
_DIRT = ("#8A6242", "#7C5739", "#966C4A")


def grass_icon(master: tk.Misc, size: int = 64) -> tk.PhotoImage:
    """Generate a lightweight 8x8 pixel-art grass block without external libs."""
    img = tk.PhotoImage(master=master, width=size, height=size)
    step = max(1, size // 8)
    for gy in range(8):
        palette = _GRASS if gy < 4 else _DIRT
        for gx in range(8):
            color = palette[(gx * 3 + gy * 5) % len(palette)]
            x0, y0 = gx * step, gy * step
            x1, y1 = min(size, x0 + step), min(size, y0 + step)
            img.put(color, to=(x0, y0, x1, y1))
    return img


def world_icon(master: tk.Misc, world: WorldInfo, size: int = 64) -> tk.PhotoImage:
    p = world.source / "icon.png"
    try:
        if p.is_file():
            img = tk.PhotoImage(master=master, file=str(p))
            if img.width() == size and img.height() == size:
                return img
            factor = max(1, min(img.width(), img.height()) // size)
            if factor > 1:
                small = img.subsample(factor, factor)
                if small is not None and small.width() > 0:
                    return small
    except Exception:
        pass
    return grass_icon(master, size)
