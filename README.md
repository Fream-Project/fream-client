# Fream client

The Fream desktop client for Linux: Tauri (Rust, `src-tauri/`) with a SvelteKit interface (`src/`). The screen
capture helper is in `fream-capture/`, the AppImage build in `appimage/`.

## Build and run

```bash
npm ci
npm run build:capture             # once: the capture helper the client bundles
npm run tauri dev                 # development
npm run build:appimage            # AppImage in a container (podman or docker)
```

## Tests

```bash
npm run check
npm run test:stream && npm run test:plugins && npm run test:library
cd src-tauri && cargo test
```

The packer test reads `fream-packer.sh` from `fream-backend` cloned next to this repository (or `FREAM_PACKER`) and is
skipped without it.

## Documentation

Repository `fream-doc` on GitHub, Markdown that reads directly in the browser.

## License

CC BY-NC-SA 4.0, see `LICENSE` and `NOTICE`.
