#!/bin/sh
set -eu

# Keep all input, output, and intermediate files inside this fixture directory.
FIXTURE_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
TEX_FILE="$FIXTURE_DIR/first-typesetting.tex"
PDF_FILE="$FIXTURE_DIR/first-typesetting-reference.pdf"
PNG_FILE="$FIXTURE_DIR/first-typesetting-reference.png"

if [ ! -f "$TEX_FILE" ]; then
  printf 'Missing fixture source: %s\n' "$TEX_FILE" >&2
  exit 1
fi

LUALATEX=${LUALATEX:-lualatex}
GS=${GS:-gs}
command -v "$LUALATEX" >/dev/null 2>&1 || {
  printf 'lualatex not found; set LUALATEX to its executable path.\n' >&2
  exit 1
}
command -v "$GS" >/dev/null 2>&1 || {
  printf 'Ghostscript (gs) not found; install it or set GS to its executable path.\n' >&2
  exit 1
}

"$LUALATEX" --no-shell-escape -halt-on-error -interaction=nonstopmode \
  -jobname=first-typesetting-reference \
  -output-directory="$FIXTURE_DIR" "$TEX_FILE"
"$GS" -dSAFER -dBATCH -dNOPAUSE -sDEVICE=pngalpha -r144 \
  -dFirstPage=1 -dLastPage=1 \
  -sOutputFile="$PNG_FILE" "$PDF_FILE"
printf 'Wrote %s and %s\n' "$PDF_FILE" "$PNG_FILE"
