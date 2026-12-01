import math
import struct
import wave
import zlib
from PIL import Image, ImageDraw

BASE = 512
FG = (242, 242, 242)
BG = (18, 18, 19)


def make_icon(size: int) -> Image.Image:
    img = Image.new("RGBA", (BASE, BASE), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rectangle((0, 0, BASE, BASE), fill=BG + (255,))
    d.rectangle((136, 150, 192, 362), fill=FG + (255,))
    d.rectangle((320, 150, 376, 362), fill=FG + (255,))
    d.polygon([(164, 150), (216, 150), (308, 330), (256, 330)], fill=FG + (255,))
    d.polygon([(296, 150), (348, 150), (256, 330), (204, 330)], fill=FG + (255,))
    return img.resize((size, size), Image.LANCZOS)


def write_icns(path: str, icons: dict):
    chunks = b""
    for chunk_type, data in icons.items():
        chunks += chunk_type.encode() + struct.pack(">I", len(data) + 8) + data
    blob = b"icns" + struct.pack(">I", len(chunks) + 8) + chunks
    with open(path, "wb") as f:
        f.write(blob)


def write_ico(path: str, pngs: list):
    header = struct.pack("<HHH", 0, 1, len(pngs))
    offset = 6 + 16 * len(pngs)
    entries = b""
    body = b""
    for size, data in pngs:
        entries += struct.pack(
            "<BBBBHHII",
            size % 256, size % 256, 0, 0, 1, 32, len(data), offset,
        )
        body += data
        offset += len(data)
    with open(path, "wb") as f:
        f.write(header + entries + body)


def make_chime(path: str):
    sr = 44100
    dur = 0.55
    n = int(sr * dur)
    left = [0.0] * n
    right = [0.0] * n
    notes = [
        (1318.51, 0.0, 0.42, 0.50),
        (1975.53, 0.07, 0.38, 0.34),
        (2637.02, 0.07, 0.24, 0.14),
    ]
    for freq, start, decay, gain in notes:
        s0 = int(start * sr)
        for i in range(s0, n):
            t = (i - s0) / sr
            env = math.exp(-t / (decay * 0.4)) * (1 - math.exp(-t / 0.004))
            v = math.sin(2 * math.pi * freq * t) * env * gain
            wobble = 0.5 + 0.5 * math.sin(2 * math.pi * 1.2 * t)
            left[i] += v * (0.65 + 0.35 * wobble)
            right[i] += v * (0.35 + 0.65 * wobble)
    peak = max(max(abs(v) for v in left), max(abs(v) for v in right))
    norm = 0.82 / peak if peak > 0 else 1.0
    with wave.open(path, "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(sr)
        frames = bytearray()
        for i in range(n):
            for ch, buf in enumerate((left, right)):
                v = max(-1.0, min(1.0, buf[i] * norm))
                frames += struct.pack("<h", int(v * 32767))
        w.writeframes(bytes(frames))


def png_bytes(img: Image.Image) -> bytes:
    import io
    b = io.BytesIO()
    img.save(b, "PNG", optimize=True)
    return b.getvalue()


def main():
    import os
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    icons_dir = os.path.join(root, "src-tauri", "icons")
    res_dir = os.path.join(root, "src-tauri", "resources")
    os.makedirs(icons_dir, exist_ok=True)
    os.makedirs(res_dir, exist_ok=True)

    i32 = make_icon(32)
    i128 = make_icon(128)
    i256 = make_icon(256)
    i512 = make_icon(512)

    i32.save(os.path.join(icons_dir, "32x32.png"))
    i128.save(os.path.join(icons_dir, "128x128.png"))
    i256.save(os.path.join(icons_dir, "128x128@2x.png"))
    i512.save(os.path.join(icons_dir, "icon.png"))
    write_ico(os.path.join(icons_dir, "icon.ico"), [
        (16, png_bytes(make_icon(16))),
        (32, png_bytes(i32)),
        (48, png_bytes(make_icon(48))),
        (64, png_bytes(make_icon(64))),
        (128, png_bytes(i128)),
        (256, png_bytes(i256)),
    ])
    write_icns(os.path.join(icons_dir, "icon.icns"), {
        "ic07": png_bytes(i128),
        "ic08": png_bytes(i256),
        "ic09": png_bytes(i512),
    })

    make_chime(os.path.join(res_dir, "chime.wav"))
    print("assets written")


if __name__ == "__main__":
    main()
