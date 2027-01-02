"""Writes ../fixtures/symbols.json: symbols made by segno, an encoder by other people, and what they say.

    pip install segno==1.6.6 && python3 symbols.py
"""

import base64
import json
import pathlib
import random

import segno
from segno import consts

OUT = pathlib.Path(__file__).resolve().parent.parent / "fixtures" / "symbols.json"
LEVELS = {"L": consts.ERROR_LEVEL_L, "M": consts.ERROR_LEVEL_M, "Q": consts.ERROR_LEVEL_Q, "H": consts.ERROR_LEVEL_H}
rng = random.Random(18004)


def grid(qr):
    """The modules row by row, eight in a byte."""
    bits = "".join("1" if m else "0" for row in qr.matrix for m in row)
    bits += "0" * (-len(bits) % 8)
    return base64.b64encode(int(bits, 2).to_bytes(len(bits) // 8, "big")).decode()


def entry(name, qr, text, **more):
    return {"name": name, "size": len(qr.matrix), "version": qr.version, "level": qr.error, "mask": qr.mask,
            "grid": grid(qr), "text": text, **more}


def words(length):
    alphabet = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 .,:;/?&=-_"
    return "".join(rng.choice(alphabet) for _ in range(length))


symbols = []
for version in range(1, 41):
    for level in LEVELS:
        # Fill the symbol, so that every block and every codeword counts.
        bits = consts.SYMBOL_CAPACITY[version][LEVELS[level]]
        room = (bits - 4 - (8 if version < 10 else 16)) // 8
        text = words(room)
        qr = segno.make(text, version=version, error=level, mode="byte", boost_error=False, micro=False)
        symbols.append(entry(f"version {version}-{level}", qr, text))
for mask in range(8):
    text = f"mask {mask}"
    symbols.append(entry(text, segno.make(text, version=3, mask=mask, micro=False), text))
for version in (1, 9, 10, 26, 27, 40):
    for text, mode in (("0123456789012", "numeric"), ("20270102", "numeric"), ("7", "numeric"),
                       ("HTTPS://BLOOD-LANG.ORG/ $%*+", "alphanumeric"), ("A", "alphanumeric"),
                       ("日本語の漢字点茗", "kanji"), ("你好，世界！啊齄", "hanzi"), ("plain bytes", "byte")):
        if version == 1 and len(text) > 20:
            text = text[:20]
        qr = segno.make(text, version=version, error="L", mode=mode, micro=False)
        symbols.append(entry(f"{mode} {text} in version {version}", qr, text))
for text, encoding, eci in (
    ("Grüße, 世界 🩸", "utf-8", False), ("Grüße, 世界 🩸", "utf-8", True),
    ("Café crème", "iso-8859-1", False), ("Café crème", "iso-8859-1", True),
    ("Привет, мир", "iso-8859-5", True), ("Привет, мир", "cp1251", True), ("Ωμέγα", "iso-8859-7", True),
    ("日本語テスト", "shift_jis", False), ("日本語テスト", "shift_jis", True), ("ｶﾀｶﾅ", "shift_jis", True),
    ("Grüße 世界", "utf-16-be", True),
):
    qr = segno.make(text, encoding=encoding, eci=eci, mode="byte", error="m", micro=False)
    symbols.append(entry(f"{text} as {encoding}{' with its number' if eci else ''}", qr, text,
                         bytes=base64.b64encode(text.encode(encoding)).decode()))
text = "One message in several symbols, which a reader has to put together again."
parts = segno.make_sequence(text, symbol_count=4, error="m")
for index, qr in enumerate(parts):
    symbols.append(entry(f"part {index}", qr, None, index=index, count=len(parts)))

OUT.parent.mkdir(exist_ok=True)
OUT.write_text("[\n" + ",\n".join(json.dumps(s, ensure_ascii=False) for s in symbols) + "\n]\n")
print(len(symbols), "symbols,", OUT.stat().st_size, "bytes")
