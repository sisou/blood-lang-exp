"""Writes the pictures and the video in ../fixtures that the tests of the command line program and the page read.

    pip install segno==1.6.6 pillow==13.0.0 numpy && python3 media.py     # needs ffmpeg too
"""

import pathlib
import subprocess

import numpy as np
import segno
from PIL import Image

OUT = pathlib.Path(__file__).resolve().parent.parent / "fixtures"


def symbol(text):
    """A symbol with its margin in 116 by 116 pixels, with 0 for dark."""
    modules = np.array([list(row) for row in segno.make(text, version=1, micro=False).matrix], np.uint8)
    return np.kron(np.pad(1 - modules, 4, constant_values=1) * 255, np.ones((4, 4), np.uint8))


def save(name, picture, **options):
    picture.save(OUT / name, optimize=True, **options)


blank = np.full((116, 116), 255, np.uint8)
save("hello.png", Image.fromarray(symbol("hello")))
save("escape.png", Image.fromarray(symbol("a\x1b[1mb\tc\nd")))
save("blank.png", Image.fromarray(blank))
# Only what is dark is drawn, and then only what is light. Everything else is transparent.
hello = symbol("hello")
save("dark.png", Image.fromarray(np.dstack([blank * 0, 255 - hello])))
save("light.png", Image.fromarray(np.dstack([blank, hello])))
# The codes come one after the other, and then both at once.
frames = [Image.fromarray(np.hstack(pair)) for pair in
          [(blank, blank), (symbol("one"), blank), (blank, symbol("two")), (symbol("one"), symbol("two"))]]
save("slides.gif", frames[0], save_all=True, append_images=frames[1:], duration=[100, 250, 50, 1000])
save("still.gif", frames[1])

# A second of video in which a symbol wanders over a gray picture. It says the same as "mask 4" of symbols.py.
modules = np.array([list(row) for row in segno.make("mask 4", micro=False).matrix], np.uint8)
symbol_4 = np.kron(np.pad(1 - modules, 4, constant_values=1) * 255, np.ones((6, 6), np.uint8))
video = bytearray()
for i in range(25):
    frame = np.full((480, 640, 3), (0x77, 0x88, 0x99), np.uint8)
    y, x = 100 + i * 2, 100 + i * 5
    frame[y:y + symbol_4.shape[0], x:x + symbol_4.shape[1]] = symbol_4[:, :, None]
    video += frame.tobytes()
subprocess.run(
    ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "640x480", "-r", "25", "-i", "-",
     "-c:v", "libvpx", "-b:v", "300k", "-pix_fmt", "yuv420p", "-fflags", "+bitexact", "-flags:v", "+bitexact",
     OUT / "wander.webm"], input=video, check=True)
