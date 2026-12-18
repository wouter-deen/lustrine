# Performance

## Native preview repaint cost

Reproduce the headless repaint measurement (no TeX tools needed):

```sh
cargo test --locked --bin Lustrine dense_page_repaints -- --nocapture
```

Importing a large project starts LuaLaTeX/Biber passes that take tens of seconds, and while the footer compile spinner animates GPUI redraws the whole window every frame. Previously each repaint rebuilt every visible glyph as a vector path and re-binned it into tiles, which saturated the UI thread on dense pages. Glyph marks now paint through `Window::paint_svg`: each distinct outline is rasterized once by resvg at twice the device resolution into GPUI's sprite atlas (keyed by content hash plus device size), and repaints cost an atlas lookup per glyph. Marks the SVG route cannot express fall back to the exact vector path. The dev profile also compiles `gpui-pre` and `gpui-pre-platform` at opt-level 2; both were unoptimized under `cargo run`.

Measured on Apple Silicon macOS in the dev profile with the harness above (3,000 glyphs, 50 distinct outlines, one page per frame):

| Configuration                                    | Steady-state frame |
| ------------------------------------------------ | -----------------: |
| Vector paths, GPUI crates unoptimized (before)   |            74 ms   |
| Vector paths, GPUI at opt-level 2                |           8.7 ms   |
| SVG sprite atlas, GPUI at opt-level 2 (current)  |           2.5 ms   |

The first paint of a page additionally rasterizes its distinct glyphs once (resvg, on the UI thread). Glyph origins snap to the device pixel grid (at most half a device pixel), the same quantization GPUI applies to all sprites. These are CPU-side draw measurements in the headless harness, not real-GPU frame rates; see [Status](status.md#native-preview-repaint-cost-on-large-imports) for limits.

## Blank-project startup

Run this separately from other tests with the default project packages and Biber installed:

```sh
cargo test --locked --bin Lustrine real_rtex_blank_startup -- --ignored --nocapture --test-threads=1
```

This opens four fresh preview sessions using the same blank project, alternating the default package set with only `biblatex` removed. It measures the first native frame and the converged frame, not UI launch or screen presentation. Two runs per configuration on Apple M3 Pro/macOS 27.2.1 with rtex 0.0.9:

| TeX Live                           | Default: first frame / converged | Without `biblatex`: first and converged frame |
| ---------------------------------- | -------------------------------: | --------------------------------------------: |
| 2022 (default on the test machine) |    11.86–12.02 s / 13.28–13.44 s |                                        1.11 s |
| 2026 (`RTEX_TEXLIVE_BIN` override) |        6.63–7.89 s / 8.29–9.59 s |                                   1.36–1.37 s |

`biblatex` produces a `.bcf` file even without references. rtex 0.0.9 invokes Biber when it sees that file, and the bundled Biber extracts its executable runtime into Lustrine's new private `TMPDIR` each session. The reusable LuaTeX font cache is separate. With a temporary Biber-only cache override, two preview sessions still used separate project temp directories, but shared the extracted runtime; Biber took 16.24 s on the first invocation and 0.94 s on the second, and the second first frame arrived at 2.45 s. The app does not set that override. See [Status](status.md#blank-project-startup-investigation) for the standalone Biber control.

## Lustrine live-preview pipeline (v0.0.3 follow-up)

Reproduce the two-page, 12-second typing burst (one edit about every 75 ms):

```sh
cargo test --locked --bin Lustrine real_rtex_typing_pipeline -- --ignored --nocapture --test-threads=1
```

This measures submission to a revision-matched prepared frame, including rtex transport and Lustrine's compositor, **not** screen presentation. It reports rtex's own timing separately. On the Apple M3 Pro/macOS 27.2.1 with rtex 0.0.9 and TeX Live 2022:

| Configuration                                                              | First layout | Prepared frame, median / p95 | Fast frames during burst |
| -------------------------------------------------------------------------- | -----------: | ---------------------------: | -----------------------: |
| v0.0.3 baseline, full font shaping, fresh TeX cache per session            |       9.50 s |             16.94 / 19.87 ms |                  156/156 |
| Updated pipeline, full font shaping, reused TeX cache                      |       1.20 s |             10.23 / 13.82 ms |                  157/157 |
| Updated pipeline, sample's Latin Modern `Renderer=Basic`, reused TeX cache |       1.15 s |              7.66 / 10.01 ms |                  156/156 |

Use `LUSTRINE_BENCH_FULL_FONTS=1` to remove Basic shaping for the benchmark, `LUSTRINE_BENCH_INTERVAL_MS` to vary the typing pace, or `LUSTRINE_TEX_CACHE=off` to force a fresh LuaTeX cache. The first run for a TeX installation may still rebuild the cache. An authoritative layout after the last edit took about 0.61 s in the updated runs; an eligible paragraph appears sooner, and edits that require reflow still wait for rtex's full pass.

The app keeps temporary project files private but reuses an installation-keyed LuaTeX font cache. It also retains exact font bytes and outlines in the live session, stages accepted rows only once, and coalesces fallback layout requests. The development profile optimizes Lustrine and JSON decoding while retaining debug line tables. The sample uses the [lighter shaping path recommended by rtex](https://github.com/HenryXiaoYang/realtime-tex/blob/v0.0.9/docs/live-editing.md#making-it-faster); Lustrine does not change font options in user-supplied source.

## Engine-only reference benchmark

The persistent rtex live path supports paragraph updates and page deltas. The reproducible engine-only benchmark is run from the repository root with:

```sh
python3 fixtures/bench-live.py --samples 25
```

The recorded run requested 25 edits and received 25 qualifying fast-route `ParagraphUpdate` events, with no missed/non-qualifying routes. On the recorded Apple M3 Pro/macOS 27.2.1 setup using LuaHBTeX 1.15.0 / TeX Live 2022 and the one-page `fixtures/first-typesetting.tex`, input write/flush to matching event was median 2.283 ms and p95 3.040 ms; upstream `timing.total_us` was separately median 1.011 ms and p95 1.061 ms. This is one machine/install, not a cross-host comparison.

These are engine-path measurements only. They exclude startup/layout, subsequent authoritative-layout waits, and GPUI rendering/presentation; they are not user-visible preview latency. Full recorded command context and cleanup details are in [Status](status.md).
