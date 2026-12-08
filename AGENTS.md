# Working on Lustrine

- Follow the release gates in [docs/roadmap.md](docs/roadmap.md). Stop at the current review boundary; do not start the next release until approved.
- Preserve the native Rust/GPUI Kit stack. Keep a single compatible GPUI backend in the application and use Kit components for standard controls.
- Keep application state and UI local to their modules. Do not introduce future engine, storage or network dependencies until the release that needs them.
- Omit or explicitly mark unimplemented features. Do not present scratch text as saved or an empty preview as typeset output.
- Run the checks in [docs/development.md](docs/development.md); record actual results and platform limitations in [docs/status.md](docs/status.md).
