# Performance

## v0.0.3 benchmark scope

The persistent rtex live path supports paragraph updates and page deltas. The reproducible engine-only benchmark is run from the repository root with:

```sh
python3 fixtures/bench-live.py --samples 25
```

The recorded run requested 25 edits and received 25 qualifying fast-route `ParagraphUpdate` events, with no missed/non-qualifying routes. On the recorded Apple M3 Pro/macOS 27.2.1 setup using LuaHBTeX 1.15.0 / TeX Live 2022 and the one-page `fixtures/first-typesetting.tex`, input write/flush to matching event was median 2.283 ms and p95 3.040 ms; upstream `timing.total_us` was separately median 1.011 ms and p95 1.061 ms. This is one machine/install, not a cross-host comparison.

These are engine-path measurements only. They exclude startup/layout, subsequent authoritative-layout waits, and GPUI rendering/presentation; they are not user-visible preview latency. Full recorded command context and cleanup details are in [Status](status.md).
