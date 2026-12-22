"""Generates the PNG fixtures of the reel image tests with the standard
library alone: the PNG chunks are built by hand with struct and zlib.

Run from this directory:

    python3 -I gen_images.py

It writes:

- red-blue-4x2.png — 4x2 pixels, the left half red, the right half blue,
  fully opaque. The tests probe exact colors, so the pixels must be these.
- logo.png — 48x48 pixels, a round badge: an accent-blue disc with a white
  hub, fully opaque inside its circle and transparent around it. The logo
  the basic timeline places next to its title.
- gray-2x2.png — 2x2 pixels of uniform gray 128. Not a fixture itself: it is
  the source of the committed gray-2x2.jpg (see README.md for the recipe and
  the checksums), so the script removes it after writing the JPEG note's
  inputs. Kept on disk only until the JPEG is (re)made.
"""

import os
import struct
import zlib

WIDTH_RED_BLUE = 4
HEIGHT_RED_BLUE = 2
RED = (255, 0, 0)
BLUE = (0, 0, 255)

WIDTH_GRAY = 2
HEIGHT_GRAY = 2
GRAY = (128, 128, 128)

WIDTH_LOGO = 48
HEIGHT_LOGO = 48
ACCENT = (30, 144, 255)
WHITE = (255, 255, 255)
HUB_RADIUS = 8.0
DISC_RADIUS = 22.0


def chunk(kind: bytes, data: bytes) -> bytes:
    return (
        struct.pack(">I", len(data))
        + kind
        + data
        + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    )


def write_png(path: str, width: int, height: int, pixel) -> None:
    """Writes an 8-bit PNG; pixel(x, y) gives the bytes of one pixel — three
    for truecolor, four for truecolor with alpha."""
    channels = len(pixel(0, 0))
    color_type = 6 if channels == 4 else 2
    ihdr = struct.pack(">IIBBBBB", width, height, 8, color_type, 0, 0, 0)
    raw = bytearray()
    for y in range(height):
        raw.append(0)  # filter: none
        for x in range(width):
            raw.extend(pixel(x, y))
    body = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )
    with open(path, "wb") as out:
        out.write(body)


def red_or_blue(x: int, _y: int) -> tuple:
    return RED if x < WIDTH_RED_BLUE // 2 else BLUE


def gray(_x: int, _y: int) -> tuple:
    return GRAY


def logo(x: int, y: int) -> tuple:
    """The badge: white inside the hub radius, accent blue out to the disc
    radius, transparent outside it."""
    center = (WIDTH_LOGO - 1) / 2.0
    distance = ((x - center) ** 2 + (y - center) ** 2) ** 0.5
    if distance <= HUB_RADIUS:
        return WHITE + (255,)
    if distance <= DISC_RADIUS:
        return ACCENT + (255,)
    return (0, 0, 0, 0)


def main() -> None:
    here = os.path.dirname(os.path.abspath(__file__))
    write_png(
        os.path.join(here, "red-blue-4x2.png"),
        WIDTH_RED_BLUE,
        HEIGHT_RED_BLUE,
        red_or_blue,
    )
    write_png(
        os.path.join(here, "logo.png"),
        WIDTH_LOGO,
        HEIGHT_LOGO,
        logo,
    )
    gray_png = os.path.join(here, "gray-2x2.png")
    write_png(gray_png, WIDTH_GRAY, HEIGHT_GRAY, gray)
    print("wrote red-blue-4x2.png, logo.png and gray-2x2.png")
    print("gray-2x2.png is the source of the committed gray-2x2.jpg;")
    print("see README.md for the conversion and the checksums.")


if __name__ == "__main__":
    main()
