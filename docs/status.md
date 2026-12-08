# Status — v0.0.2 First Typesetting

Phase 1. Ready for operator review. **v0.0.3 has not started.**

![Lustrine First Typesetting with the editor and native preview](first-typesetting.png)

Captured from GPUI's native frame; AppKit's traffic lights are not part of that frame.

## Review walkthrough

With the checkout-local rtex build and MacTeX installed as described in [Development](development.md), run `cargo run --locked`. No shell exports are needed for that setup.

1. Click **Typeset**. The first page should show Latin Modern prose, italics, an inline fraction, and a displayed fraction and radical.
2. Edit the heading or an equation. The footer should mark the preview stale. Click **Typeset** again to refresh it.
3. Try an undefined command, then undo it and typeset again. The invalid source should show a diagnostic, not a purported typeset page.
4. Use the sidebar icon next to **Lustrine** on the left. Hide and show the sidebar, then drag the divider and confirm the draft stays intact.

The app accepts only trusted source as an operating policy. The compiler is **not sandboxed**, despite disabled shell escape and temporary compilation files. No document is saved. The preview is first-page-only, with no as-you-type preview, PDF fallback, zoom, or export.

## Verification

- **Host:** Apple M3 Pro, macOS 27.2.1 (26B131), Rust and Cargo 1.99.0, GPUI Kit 0.11.0 / GPUI 0.3.14. The development binary launched in a 1200 × 760 native window. Intel macOS, Linux, and Windows were not tested.
- **Checks:** `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked` (13 passed), `cargo build --locked`, and editor diagnostics passed. All three opt-in tests passed with rtex 0.0.9 (upstream `d88a3fd`) and TeX Live 2026: real sample and shell-escape verification, nonstandard-origin rejection, and the Kit Typeset interaction with stale-preview labeling.
- **Launcher regression:** Re-ran all three opt-in tests with `LUSTRINE_RTEX`, `RTEX_TEXLIVE_BIN`, and `RTEX_TEXDIR` unset and neither engine on `PATH`. They passed via checkout-local rtex and the MacTeX fallback (TeX Live 2022 on this host), including clicking Typeset in the GPUI interaction test.
- **Reference comparison:** The native Metal frame and standalone LuaLaTeX PDF rasterized by Ghostscript had the same 864 × 960 px page and the same thresholded ink bounds (680 × 596 px at +91+92). At an ink cutoff of 217/255 the binary masks overlapped at 75.1%; 100.00% of ink in each image had ink in the other within a one-pixel neighborhood, at the reported precision. This tests one fixture, not pixel-identical rasterization or full LaTeX fidelity. See [the fixture](../fixtures/README.md).
- **Lifecycle:** In native test runs, quitting the app and removing the last window during typesetting both left no running processes in the rtex process group. Shutdown is best effort; forced termination was not tested.
- **Timing:** The captured one-shot compile reported 10.324 s of rtex wall time on this host. This is a sample, not a benchmark or end-to-end latency. The UI shows progress while the worker runs.

GPT-6 Luna handled scoped sidebar, fixture and documentation tasks. GPT-6.2 Sol handled the engine adapter, integration and independent review. No execution budget or model spend was exposed.
