# AVIF images (G34)

Status: decided 2026-12-05 (the lead): option A, at a low rank (about
2 images in 650 under the `Accept` Mirel sends). No code yet.

## 1. Why now, and how much it matters

An AVIF image is broken in Mirel: no decoder reads it, so the `img`
draws nothing. Until 2026-12-05 that was rare, because a server picks
AVIF only for a browser that asks for it, and Mirel's image `Accept`
is Fetch's own (`image/png,image/svg+xml,image/*;q=0.8,*/*;q=0.5`),
which never names AVIF.

What was measured (recordings, one load each, Google's hosts blocked):

| Header | Site | AVIF images | Of all images |
|---|---|---|---|
| WebP named first (pushed, then reverted) | Plex | 346 | 375 |
| WebP named first | The Verge | 1 | 84 |
| Fetch's value (now) | Plex | 1 | 365 |
| Fetch's value | The Verge | 1 | 105 |
| Fetch's value | Proton, Reddit, GitHub, Hugging Face, ChatGPT, another AI chat site, Grok, X, Yahoo Mail, 1Password | 0 | 104 |
| Fetch's value | Etsy, Cloudflare, Amazon AU | (challenged: a bot wall, no count) | |

So under the header Mirel sends now, AVIF is about 2 images in 650
on the daily sites, each from a CDN that reads the user agent (which
says Chrome) rather than `Accept`. It is not yet a top-of-list break.
It becomes one the day Mirel names WebP or AVIF in `Accept`. The other
browsers name both, and Plex shows that some servers send AVIF once a
browser looks modern. So AVIF is the price of a modern `Accept`. That
`Accept` would also have saved bytes: The Verge's photos came as 65
WebP rather than 77 JPEG.

`<picture>` (next after lazy loading) must skip a `<source
type="image/avif">` until the decoder lands. Otherwise a page that
offers AVIF first would choose an image Mirel cannot draw.

## 2. What decoding AVIF takes

An AVIF file is a HEIF (ISOBMFF) container around AV1 intra frames:

- Boxes: `ftyp` (brand `avif` or `avis`); `meta` with `hdlr` (`pict`),
  `pitm` (the primary item), `iloc` (where each item's bytes are),
  `iinf` (item types: `av01`, `grid`, `Exif`), `iref` (`auxl` for the
  alpha plane, `dimg` for a grid's tiles), `iprp`/`ipco`/`ipma` (item
  properties: `av1C`, `ispe` size, `pixi` depth, `colr` (nclx or ICC),
  `auxC` for alpha, `irot`/`imir`/`clap` transforms).
- The image: one AV1 frame (key frame, intra only) per item. There is
  an optional alpha item (its own AV1 frame, monochrome), and a `grid`
  of tiles for large images. Depth is 8, 10 or 12 bits. Subsampling is
  4:2:0, 4:2:2, 4:4:4 or 4:0:0.
- Then YUV to RGB by the `colr` matrix and range, the alpha merged, and
  the transforms applied.
- An animated AVIF (`avis`) is an AV1 track in an MP4-like sample table.
  The media crate's MP4 demuxer reads those already.

The container and the colour work come to an estimated 1,200-1,800
lines of Rust whichever decoder runs the AV1 frames. The choice below
is only about who decodes AV1.

## 3. Options for the AV1 frames

### A. `rav1d`, already vendored (recommended)

Mirel has decoded AV1 since M40 (D36): `media::av1` drives the
vendored `rav1d` 1.1.0, the Rust port of dav1d, through its C
interface. It is one module, the crate's only `unsafe`, on the
allow-list and fuzzed (`av1_decode`). It already returns RGBA frames
for video.

- Work: the container (section 2), a still-image entry point beside
  the video one (one temporal unit in, one picture out), 10/12-bit and
  4:4:4 handling, alpha, and the image store's format detection
  (`ftyp` sniffing; `image/avif` already sniffs in `net::mime`).
- No new dependency, no new `unsafe` module beyond the one argued at
  D36, no platform dependence. It is the same decoder as Chrome's
  (dav1d) in behaviour.
- Cost: about 1-2 weeks including tests against libavif's conformance
  files (Netflix and Xiph AVIF samples) and fuzzing of the container.
- Risk: `rav1d`'s memory and speed on very large stills (bounded by
  `MAX_VIDEO_SIZE` today; images need their own bound, e.g. 16k x 16k,
  checked before decoding from `ispe`).

### B. Our own AV1 intra decoder, from scratch

AV1 intra decoding with no inter prediction is still most of AV1:

- the OBU and header parsing;
- the multi-symbol arithmetic decoder with its adaptive CDFs (several
  thousand table entries);
- block partitioning to 128x128 superblocks;
- 56+ intra modes: directional with edge filtering and upsampling,
  smooth, Paeth, chroma-from-luma, palette, intra block copy;
- transforms: DCT, ADST, flip-ADST, identity and WHT, 4 to 64 points,
  rectangular sizes;
- dequantisation with quantiser matrices;
- the loop filter, CDEF, loop restoration (Wiener and self-guided),
  super-resolution and film-grain synthesis.

- Size: dav1d's equivalent C is about 30k lines before its assembly;
  a careful Rust intra-only decoder would be roughly 15-25k lines.
- Speed: without SIMD, several times slower than dav1d. A large hero
  image could take hundreds of milliseconds on a decode thread.
- Cost: months, and a long tail of conformance bugs. It would also
  duplicate what `rav1d` already does in the same binary.
- What it buys: no `unsafe` for images, and full ownership. Neither
  is a gap today: the `unsafe` is already argued and contained, and
  `rav1d` is vendored, so we own the copy.

### C. Windows' codec (WIC, the AV1 Video Extension)

On Windows 10/11, WIC decodes AVIF when the Microsoft Store's "AV1
Video Extension" is installed. It is preinstalled on many Windows 11
images, absent on many Windows 10 ones, and absent in Windows Sandbox
and on Server/LTSC.

- Work: WIC through COM (`IWICImagingFactory`,
  `CreateDecoderFromStream`), new `unsafe` FFI on the allow-list, and a
  fallback path anyway for machines without the extension.
- It cannot run in the sandboxed renderer as it stands (COM, the codec
  DLLs loaded into the process). It would need a decode service in
  another process, like the MF ruling's media path. That adds an IPC
  round trip per image.
- Behaviour: Microsoft's decoder, not Chrome's. Colour handling (nclx,
  HDR PQ/HLG) differs between WIC versions. Some machines would draw an
  image that others leave broken, which breaks "the same page, the same
  pixels" in tests and CI. CI runners do not install Store extensions.
- Cost: 1-2 weeks for the COM path and the service, plus option A's
  container anyway if the fallback is to be more than "broken".

## 4. Decision

Option A (the lead, 2026-12-05). The decoder is already in the binary, fuzzed and argued
(D36). What G34 lacks is the container and the image path, and those
are needed under every option. B is months of work to duplicate it.
C is platform-dependent, needs a new process boundary and new
`unsafe`, and still needs A's container for a fallback.

Order: after `<picture>` (which must skip `type="image/avif"` until
this lands). Then turn on AVIF and WebP in `Accept` together (Chrome's
order: `image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8`),
re-recording Plex and The Verge before the push. That is the lesson of
the reverted `Accept` change.

Tests:

- libavif's conformance samples: 8, 10 and 12-bit; 4:2:0, 4:2:2 and
  4:4:4; alpha; grid; `irot`/`imir`/`clap`; nclx and ICC.
- Each sample's pixels compared against Chrome's own decode (screenshot
  of an `img` at 1x), within the tolerance the image tests use.
- A fuzz target for the container (`avif_container`).
- The Plex replay re-recorded under the new `Accept`: its cards drawn,
  not blank.
