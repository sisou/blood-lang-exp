# QR scanner

Finds and reads QR codes in pictures and videos. It is a command line program and a WebAssembly module of 245 KB that reads the canvas a video is drawn to. All of it is written in Blood, from the pixels to the text, apart from a little JavaScript around the WebAssembly.

**Try it:** https://sisou.github.io/blood-lang-exp/qr-scanner/ scans with your camera, or a picture or video that you choose, drop or paste. Nothing leaves your device.

## On the command line

Install [Blood](https://blood-lang.org) 0.0.28, then:

```sh
./build.sh                              # makes ./qr-scanner and site/scanner.wasm
./qr-scanner photo.jpg                  # print what the codes say
./qr-scanner --json *.png clip.mp4      # also where they are, in a video when, and more
./qr-scanner --first clip.webm          # stop at the first code
./qr-scanner --all --step 10 clip.mkv   # every 10th frame, and every frame that shows a code
ffmpeg -f v4l2 -i /dev/video0 -pix_fmt gray -f yuv4mpegpipe - | ./qr-scanner -   # a camera, live
```

PNG, JPEG, GIF, WebP, BMP, QOI, PPM, TGA, TIFF and YUV4MPEG2 (`.y4m`) are built in. For everything else, such as MP4, WebM or AVIF, it runs `ffmpeg`, which has to be installed. In a video, each code is printed once, when it is first seen. The exit status is 0 if there is a code, 1 if there is none, and 2 if something went wrong.

## In a web page

Copy `scanner.js` and `scanner.wasm` from [`site/`](site/) into one folder.

```js
import { Scanner } from "./scanner.js";

const scanner = await Scanner.load();
const context = canvas.getContext("2d", { willReadFrequently: true });

function frame() {
  context.drawImage(video, 0, 0, canvas.width, canvas.height);
  for (const { text, corners } of scanner.scan(canvas)) console.log(text, corners);
  video.requestVideoFrameCallback(frame);
}
video.requestVideoFrameCallback(frame);
```

`scan` takes any canvas, 2D or WebGL, in a page or in a worker, and also a `<video>`, an image, an `ImageBitmap`, a `VideoFrame`, and `{ data, width, height }` with RGBA pixels, which works in Node too. `scan(source, { thorough: true })` takes longer and finds more. That suits single pictures. The comments in [`scanner.js`](site/scanner.js) say what else each code comes with.

## How well it reads

`oracle/benchmark.py` counts how many symbols it reads, next to two well-known scanners on the same pictures:

| Pictures | Symbols | This scanner | [zxing-cpp](https://github.com/zxing-cpp/zxing-cpp) 3.1.0 | OpenCV 5.1.0 |
| --- | ---: | ---: | ---: | ---: |
| [ZXing's test photos](https://github.com/zxing/zxing/tree/master/core/src/test/resources/blackbox), each in four rotations | 720 | @PHOTOS@ |
| Drawn: clean, turned, tilted, small, large, inverted, mirrored, several at once | @D1@ |
| Drawn: blurred, moving, grainy, faint, in shadow, compressed | @D2@ |
| Drawn: damaged, one corner covered, bent, round modules, among clutter | @D3@ |

The drawn pictures are those of `--seed 11 --count 100`, which was not used to tune the scanner. The photos were. Nobody tuned the other scanners for any of this, and they ran with their default settings, in which they don't look for symbols with a covered corner (100 of the symbols). Some of their strengths, such as speed and other kinds of codes, don't show here.

One frame of 1280 × 720 pixels takes @SPEED@.

## What it can't do

- Micro QR, rMQR and other kinds of codes, such as Data Matrix and bar codes.
- Join the parts of a message that is spread over several symbols. It reads each part and says which one it is.
- HEIC photos of iPhones on the command line, unless your `ffmpeg` can read them. Version 6.1 can't.
- MP4 and the like on standard input.

Only Chromium was used to test the page.

## How it works

1. [`detect/`](detect/) looks for the three finder patterns, in the picture and in smaller copies of it. A pixel is dark if it is darker than its surroundings. Connected dark pixels form regions, and a compact one with two rings around it is a finder pattern.
2. It works out which patterns belong together, also if one of the three is hidden, and how the plane of the symbol lies in the picture. Alignment patterns and the edges of the modules correct that where the paper is bent. Blur is undone with the help of the patterns whose modules are known.
3. [`code/`](code/) turns the modules into text according to ISO/IEC 18004: all 40 versions, Reed-Solomon error correction, numbers, letters, bytes, kanji and hanzi, and ECI character sets. Where a symbol doesn't name its character set, it guesses between UTF-8, Shift JIS and Windows-1252.
4. [`video/`](video/) takes frames out of YUV4MPEG2 and decides how closely to look at each. [`cli/`](cli/) and [`wasm/`](wasm/) are the two ways in.

## Tests

```sh
blood test                                                          # a few seconds
./build.sh && node --test wasm/scanner_test.mjs wasm/page_test.mjs  # needs Node and Playwright with Chromium
```

The decoder is tested with 231 symbols of [segno](https://github.com/heuer/segno), which `oracle/symbols.py` made. The comments in the scripts in [`oracle/`](oracle/) say how to run them.
