"""Render the Ludus app icon: layered snapshot bars on a deep navy squircle."""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter
import numpy as np

OUT = Path(__file__).resolve().parent / "assets"
OUT.mkdir(parents=True, exist_ok=True)
S = 1024


def rgb(hex_color, alpha=255):
    h = hex_color.strip("#")
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16), alpha)


def grad(size, top, bottom):
    w, h = size
    arr = np.zeros((h, w, 4), dtype=np.float32)
    for ch in range(4):
        a0 = float(top[ch])
        b0 = float(bottom[ch])
        col = np.array([a0 + (b0 - a0) * i / (h - 1) for i in range(h)], dtype=np.float32)
        arr[:, :, ch] = col
    return Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGBA")


def glow(size, cx, cy, rx, ry, color, strength=1.0, steps=96):
    steps = int(steps)
    arr = np.zeros((steps, steps, 4), dtype=np.float32)
    c = rgb(color)
    for y in range(steps):
        dy = (y - cy * steps) / (ry * steps)
        for x in range(steps):
            dx = (x - cx * steps) / (rx * steps)
            d = (dx * dx + dy * dy) ** 0.5
            a = 1.0 - d
            if a <= 0.0:
                continue
            a = (a ** 2) * (c[3] / 255.0) * strength
            arr[y, x, 0] = c[0]
            arr[y, x, 1] = c[1]
            arr[y, x, 2] = c[2]
            arr[y, x, 3] = a * 255.0
    small = Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGBA")
    return small.resize(size, Image.BILINEAR)


def mask(size, draw_fn):
    m = Image.new("L", size, 0)
    draw_fn(ImageDraw.Draw(m))
    return m


def layer(color, alpha_mask):
    l = Image.new("RGBA", alpha_mask.size, color)
    l.putalpha(alpha_mask)
    return l


def render():
    size = (S, S)
    margin = 24
    radius = 228
    box = (margin, margin, S - margin, S - margin)

    # 1. Squircle body: deep navy vertical gradient.
    body = mask(size, lambda d: d.rounded_rectangle(box, radius=radius, fill=255))
    img = grad(size, rgb("#1A2130"), rgb("#07090F"))
    img.putalpha(body)

    # subtle ambient lights
    img.alpha_composite(glow(size, 0.30, 0.20, 0.62, 0.58, "#7DB0FF", 0.22, 140))
    img.alpha_composite(glow(size, 0.52, 0.52, 0.48, 0.42, "#2BE7C7", 0.16, 120))

    # 2. Layered snapshot bars: bottom -> top, gradually brighter.
    bar_w = 450
    bar_h = 116
    gap = 22
    total = bar_h * 3 + gap * 2
    x0 = (S - bar_w) // 2
    y0 = (S - total) // 2
    bar_r = bar_h // 2

    rows = [
        (y0 + (bar_h + gap) * 2, "#294F78", "#1A3355", "#3B6592"),
        (y0 + (bar_h + gap), "#40B9C9", "#1F7F95", "#58D2DC"),
        (y0, "#9CFFEE", "#24E4C5", "#C2FFF4"),
    ]
    # soft halo around the top bar
    top_box = (x0, y0, x0 + bar_w, y0 + bar_h)
    hal = mask(size, lambda d: d.rounded_rectangle((x0 - 6, y0 - 6, x0 + bar_w + 6, y0 + bar_h + 6), radius=bar_r + 6, fill=255))
    hal = hal.filter(ImageFilter.GaussianBlur(34))
    img.alpha_composite(layer((43, 231, 199, 90), hal))

    for i in range(3):
        y, ctop, cbot, cedge = rows[i]
        boxi = (x0, y, x0 + bar_w, y + bar_h)
        m = mask(size, lambda d, b=boxi: d.rounded_rectangle(b, radius=bar_r, fill=255))
        g = grad(size, rgb(ctop), rgb(cbot))
        g.putalpha(m)
        img.alpha_composite(g)
        e = mask(size, lambda d, b=boxi: d.rounded_rectangle(b, radius=bar_r, outline=255, width=3))
        img.alpha_composite(layer(rgb(cedge, 150), e))

    # 3. Soft glint across the top bar.
    top_m = mask(size, lambda d: d.rounded_rectangle(top_box, radius=bar_r, fill=255))
    gl = glow(size, 0.42, 0.36, 0.30, 0.20, "#FFFFFF", 0.45, 96)
    img.alpha_composite(gl)

    # 4. Hairline rim on the squircle.
    rim = mask(size, lambda d: d.rounded_rectangle(box, radius=radius, outline=255, width=4))
    img.alpha_composite(layer((190, 225, 255, 72), rim))
    rim2 = mask(size, lambda d: d.rounded_rectangle((margin + 14, margin + 14, S - margin - 14, S - margin - 14), radius=radius - 14, outline=255, width=3))
    img.alpha_composite(layer((200, 235, 255, 36), rim2))
    return img


icon = render()
master = icon.resize((1024, 1024), Image.LANCZOS)
master.resize((256, 256), Image.LANCZOS).save(OUT / "app.png")
master.resize((512, 512), Image.LANCZOS).save(OUT / "app-512.png")
master.save(OUT / "app.ico", format="ICO", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
print("ICON_OK", (OUT / "app.ico").stat().st_size, (OUT / "app.png").stat().st_size)
