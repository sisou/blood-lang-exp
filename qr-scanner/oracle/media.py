"""Writes the pictures in ../fixtures that the tests of the command line program read.

    pip install segno==1.6.6 pillow numpy && python3 media.py
"""

import pathlib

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
