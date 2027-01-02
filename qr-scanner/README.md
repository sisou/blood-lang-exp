# QR scanner

Finds and reads QR codes in pictures and videos. It is a command line program and a WebAssembly module of about 250 KB that reads the canvas a video is drawn to. All of it is written in Blood, from the pixels to the text, apart from a little JavaScript around the WebAssembly.

**Try it:** https://sisou.github.io/blood-lang-exp/qr-scanner/ scans with your camera, or a picture or video that you choose, drop or paste. Nothing leaves your device.

## On the command line

Install [Blood](https://blood-lang.org) 0.0.28, then:

```sh
./build.sh                              # makes ./qr-scanner and site/scanner.wasm
./qr-scanner photo.jpg                  # print what the codes say
./qr-scanner --json *.png clip.mp4      # also where they are, in a video when, and more
./qr-scanner --first clip.webm          # stop at the first code
./qr-scanner --all --step 10 clip.mkv   # every 10th frame, with all of its codes, not only new ones
ffmpeg -f v4l2 -i /dev/video0 -pix_fmt gray -f yuv4mpegpipe - | ./qr-scanner -   # a camera, live
```

PNG, JPEG, GIF, WebP, BMP, QOI, PPM, TGA, TIFF and YUV4MPEG2 (`.y4m`) are built in. For everything else, such as MP4, WebM or AVIF, it runs `ffmpeg`, which has to be installed, in version 4.4 or later. In a video, each code is printed once, when it is first seen. The exit status is 0 if there is a code, 1 if there is none, and 2 if something went wrong.

Each line of `--json` is an object:

- `file`, `text`, and `bytes`, the content as it is stored, in Base64.
- `corners`: `[x, y]` in pixels for the top left, top right, bottom right and bottom left of the symbol, which can be turned in the picture. They count in the picture as it is stored, even if a phone has noted that it should be turned. Only videos are turned first, by `ffmpeg`.
- `time` in seconds and `frame` from 0, in a video. What `ffmpeg` reads counts as a video, even a single picture. It hands over a steady number of frames per second, 60 at most, so if they come irregularly in the file, go by the time.
- `version` (1 to 40, for the size), `level` (L, M, Q or H, for the error correction), `mask`, and `corrected`, the number of wrong codewords.
- `mirrored`, `gs1` and `sequence`, only if they apply. [`scanner.js`](site/scanner.js) explains them.

## In a web page

Copy `scanner.js` and `scanner.wasm` from [`site/`](site/) into one folder.

```js
import { Scanner } from "./scanner.js";

const scanner = await Scanner.load();
const context = canvas.getContext("2d", { willReadFrequently: true });

function frame() {
  canvas.width = video.videoWidth;
  canvas.height = video.videoHeight;
  context.drawImage(video, 0, 0);
  for (const { text, corners } of scanner.scan(canvas)) console.log(text, corners);
  video.requestVideoFrameCallback(frame);
}
video.requestVideoFrameCallback(frame);
```

`scan` takes any canvas, 2D or WebGL, in a page or in a worker, and also a `<video>`, an image, an `ImageBitmap`, a `VideoFrame`, and `{ data, width, height }` with RGBA pixels, which works in Node too. `scan(source, { thorough: true })` takes longer and finds more. That suits single pictures. The comments in [`scanner.js`](site/scanner.js) say what else each code comes with.

To run the page itself, `python3 -m http.server --directory site` and open http://localhost:8000. It doesn't work straight from the disk.

## How well it reads

`oracle/benchmark.py` counts how many symbols it reads, next to two well-known scanners on the same pictures:

| Pictures | Symbols | This scanner | [zxing-cpp](https://github.com/zxing-cpp/zxing-cpp) 3.2.3 | OpenCV 5.1.0 |
| --- | ---: | ---: | ---: | ---: |
| [ZXing's test photos](https://github.com/zxing/zxing/tree/master/core/src/test/resources/blackbox): 180 symbols, each in four rotations | 720 | 720 | 668 | 364 |
| Drawn: clean, turned, tilted, small, large, inverted, mirrored, several at once | 1087 | 1087 | 1082 | 714 |
| Drawn: blurred, moving, grainy, faint, faint and close, in shadow, compressed | 700 | 698 | 671 | 493 |
| Drawn: damaged, one corner covered, bent, round modules, round finder patterns, among clutter | 600 | 599 | 485 | 223 |

This scanner was tuned with the photos, and with drawn pictures like these, but not with these: they are from `--seed 5150 --count 100`, which was used only once, at the end. So the photos say less than the rest. The other two ran with their default settings. Neither looks for symbols with a covered corner, which are 100 of the 600 in the last row. OpenCV got 30 wrong texts out of the photos. Apart from that, nobody read a wrong text, nor anything in 100 more pictures without a symbol.

In Chromium on a 2.3 GHz Xeon, scanning a canvas takes about 8 ms at 1280 × 720 and 17 ms at 1920 × 1080. The command line needs about 3 ms for a frame of 1280 × 720. Grainy or crowded pictures take several times as long, and so does `thorough`.

## What it can't do

- Read Micro QR, rMQR and other kinds of codes, such as Data Matrix and bar codes.
- Join the parts of a message that is spread over several symbols. It reads each part and says which one it is.
- Read Big5, Korean and UTF-32, where a symbol names them as its character set, and rare Chinese characters in GBK and GB 18030. The bytes are in the output.
- Find more than about 300 symbols in one picture.
- Look at more than the first picture of an animated PNG or WebP, a TIFF with several pages or a bare Motion JPEG stream, or, on the web page, of any animated picture.

On the command line, some things depend on `ffmpeg`. Version 6.1 can't read the HEIC photos of iPhones, and makes transparent AVIF and WebM black, so that black codes vanish. Version 4.4 can't read AVIF. MP4 and the like can't come from standard input.

Only Chromium was used to test the page. Browsers that protect against fingerprinting by scrambling what pages read from a canvas, such as the Tor Browser, don't let it see anything.

## How it works

1. [`detect/`](detect/) looks for the three finder patterns, in the picture and in smaller copies of it. A pixel is dark if it is darker than its surroundings. Connected dark pixels form regions, and a compact one with two rings around it is a finder pattern.
2. It works out which patterns belong together, also if one of the three is hidden, and how the plane of the symbol lies in the picture. Alignment patterns and the edges of the modules correct that where the paper is bent. Blur is undone with the help of the patterns whose modules are known.
3. [`code/`](code/) turns the modules into text according to ISO/IEC 18004: all 40 versions, Reed-Solomon error correction, numbers, letters, bytes, kanji and hanzi, and ECI character sets. Where a symbol doesn't name its character set, it guesses between UTF-8, Shift JIS and Windows-1252.
4. [`video/`](video/) takes frames out of YUV4MPEG2 and decides how closely to look at each. [`cli/`](cli/) and [`wasm/`](wasm/) are the two ways in.

## Tests

```sh
blood test                            # a few seconds
node --test wasm/scanner_test.mjs     # site/scanner.js, after ./build.sh

npm install --global playwright && playwright install chromium
NODE_PATH=$(npm root --global) node --test wasm/page_test.mjs     # the page, and a canvas that a video is drawn to
```

The decoder is tested with 231 symbols of [segno](https://github.com/heuer/segno), which `oracle/symbols.py` made. The comments in the scripts in [`oracle/`](oracle/) say how to run them.
