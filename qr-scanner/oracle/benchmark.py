"""Counts how many symbols the scanner reads, next to two other scanners on the same pictures.

    pip install segno==1.6.6 zxing-cpp==3.2.3 opencv-python-headless==5.1.0.95 pillow numpy
    git clone --depth 1 https://github.com/zxing/zxing /tmp/zxing
    ../build.sh && python3 benchmark.py --photos /tmp/zxing/core/src/test/resources/blackbox

The photos are ZXing's own test pictures, upright and turned by 90, 180 and 270 degrees. The other pictures are drawn
here, the same ones for each --seed: symbols of segno that are made hard to read in one way each.
"""

import argparse
import collections
import concurrent.futures
import json
import pathlib
import random
import string
import subprocess
import sys
import tempfile

import cv2
import numpy as np
import segno

HERE = pathlib.Path(__file__).resolve().parent


# ── Pictures ───────────────────────────────────────────────────────────────────────────────────

def words(rng, length):
    return "".join(rng.choice(string.ascii_letters + string.digits + "-._~/:?") for _ in range(length))


def symbol(rng, scale, version=None, level=None, border=4, text=None):
    """A symbol as an array with 0 for dark, and its text."""
    version = version or rng.randint(1, 8)
    level = level or rng.choice("LMQH")
    while text is None:
        candidate = words(rng, rng.randint(5, 25 * version))
        try:
            qr = segno.make(candidate, version=version, error=level, micro=False, boost_error=False)
            text = candidate
        except segno.DataOverflowError:
            continue
    modules = np.array([list(row) for row in qr.matrix], np.uint8)
    picture = np.pad(1 - modules, border, constant_values=1) * 255
    return np.kron(picture, np.ones((scale, scale), np.uint8)), text


def canvas(rng, w=800, h=600, shade=None):
    shade = rng.randint(150, 235) if shade is None else shade
    return np.full((h, w), shade, np.uint8)


def warp(back, picture, corners):
    """Draws the picture into the quadrilateral."""
    h, w = picture.shape
    source = np.float32([[0, 0], [w, 0], [w, h], [0, h]])
    matrix = cv2.getPerspectiveTransform(source, np.float32(corners))
    size = (back.shape[1], back.shape[0])
    # Draw it large and scale down, like a lens does, so that fine lines blur instead of vanishing.
    k = 4
    matrix = np.diag([k, k, 1.0]) @ matrix
    big = (size[0] * k, size[1] * k)
    drawn = cv2.warpPerspective(picture, matrix, big, flags=cv2.INTER_LINEAR)
    mask = cv2.warpPerspective(np.full_like(picture, 255), matrix, big, flags=cv2.INTER_LINEAR)
    drawn = cv2.resize(drawn, size, interpolation=cv2.INTER_AREA).astype(float)
    mask = cv2.resize(mask, size, interpolation=cv2.INTER_AREA).astype(float) / 255
    return (back * (1 - mask) + np.minimum(drawn, 255 * mask)).clip(0, 255).astype(np.uint8)


def square(rng, side, w, h, angle=None):
    """The corners of a turned square somewhere in the picture."""
    angle = rng.uniform(0, 360) if angle is None else angle
    a = np.radians(angle)
    reach = side * (abs(np.cos(a)) + abs(np.sin(a))) / 2
    cx = rng.uniform(reach, w - reach) if w > 2 * reach else w / 2
    cy = rng.uniform(reach, h - reach) if h > 2 * reach else h / 2
    turn = np.array([[np.cos(a), np.sin(a)], [-np.sin(a), np.cos(a)]])
    half = np.array([[-1, -1], [1, -1], [1, 1], [-1, 1]]) * side / 2
    return half @ turn + [cx, cy]


def tilted(rng, side, w, h, strength):
    """Like `square`, but seen at an angle."""
    corners = square(rng, side, w, h)
    for i in range(4):
        corners[i] += (corners.mean(axis=0) - corners[i]) * rng.uniform(0, strength)
    return corners


def placed(rng, side=None, version=None, level=None, tilt=0.0, w=800, h=600, **more):
    picture, text = symbol(rng, 8, version, level, **more)
    side = side or rng.randint(150, 480)
    return warp(canvas(rng, w, h), picture, tilted(rng, side, w, h, tilt)), [text]


def noisy(rng, picture, sigma):
    noise = np.random.default_rng(rng.randrange(2 ** 32)).normal(0, sigma, picture.shape)
    return (picture + noise).clip(0, 255).astype(np.uint8)


def clean(rng):
    picture, text = symbol(rng, rng.randint(1, 6))
    return picture, [text]


def turned(rng):
    return placed(rng)


def perspective(rng):
    return placed(rng, tilt=0.45)


def small(rng):
    version = rng.randint(1, 6)
    return placed(rng, side=(version * 4 + 25) * rng.uniform(1.8, 2.8), version=version, w=400, h=300)


def blurred(rng):
    picture, texts = placed(rng, side=rng.randint(200, 500), version=rng.randint(1, 6))
    return cv2.GaussianBlur(picture, (0, 0), rng.uniform(1.5, 4)), texts


def moving(rng):
    picture, texts = placed(rng, side=rng.randint(250, 500), version=rng.randint(1, 5))
    length = rng.randint(5, 14)
    kernel = np.zeros((length, length), np.float32)
    kernel[length // 2, :] = 1
    turn = cv2.getRotationMatrix2D((length / 2 - 0.5, length / 2 - 0.5), rng.uniform(0, 180), 1)
    kernel = cv2.warpAffine(kernel, turn, (length, length))
    return cv2.filter2D(picture, -1, kernel / kernel.sum()), texts


def grainy(rng):
    picture, texts = placed(rng, tilt=0.15)
    return noisy(rng, picture, rng.uniform(20, 60)), texts


def faint(rng):
    picture, texts = placed(rng, tilt=0.15)
    low = rng.randint(20, 160)
    return noisy(rng, low + picture.astype(float) * rng.uniform(0.12, 0.3), 3), texts


def close(rng):
    """Like `faint` and `grainy` together, in a picture with many pixels for each module."""
    picture, texts = placed(rng, side=rng.randint(600, 1000), version=rng.randint(1, 5), tilt=0.15, w=1600, h=1200)
    low = rng.randint(60, 120)
    return noisy(rng, low + picture.astype(float) * rng.uniform(0.15, 0.3), rng.uniform(25, 45)), texts


def shaded(rng):
    """A shadow with a sharp edge and light that falls off."""
    picture, texts = placed(rng, side=rng.randint(250, 480), tilt=0.15)
    h, w = picture.shape
    y, x = np.mgrid[0:h, 0:w]
    a = rng.uniform(0, 2 * np.pi)
    across = (x - w / 2) * np.cos(a) + (y - h / 2) * np.sin(a)
    light = 0.65 + 0.35 * across / 500
    light = np.where(across + rng.uniform(-60, 60) > 0, light, light * rng.uniform(0.35, 0.6))
    return noisy(rng, picture * cv2.GaussianBlur(light, (0, 0), 3), 4), texts


def large(rng):
    """Many modules."""
    version = rng.randint(15, 40)
    side = int((version * 4 + 25) * rng.uniform(3.5, 6))
    return placed(rng, side=side, version=version, tilt=0.12, w=int(side * 1.5), h=int(side * 1.45))


def inverted(rng):
    picture, texts = placed(rng, tilt=0.15)
    return 255 - picture, texts


def mirrored(rng):
    picture, texts = placed(rng, tilt=0.15)
    return picture[:, ::-1].copy(), texts


def damaged(rng):
    """A logo in the middle or dirt."""
    version = rng.randint(3, 8)
    picture, text = symbol(rng, 8, version, "H")
    size = picture.shape[0]
    if rng.random() < 0.5:
        half = int((version * 4 + 17) * 8 * rng.uniform(0.11, 0.15))
        picture[size // 2 - half:size // 2 + half, size // 2 - half:size // 2 + half] = rng.randint(0, 255)
    else:
        for _ in range(rng.randint(3, 8)):
            x, y = rng.randint(90, size - 40), rng.randint(90, size - 40)
            cv2.circle(picture, (x, y), rng.randint(8, 20), rng.randint(0, 255), -1)
    return warp(canvas(rng), picture, tilted(rng, rng.randint(250, 480), 800, 600, 0.15)), [text]


def hidden(rng):
    """With a thumb or a sticker on one corner."""
    version = rng.randint(2, 8)
    picture, text = symbol(rng, 8, version, "H")
    size = picture.shape[0]
    x, y = rng.choice([(0, 0), (size, 0), (0, size)])
    cv2.circle(picture, (x, y), rng.randint(70, 95), rng.randint(0, 255), -1)
    return warp(canvas(rng), picture, tilted(rng, rng.randint(250, 480), 800, 600, 0.15)), [text]


def crowded(rng):
    """Among text, lines and squares."""
    picture = canvas(rng)
    for _ in range(60):
        at = (rng.randint(-50, 750), rng.randint(0, 600))
        shade = rng.randint(0, 120)
        kind = rng.randrange(4)
        if kind == 0:
            cv2.putText(picture, words(rng, 12), at, rng.randrange(8), rng.uniform(0.4, 1.5), shade, rng.randint(1, 3))
        elif kind == 1:
            cv2.line(picture, at, (rng.randint(0, 800), rng.randint(0, 600)), shade, rng.randint(1, 4))
        elif kind == 2:
            side = rng.randint(10, 70)
            cv2.rectangle(picture, at, (at[0] + side, at[1] + side), shade, rng.choice([-1, 2, 5]))
        else:
            # Something that looks like a finder pattern.
            unit = rng.randint(2, 7)
            for reach, tone in ((7, shade), (5, 230), (3, shade)):
                off = (7 - reach) * unit // 2
                cv2.rectangle(picture, (at[0] + off, at[1] + off),
                              (at[0] + off + reach * unit, at[1] + off + reach * unit), tone, -1)
    drawn, text = symbol(rng, 8)
    return warp(picture, drawn, tilted(rng, rng.randint(180, 400), 800, 600, 0.2)), [text]


def several(rng):
    picture = canvas(rng, 1200, 900)
    texts = []
    for i in range(rng.randint(2, 6)):
        drawn, text = symbol(rng, 8, rng.randint(1, 5))
        corners = tilted(rng, rng.randint(150, 270), 400, 450, 0.15) + [i % 3 * 400, i // 3 * 450]
        picture = warp(picture, drawn, corners)
        texts.append(text)
    return picture, texts


def bent(rng):
    """Around a bottle."""
    picture, text = symbol(rng, 10, rng.randint(1, 7))
    size = picture.shape[0]
    radius = size * rng.uniform(0.62, 1.2)
    y, x = np.mgrid[0:size, 0:size].astype(np.float32)
    flat = radius * np.arcsin(np.clip((x - size / 2) / radius, -1, 1)) + size / 2
    sag = (np.cos((flat - size / 2) / radius) - 1) * size * rng.uniform(0, 0.15)
    picture = cv2.remap(picture, flat.astype(np.float32), (y + sag).astype(np.float32), cv2.INTER_LINEAR,
                        borderValue=255)
    return warp(canvas(rng), picture, square(rng, rng.randint(250, 480), 800, 600)), [text]


def dotted(rng):
    """Round modules, as some generators draw them."""
    return dots(rng, lambda out, x, y: out.__setitem__(
        (slice(y * 12, y * 12 + 84), slice(x * 12, x * 12 + 84)), np.kron(FINDER, np.ones((12, 12), np.uint8))))


def rounded(rng):
    """Like `dotted`, and the finder patterns are circles too."""
    def finder(out, x, y):
        for reach, tone in ((7, 0), (5, 255), (3, 0)):
            cv2.circle(out, (x * 12 + 42, y * 12 + 42), reach * 6, tone, -1, cv2.LINE_AA)
    return dots(rng, finder)


FINDER = np.array([[255 * (max(abs(x), abs(y)) == 2) for x in range(-3, 4)] for y in range(-3, 4)], np.uint8)


def dots(rng, draw_finder):
    version = rng.randint(1, 6)
    picture, text = symbol(rng, 1, version, rng.choice("MQH"))
    size = picture.shape[0]
    out = np.full((size * 12, size * 12), 255, np.uint8)
    finders = [(4, 4), (size - 11, 4), (4, size - 11)]
    for y, x in np.argwhere(picture == 0):
        if not any(a <= x < a + 7 and b <= y < b + 7 for a, b in finders):
            cv2.circle(out, (int(x) * 12 + 6, int(y) * 12 + 6), 5, 0, -1, cv2.LINE_AA)
    for a, b in finders:
        draw_finder(out, a, b)
    return warp(canvas(rng), out, tilted(rng, rng.randint(200, 480), 800, 600, 0.15)), [text]


def compressed(rng):
    picture, texts = placed(rng, side=rng.randint(130, 300), version=rng.randint(1, 6), tilt=0.15, w=480, h=360)
    data = cv2.imencode(".jpg", picture, [cv2.IMWRITE_JPEG_QUALITY, rng.randint(6, 15)])[1]
    return cv2.imdecode(data, cv2.IMREAD_GRAYSCALE), texts


def empty(rng):
    """Nothing to find: the other pictures without their symbol, or noise."""
    if rng.random() < 0.3:
        return noisy(rng, canvas(rng, 400, 300, 128), 90), []
    picture = canvas(rng)
    for _ in range(40):
        unit = rng.randint(2, 7)
        at = (rng.randint(0, 740), rng.randint(0, 540))
        for reach, tone in ((7, 20), (5, 230), (3, 20)):
            off = (7 - reach) * unit // 2
            cv2.rectangle(picture, (at[0] + off, at[1] + off),
                          (at[0] + off + reach * unit, at[1] + off + reach * unit), tone, -1)
    return picture, []


KINDS = [clean, turned, perspective, small, blurred, moving, grainy, faint, close, shaded, large, inverted, mirrored, damaged,
         hidden, crowded, several, bent, dotted, rounded, compressed, empty]


# ── Scanners ───────────────────────────────────────────────────────────────────────────────────

def ours(program, files):
    """The texts in each file."""
    found = collections.defaultdict(list)
    for at in range(0, len(files), 200):
        run = subprocess.run([program, "--json", *files[at:at + 200]], capture_output=True, text=True)
        if run.returncode not in (0, 1):
            sys.exit(f"{program} ended with {run.returncode}: {run.stderr[-2000:]}")
        for line in run.stdout.splitlines():
            code = json.loads(line)
            found[code["file"]].append(code["text"])
    return [found[f] for f in files]


def zxing_cpp(files):
    import zxingcpp
    return [[b.text for b in zxingcpp.read_barcodes(cv2.imread(f, cv2.IMREAD_GRAYSCALE),
                                                    formats=zxingcpp.BarcodeFormat.QRCode,
                                                    text_mode=zxingcpp.TextMode.Plain)] for f in files]


def opencv(files):
    detector = cv2.QRCodeDetector()
    out = []
    for f in files:
        try:
            _, texts, _, _ = detector.detectAndDecodeMulti(cv2.imread(f, cv2.IMREAD_GRAYSCALE))
            out.append([t for t in texts if t])
        except (cv2.error, UnicodeDecodeError):
            out.append([])
    return out


# ── Scores ─────────────────────────────────────────────────────────────────────────────────────

def drawn_set(folder, kind, count, seed):
    files, truth = [], []
    for i in range(count):
        picture, texts = kind(random.Random(f"{seed} {kind.__name__} {i}"))
        path = folder / f"{kind.__name__}-{i:03}.png"
        cv2.imwrite(str(path), picture)
        files.append(path.name)
        truth.append(texts)
    return files, truth


# Where the texts that ZXing expects are wrong: "photograph" instead of "photography", and a symbol inside another, of
# which it only expects the outer one.
CORRECTED = {
    (2, "13"): ["The 2005 USGS aerial photography of the Washington Monument is censored."],
    (2, "16"): ["[外側QRコード]\n \n*ﾀﾞﾌﾞﾙQR*\nhttp://d-qr.net/ex/", "[内側QRコード]\n\n*ダブルQR*\nhttp://d-qr.net/ex/"],
}


def photo_set(folder, photos, number, degrees):
    files, truth = [], []
    for p in sorted((photos / f"qrcode-{number}").iterdir()):
        if p.suffix not in (".png", ".jpg", ".jpeg", ".gif"):
            continue
        path = folder / f"photo-{number}-{degrees}-{p.stem}.png"
        cv2.imwrite(str(path), np.rot90(cv2.imread(str(p)), -degrees // 90))
        files.append(path.name)
        truth.append(CORRECTED.get((number, p.stem)) or [p.with_suffix(".txt").read_text(encoding="utf-8")])
    return files, truth


def score(results, truth):
    """How many texts were found, and how many wrong ones."""
    right = wrong = 0
    for got, want in zip(results, truth):
        normal = lambda t: t.replace("\r\n", "\n").strip()
        left = [normal(t) for t in want]
        for text in map(normal, got):
            if text in left:
                left.remove(text)
                right += 1
            elif text not in map(normal, want):
                wrong += 1
    return right, wrong


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--program", default=str(HERE.parent / "qr-scanner"))
    parser.add_argument("--photos", type=pathlib.Path, help="ZXing's folder with test pictures")
    parser.add_argument("--count", type=int, default=50, help="pictures of each other kind")
    parser.add_argument("--seed", default="1")
    parser.add_argument("--only", nargs="*", help="kinds of pictures, such as blurred or photos")
    parser.add_argument("--keep", type=pathlib.Path, help="leave the pictures in this folder, and use them again next time")
    parser.add_argument("--alone", action="store_true", help="don't run the other scanners")
    parser.add_argument("--misses", action="store_true", help="name the pictures with a symbol that wasn't read")
    args = parser.parse_args()
    # For each row of the table, the name of the folder for its pictures, and how they are made.
    jobs = {kind.__name__: (f"{kind.__name__}, {args.count}, seed {args.seed}", drawn_set, kind, args.count, args.seed)
            for kind in KINDS}
    if args.photos:
        jobs |= {(name := f"photos {n}, {d}°"): (name, photo_set, args.photos, n, d)
                 for n in range(1, 7) for d in range(0, 360, 90)}
    if args.only:
        jobs = {name: job for name, job in jobs.items() if name.split()[0] in args.only}
    names = ["ours"] if args.alone else ["ours", "zxing-cpp", "opencv"]
    totals = collections.Counter()
    print(f"{'':16}{'symbols':>8}" + "".join(f"{name:>14}" for name in names) + "   found (+wrong)")
    with tempfile.TemporaryDirectory() as temporary, concurrent.futures.ProcessPoolExecutor() as pool:
        keep = args.keep or pathlib.Path(temporary)
        running = {name: pool.submit(measure, args.program, names, keep / folder, *job)
                   for name, (folder, *job) in jobs.items()}
        for name, job in running.items():
            symbols, scores, missed = job.result()
            totals["symbols"] += symbols
            line = f"{name:16}{symbols:8}"
            for scanner, (right, wrong) in zip(names, scores):
                totals[scanner] += right
                totals[scanner + " wrong"] += wrong
                line += f"{right:>14}" if not wrong else f"{f'{right} (+{wrong})':>14}"
            print(line + ("".join(f"\n    {m}" for m in missed) if args.misses else ""), flush=True)
    print(f"{'all':16}{totals['symbols']:8}" + "".join(
        f"{f'{totals[s]} (+{wrong})' if (wrong := totals[s + ' wrong']) else totals[s]:>14}" for s in names))


def measure(program, names, folder, make, *details):
    """Makes a set of pictures, unless it's there already, and lets each scanner read it. Returns the number of symbols,
    the scores, and the files that we missed something in."""
    cv2.setNumThreads(1)
    known = folder / "truth.json"
    if not known.exists():
        folder.mkdir(parents=True, exist_ok=True)
        known.write_text(json.dumps(make(folder, *details)))
    files, truth = json.loads(known.read_text())
    files = [str(folder / f) for f in files]
    scanners = {"ours": lambda: ours(program, files), "zxing-cpp": lambda: zxing_cpp(files), "opencv": lambda: opencv(files)}
    results = {name: scanners[name]() for name in names}
    missed = [f for f, got, want in zip(files, results["ours"], truth) if score([got], [want]) != (len(want), 0)]
    return sum(map(len, truth)), [score(results[name], truth) for name in names], missed


if __name__ == "__main__":
    main()
