# Status — v0.0.1 Foundation

Phase 1, Foundation only. Ready for operator review. **v0.0.2 is not authorized by this release.**

## What is available

A native dark workspace with a title bar, a collapsible document sidebar, an editable plain-text draft, and an editor/preview split. The formatting toolbar shows an availability notice rather than nonfunctional buttons. The preview does not show a document, and draft text exists only until the window closes.

![Lustrine Foundation workspace, captured from the native GPUI frame](foundation.png)

The frame capture does not include AppKit's native window controls.

## Review walkthrough

Run `cargo run --locked` from the repository root, or open `target/debug/lustrine` from a terminal after building.

1. Review the dark palette, type sizes, spacing, and native title bar controls.
2. Select **Untitled draft** in the sidebar and type several lines. Try moving the caret and selecting text.
3. Hide and show the sidebar; confirm the text stays. Drag the divider in both directions, including at a narrower window width.
4. Check that the formatting and preview areas clearly say what is unavailable.
5. Close the window with the red button or `⌘W`, then relaunch; the draft should open empty. `⌘Q` also quits the app.

## Verification

Apple M3 Pro, macOS 27.2.1 (26B131), stable Rust and Cargo 1.99.0, Apple Command Line Tools. The GPUI snapshot compiled and the app opened a 1200 × 760 native window. Inspected an image of the GPUI frame captured from the native Metal renderer; desktop window capture was unavailable. No Intel macOS, Windows, or Linux testing.

`cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked` (3 passed), and `cargo build --locked` all passed. Editor diagnostics reported no issues and all local documentation links resolved. The host dependency graph resolves to a single GPUI backend (`gpui-pre` 0.3.14).

The GPUI interaction tests cover typing via sidebar focus, preserving draft text when toggling the sidebar, dragging the divider, and keeping both panes visible and within their minimums at the minimum window width. Native shortcut and traffic-light behavior remain in the manual walkthrough.

LuaLaTeX is present (TeX Live 2022); no `rtex` executable was found on `PATH`. Neither is needed for Foundation. No rendering validation or performance benchmarks apply yet. GPT-6 Luna handled scoped theme, documentation and initial test work; GPT-6.2 Sol handled integration and independent review. No execution budget or model spend was exposed.
