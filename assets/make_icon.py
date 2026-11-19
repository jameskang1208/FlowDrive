"""Generate the FlowDrive icons.

  assets/icon.png        1024x1024 app icon master (macOS grid: 824 px body, soft shadow)
  src-tauri/icons/tray.png  44x44 monochrome template for the menu bar / tray
  src-tauri/icons/tray-windows.png  32x32 colour tray icon (Windows taskbar, light or dark)

    python3 assets/make_icon.py && pnpm tauri icon assets/icon.png -o src-tauri/icons

Motif: a cloud linked to a drive — remote storage that behaves like a local disk.
Rendered at 4x and downsampled for clean anti-aliasing.
"""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
SS = 4
S = 1024 * SS
BODY = (100 * SS, 100 * SS, 924 * SS, 924 * SS)
RADIUS = 185 * SS


def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(len(a)))


def gradient(size, stops):
    """Diagonal multi-stop gradient."""
    small = Image.new("RGBA", (256, 256))
    px = small.load()
    for y in range(256):
        for x in range(256):
            t = (x * 0.45 + y * 0.55) / 255
            for (p0, c0), (p1, c1) in zip(stops, stops[1:]):
                if p0 <= t <= p1:
                    px[x, y] = lerp(c0, c1, (t - p0) / (p1 - p0))
                    break
    return small.resize(size, Image.BICUBIC)


def mask_of(draw_fn):
    m = Image.new("L", (S, S), 0)
    draw_fn(ImageDraw.Draw(m))
    return m


def cloud(d, cx, cy, w, fill):
    """Cloud built from circles over a flat base, width w centred at (cx, cy)."""
    h = w * 0.5
    base_top = cy
    r_small, r_big, r_mid = w * 0.20, w * 0.27, w * 0.22
    d.rounded_rectangle((cx - w / 2, base_top - h * 0.05, cx + w / 2, base_top + h * 0.42), radius=h * 0.23, fill=fill)
    for (ox, oy, r) in ((-w * 0.27, -0.03 * w, r_small), (w * 0.02, -w * 0.10, r_big), (w * 0.28, -0.04 * w, r_mid)):
        d.ellipse((cx + ox - r, base_top + oy - r, cx + ox + r, base_top + oy + r), fill=fill)


def app_icon():
    canvas = Image.new("RGBA", (S, S), (0, 0, 0, 0))

    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle(
        (BODY[0], BODY[1] + 18 * SS, BODY[2], BODY[3] + 18 * SS), radius=RADIUS, fill=(8, 22, 70, 120)
    )
    canvas.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(22 * SS)))

    body_mask = mask_of(lambda d: d.rounded_rectangle(BODY, radius=RADIUS, fill=255))
    body = gradient((S, S), [(0.0, (30, 58, 160, 255)), (0.55, (37, 99, 235, 255)), (1.0, (34, 197, 238, 255))])
    canvas.paste(body, (0, 0), body_mask)

    # Soft top highlight.
    hl = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(hl).ellipse((40 * SS, -420 * SS, 984 * SS, 430 * SS), fill=(255, 255, 255, 26))
    hl_masked = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    hl_masked.paste(hl, (0, 0), body_mask)
    canvas.alpha_composite(hl_masked)

    fg = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(fg)
    white = (255, 255, 255, 255)

    # Cloud (top).
    cloud(d, 512 * SS, 365 * SS, 440 * SS, white)

    # Link between cloud and drive: two dots + bar, like a data stream.
    for y in (535, 580):
        d.rounded_rectangle((497 * SS, y * SS, 527 * SS, (y + 26) * SS), radius=13 * SS, fill=(255, 255, 255, 230))

    # Drive (bottom).
    drive = (232 * SS, 628 * SS, 792 * SS, 800 * SS)
    d.rounded_rectangle(drive, radius=48 * SS, fill=white)
    fg_canvas = fg
    canvas.alpha_composite(fg_canvas)

    # Details on the drive, in body colours.
    det = ImageDraw.Draw(canvas)
    for i, x in enumerate((300, 350, 400)):
        det.rounded_rectangle((x * SS, 694 * SS, (x + 26) * SS, 734 * SS), radius=8 * SS, fill=(37, 99, 235, 255) if i < 2 else (147, 197, 253, 255))
    det.ellipse((700 * SS, 694 * SS, 740 * SS, 734 * SS), fill=(34, 197, 94, 255))

    out = canvas.resize((1024, 1024), Image.LANCZOS)
    out.save(ROOT / "assets" / "icon.png")


def tray_icon():
    n = 44 * 8
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    k = n / 44
    black = (0, 0, 0, 255)
    cloud(d, 22 * k, 13.5 * k, 26 * k, black)
    d.rounded_rectangle((20.5 * k, 22.5 * k, 23.5 * k, 26.5 * k), radius=1.5 * k, fill=black)
    d.rounded_rectangle((6 * k, 28 * k, 38 * k, 39 * k), radius=3.5 * k, fill=black)
    # Punch out LED so it reads as a drive.
    d.ellipse((31 * k, 31.5 * k, 35 * k, 35.5 * k), fill=(0, 0, 0, 0))
    img.resize((44, 44), Image.LANCZOS).save(ROOT / "src-tauri" / "icons" / "tray.png")


def tray_icon_windows():
    """The app icon scaled down: a template icon is invisible on a dark taskbar."""
    src = Image.open(ROOT / "assets" / "icon.png").convert("RGBA")
    # Crop the transparent margin/shadow around the body so the icon fills the slot.
    body = src.crop((96, 96, 928, 928))
    body.resize((32, 32), Image.LANCZOS).save(ROOT / "src-tauri" / "icons" / "tray-windows.png")


if __name__ == "__main__":
    (ROOT / "src-tauri" / "icons").mkdir(parents=True, exist_ok=True)
    app_icon()
    tray_icon()
    tray_icon_windows()
    print("icons written")
