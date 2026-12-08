# Fixtures

## First-typesetting reference fixture

`first-typesetting.tex` is the complete, editable one-page LuaLaTeX reference source, retained to reproduce native-renderer comparisons and the engine benchmark workload. It intentionally exercises
prose and line breaking, Latin Modern Roman kerning/ligatures, inline and display
math, ruled fractions, radicals, superscripts, and parentheses. The page is
4.5 × 5 in with 0.48 in margins and an empty page style.

## Reproduce the reference

From the repository root, compile with TeX Live's LuaLaTeX:

```sh
/usr/local/texlive/2026/bin/universal-darwin/lualatex \
  --no-shell-escape -halt-on-error -interaction=nonstopmode \
  -output-directory=fixtures \
  fixtures/first-typesetting.tex
```

This produces `first-typesetting.pdf` and the normal LuaLaTeX log/auxiliary
files in `fixtures/`. For a separate reference PDF and first-page PNG (144 dpi),
run the fixture-only helper from the repository root:

```sh
sh fixtures/render-reference.sh
```

It writes `first-typesetting-reference.pdf` and
`first-typesetting-reference.png` beside the source. It uses LuaLaTeX and local
Ghostscript (`gs`), requires no network access, and confines all inputs and
outputs to this fixture directory. Executable paths may be overridden with the
`LUALATEX` and `GS` environment variables. Generated PDFs, PNGs, logs, and other
build artifacts are not source fixtures and should not be committed.

Compare the reference PNG with the direct renderer's corresponding page at the
same page size and scale; inspect glyph placement, line breaks, math layout,
radical/fraction rules, and page bounds. For a full-size native 2× GPUI page,
rasterize the PDF with Ghostscript at 192 dpi (`-sDEVICE=pnggray -r192
-dTextAlphaBits=4 -dGraphicsAlphaBits=4`) and crop the preview to the paper
edges. Both crops should be 864 × 960 device pixels for this fixture. Compare
luminance masks at 217/255, with one pixel of tolerance for differences in
antialiasing and font rasterization. The PDF is a comparison oracle only.

## Live scratch fixture

`realtime.tex` is the editable two-page in-memory scratch document used by the v0.0.3 live preview. Changes to it in the application are volatile and are not written back to this file.

## Fonts

The source selects fonts by their TeX Live font names, so LuaLaTeX/fontspec
resolves the OpenType files through the active TeX installation rather than
embedding machine-specific paths. In TeX Live 2026 on this machine these resolve
to `lmroman10-regular.otf` (Latin Modern Roman) and `latinmodern-math.otf`
(Latin Modern Math), under the TeX Live `texmf-dist/fonts/opentype/public`
tree (`lm` and `lm-math` subdirectories respectively).
