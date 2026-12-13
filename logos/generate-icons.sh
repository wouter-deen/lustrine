#!/bin/sh
set -eu

cd "$(dirname "$0")"
for tool in magick iconutil; do
    command -v "$tool" >/dev/null || { echo "Missing required tool: $tool" >&2; exit 1; }
done

work=$(mktemp -d "${TMPDIR:-/tmp}/lustrine-icons.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

# Mask the full square before downsampling so even small corners are antialiased.
magick lustrine-logo.png -resize 1024x1024 \
    \( -size 1024x1024 xc:black -fill white -draw 'roundrectangle 0,0 1023,1023 230,230' \) \
    -alpha off -compose CopyOpacity -composite "$work/artwork.miff"

# Use continuous corners for the macOS plate rather than circular arcs.
cat > "$work/mac-mask.svg" <<'EOF'
<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <rect width="1024" height="1024" fill="black"/>
  <path fill="white" d="M 294,0 H 730 C 926,0 1024,98 1024,294 V 730 C 1024,926 926,1024 730,1024 H 294 C 98,1024 0,926 0,730 V 294 C 0,98 98,0 294,0 Z"/>
</svg>
EOF
magick lustrine-logo.png -resize 1024x1024 \
    "$work/mac-mask.svg" -alpha off -compose CopyOpacity -composite "$work/mac-artwork.miff"

render() {
    size=$1
    coverage=$2
    # Round to an even width so both sides get the same padding, at least 1 px.
    art=$(( (size * coverage + 100) / 200 * 2 ))
    if [ "$art" -ge "$size" ]; then
        art=$((size - 2))
    fi
    magick "$work/${4:-artwork}.miff" -filter Lanczos -resize "${art}x${art}" \
        -background none -gravity center -extent "${size}x${size}" \
        -strip -define png:include-chunk=sRGB "PNG32:$3"
}

# Keep the rounded macOS plate inset on its canvas, including Retina sizes.
mkdir "$work/Lustrine.iconset"
for s in 16 32 64 128 256 512 1024; do
    render "$s" 80 "$work/mac-${s}.png" mac-artwork
done
for s in 16 32 128 256 512; do
    cp "$work/mac-${s}.png" "$work/Lustrine.iconset/icon_${s}x${s}.png"
    cp "$work/mac-$((s * 2)).png" "$work/Lustrine.iconset/icon_${s}x${s}@2x.png"
done
iconutil --convert icns --output "$work/Lustrine.icns" "$work/Lustrine.iconset"

# Use more of the canvas for Windows and Linux, especially at menu sizes.
set --
for s in 256 128 96 80 64 48 40 32 24 20 16; do
    render "$s" 94 "$work/icon-${s}.png"
    set -- "$@" "$work/icon-${s}.png"
done
magick "$@" -type TrueColorAlpha "$work/lustrine.ico"

render 512 94 "$work/icon-512.png"
for s in 16 24 32 48 64 128 256 512; do
    dest="linux/hicolor/${s}x${s}/apps"
    mkdir -p "$dest"
    install -m 644 "$work/icon-${s}.png" "$dest/lustrine.png"
done
install -m 644 "$work/Lustrine.icns" Lustrine.icns
install -m 644 "$work/lustrine.ico" lustrine.ico
