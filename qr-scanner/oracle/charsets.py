"""Writes ../code/charsets.blood from Python's own character sets: `python3 charsets.py`."""

import pathlib

OUT = pathlib.Path(__file__).resolve().parent.parent / "code" / "charsets.blood"

# The order of the rows. Part 12 of ISO/IEC 8859 was never made, and its row stays empty.
ROWS = [f"iso8859_{n}" if n != 12 else None for n in range(1, 17)] + [
    "cp437", "cp1250", "cp1251", "cp1252", "cp1256",
]


def character(raw, charset):
    try:
        text = raw.decode(charset)
    except UnicodeDecodeError:
        return 0
    return ord(text) if len(text) == 1 and ord(text) < 0x10000 else 0


def kanji(packed):
    lead, trail = divmod(packed, 0xC0)
    pair = (lead << 8) + trail + (0x8140 if lead < 0x1F else 0xC140)
    # Browsers read Shift JIS as Microsoft's code page 932, too. Its private characters have no meaning.
    value = character(pair.to_bytes(2, "big"), "cp932")
    return 0 if 0xE000 <= value < 0xF900 else value


def hanzi(packed):
    lead, trail = divmod(packed, 0x60)
    pair = (lead << 8) + trail + (0xA1A1 if lead < 0x0A else 0xA6A1)
    return character(pair.to_bytes(2, "big"), "gb2312") if pair < 0x10000 else 0


def numbers(values, indent):
    for at in range(0, len(values), 16):
        yield indent + " ".join(f"0x{v:04x}," for v in values[at:at + 16])


lines = [
    "/// Made by `oracle/charsets.py`: don't edit.",
    "namespace qr_scanner.code",
    "",
    "/// Rows of `HIGH_HALVES`. Those after `LATIN_1` are the other parts of ISO/IEC 8859.",
    "priv const LATIN_1: u64 = 0",
]
for name, row in [("CP437", "cp437")] + [(f"WINDOWS_{n}", f"cp{n}") for n in (1250, 1251, 1252, 1256)]:
    lines.append(f"priv const {name}: u64 = {ROWS.index(row)}")
lines += ["", "/// The characters for the bytes from 0x80 to 0xff.", f"priv const HIGH_HALVES: [[u16; 128]; {len(ROWS)}] = ["]
for row in ROWS:
    high = [character(bytes([b]), row) or 0xFFFD for b in range(0x80, 0x100)] if row else [0xFFFD] * 128
    lines += [f"    // {row or 'iso8859_12'}", "    [", *numbers(high, "        "), "    ],"]
lines.append("]")
# The last rows of Shift JIS, with rare kanji such as 髙, don't fit into 13 bits. Only bytes can hold them.
for name, unpack, what, size in (
    ("KANJI", kanji, "kanji in Shift JIS", 60 * 0xC0), ("HANZI", hanzi, "hanzi in GB 2312", 0x2000),
):
    lines += [
        "",
        f"/// The characters for {what} as they are packed into 13 bits, or 0.",
        f"priv const {name}: [u16; {size}] = [",
        *numbers([unpack(packed) for packed in range(size)], "    "),
        "]",
    ]
OUT.write_text("\n".join(lines) + "\n")
