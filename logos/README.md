# Lustrine app icons

`lustrine-logo.png` is the original square artwork. The generator applies a mask for transparent corners. macOS uses a continuous-corner outline at approximately 80% of the canvas width; Windows and Linux use a rounded rectangle at approximately 94%.

| Platform | Asset                              | How to use it                                                                                                                                                                                                                                |
| -------- | ---------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| macOS    | [`Lustrine.icns`](Lustrine.icns)   | Copy to `Lustrine.app/Contents/Resources/` and set `CFBundleIconFile` to `Lustrine.icns` in `Info.plist`. Includes standard 1× and 2× representations, up to 1024 px.                                                                        |
| Windows  | [`lustrine.ico`](lustrine.ico)     | Embed as the primary `ICON` resource in the executable, or use it for an installer or shortcut. Contains 32-bit images at 16, 20, 24, 32, 40, 48, 64, 80, 96, 128 and 256 px.                                                                |
| Linux    | [`linux/hicolor/`](linux/hicolor/) | Install its contents under `<datadir>/icons/hicolor/` (for example, `/usr/share/icons/hicolor/`), preserving the size directories. Set `Icon=lustrine` in the `.desktop` file. PNGs are provided at 16, 24, 32, 48, 64, 128, 256 and 512 px. |

On macOS, `cargo run` uses the embedded `.icns` for the Dock icon while Lustrine is running, even without an `.app` bundle. Packaged apps that declare an icon use their bundle icon. The Windows and Linux files are packaging assets only; the application currently targets Apple Silicon macOS.

## Regenerate

On macOS, with ImageMagick 7 (`magick`) and Apple's `iconutil` available, run `sh logos/generate-icons.sh` from the repository root. Commit the regenerated files alongside any source artwork change; neither tool is needed to build or run Lustrine.
