from pathlib import Path
from PIL import Image, ImageDraw

out = Path(__file__).resolve().parent / "assets"
out.mkdir(parents=True, exist_ok=True)
S = 256
im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
d = ImageDraw.Draw(im)
bg = (21, 26, 50, 255)
accent = (37, 227, 194, 255)
d.rounded_rectangle((8, 8, S-8, S-8), radius=56, fill=bg)
cx, cy, r = S//2, S//2 - 6, 74
d.ellipse((cx-r, cy-r, cx+r, cy+r), outline=accent, width=18)
d.arc((cx-r+18, cy-r+18, cx+r-18, cy+r-18), start=305, end=555, fill=accent, width=18)
d.line((cx, cy-10, cx, cy+r+22), fill=accent, width=18)
d.ellipse((cx-9, cy+r+13, cx+9, cy+r+31), fill=accent)
im.save(out / "app.ico", format="ICO", sizes=[(16,16),(32,32),(48,48),(64,64),(128,128),(256,256)])
im.save(out / "app.png")
print("ICON OK", (out / "app.ico").stat().st_size)
