# Decisions

## Keep Foundation as one native desktop binary

Use GPUI Kit's components for the title bar, split panels, toolbar and controls. Keep the draft in Kit's textarea entity; the workspace owns only that entity and sidebar visibility. A document model and persistent file format are not needed for a throwaway scratch draft.

## Pin GPUI Kit 0.11.0 for stable Rust

On Rust 1.99.0, Kit 0.13.0's default GPUI snapshot fails on the unstable `trim_prefix_suffix` API. Kit 0.12.0 pins GPUI 0.3.15, whose macro source has the same call. The attempted Fast configuration in Kit 0.13.0 failed on unstable `drop_guard` as well. Kit 0.11.0 pins GPUI 0.3.14, builds on stable, and supports runtime compilation of Metal shaders. Do not patch GPUI or introduce a second backend. Reassess the pin when a newer release builds on stable and the renderer can be tested against it.

## Licensing

GPUI Kit and the GPUI snapshot are Apache-2.0; the bundled Lucide artwork includes ISC and MIT licensing. Review bundled notices and the complete dependency graph before distributing builds. No final Lustrine license has been selected.
