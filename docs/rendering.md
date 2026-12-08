# Rendering

## v0.1.0 live preview

**Start live** starts a persistent rtex 0.0.9 JSON-lines session with the LuaLaTeX generated from the current document. **Pause** stops the session and leaves the last rendered preview visible; **Start live** starts it again. The built-in two-page **Editing in place** sample starts only on request but is initially trusted. A new, opened (including from recents), or recovered project asks for confirmation before starting live preview. Trust stays in memory for the active document, including across edits and pause/restart, and resets on a document switch. Only preview LaTeX you trust: disabling shell escape does not sandbox LuaLaTeX or prevent access to files as your user.

Tokio handles engine communication, source revisions, atomic anchored paragraph replacement and page deltas. Eligible geometry-preserving edits can update a native paragraph before authoritative layout; changes that affect pagination or graphics state may need full layout. The Kit virtual page list supports scrolling and zoom. Frames are volatile; the preview labels stale or paused output, and a project switch clears the old frames.

The primary renderer draws native GPUI geometry: exact fonts, supported color-stack operations, PNG/JPEG images from absolute local paths, scoped scales, and glyph extend/slant/expansion. If native rendering cannot represent a page, the preview can rasterize an advertised PDF snapshot or request bounded, converged rtex output for the exact current revision. This covers cases such as rtex's ambiguous xcolor stack output; if fallback cannot produce a current raster, the preview shows a diagnostic rather than silently dropping content. Optional Ghostscript, selected with an absolute `LUSTRINE_GS` path or found on `PATH`, serves preview fallback, not normal PDF export.

## LaTeX and PDF export

Both File menu exports take a snapshot of the current structured document, including unsaved edits, and do not change its named-save status.

- **Export LaTeX…** writes UTF-8 `.tex` source without invoking a compiler. The managed preamble uses standard LuaLaTeX with `geometry`, `fontspec`, `unicode-math`, and Latin Modern Roman and Math. Display equation blocks automatically add `amsmath`. No rtex support files are needed to compile the export.
- **Export PDF…** warns on every attempt, even if the document is trusted for preview. It runs standalone LuaLaTeX on Unix in a private temporary directory with shell escape disabled, not in an OS sandbox. It runs two passes under one 45-second compilation deadline, bounds compiler output, and checks for a regular PDF with a header and EOF marker before publishing (32 MiB output cap; the compiler's per-file limit can be lower). It needs neither rtex nor Ghostscript and does not use or require a live preview.

Both exports accept generated source up to the document model’s 2 MiB limit; the live rtex adapter accepts up to 256 KiB. Both exports stage output beside the destination and refuse to replace an existing file at publication. Choose a fresh filename; the app has no export overwrite flow, even if a native picker offers replacement. The portable project and `.tex` export do not package assets, additional packages, or fonts referenced by custom LaTeX. PDF compilation starts in a temporary directory, not beside the project file; project-relative assets are not resolved or copied automatically.

See [Development](development.md#macos-setup) for tool setup and [the Phase 2 export walkthrough](development.md#phase-2-review-walkthrough) for manual checks. The [first-typesetting reference PDF fixture](../fixtures/README.md#first-typesetting-reference-fixture), v0.0.3 `fixtures/realtime.tex` scratch input, and [historical benchmarks](performance.md) remain available for renderer comparisons; they are not the current editor's default document.
