"""Generates the RemoteStarPoint brand files inside the rustdesk tree from the StarPoint brand kit.

usage: python -I gerar_marca.py <placar-design-brand-dir> <rustdesk-dir> <fonts-dir>
"""
import re
import shutil
import sys
from pathlib import Path

from PIL import Image

brand, rd, fonts = (Path(p) for p in sys.argv[1:4])
LANCZOS = Image.Resampling.LANCZOS


def frames(src, sizes):
    return [src.resize((s, s), LANCZOS) for s in sizes]


def save_ico(path, src, sizes):
    fs = frames(src, sizes)
    fs[-1].save(path, format="ICO", sizes=[(s, s) for s in sizes], append_images=fs[:-1])
    print(f"{path.relative_to(rd)}: {sizes}")


icon = Image.open(brand / "icone" / "starpoint-icone-escuro.png").convert("RGBA")
assert icon.size == (1024, 1024), icon.size

# Windows: exe and window icon, installer icon, tray icon (32 px like upstream).
win_sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
save_ico(rd / "flutter/windows/runner/resources/app_icon.ico", icon, win_sizes)
save_ico(rd / "res/icon.ico", icon, win_sizes)
save_ico(rd / "res/tray-icon.ico", icon, [32])

# Other platforms keep their file names and sizes.
for name, size in [("icon.png", 1024), ("32x32.png", 32), ("64x64.png", 64),
                   ("128x128.png", 128), ("128x128@2x.png", 256)]:
    (icon if size == 1024 else icon.resize((size, size), LANCZOS)).save(rd / "res" / name)
    print(f"res/{name}: {size}")
mac = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
mac.paste(icon.resize((824, 824), LANCZOS), (100, 100))  # macOS grid: 824 px body, 100 px margin
mac.save(rd / "res/mac-icon.png")
print("res/mac-icon.png: 824 on 1024")

# Home page logo: the dark-background wordmark, never re-typed (brand rule 1). 600 px is about 3x its 176 px slot.
wordmark = Image.open(brand / "horizontal" / "starpoint-horizontal-cor-fundo-escuro@2400w.png").convert("RGBA")
w = 600
logo = wordmark.resize((w, round(wordmark.height * w / wordmark.width)), LANCZOS)
logo.save(rd / "flutter/assets/logo_dark.png", optimize=True)
print(f"flutter/assets/logo_dark.png: {logo.size}")

# Scalable icon for the title bar (flutter_svg) and Linux.
svg = (brand / "icone" / "starpoint-icone-escuro.svg").read_text(encoding="utf-8")
svg = re.sub(r"<title>.*?</title>", "", svg)
for dst in (rd / "flutter/assets/icon.svg", rd / "res/scalable.svg"):
    dst.write_text(svg, encoding="utf-8", newline="")
    print(f"{dst.relative_to(rd)}: svg")

# Outfit, the StarPoint interface font (OFL travels with it).
for name in ("Outfit-Regular.ttf", "Outfit-Medium.ttf", "Outfit-SemiBold.ttf", "Outfit-Bold.ttf"):
    shutil.copyfile(fonts / name, rd / "flutter/assets" / name)
    print(f"flutter/assets/{name}")
shutil.copyfile(fonts / "OFL.txt", rd / "flutter/assets/Outfit-OFL.txt")
print("flutter/assets/Outfit-OFL.txt")
