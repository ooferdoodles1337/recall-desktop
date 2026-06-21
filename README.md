# Recall (desktop)

Local-first **semantic search over your personal media**, as a native cross-platform
desktop app. Point it at a folder of photos/videos and find them by describing
what's in them.

Native Tauri sibling of the [`recall`](../recall) web prototype — this version
reimplements the backend in Rust (no Python server). Built with Tauri v2,
React 19, Vite, Tailwind v4, and shadcn/ui.

## Status

Early scaffold. The Rust backend lays out the full pipeline (scan → embed →
store → search) with a working SQLite catalog and brute-force cosine search.
Vision annotation (embedding media *content* rather than filenames) is the next
step — see the `TODO` in `src-tauri/src/index/mod.rs`.

## Architecture

```
src-tauri/src/
  main.rs        # binary entry — calls the lib
  lib.rs         # Tauri builder, state, command registration
  state.rs       # AppState (SQLite catalog behind a Mutex)
  error.rs       # AppError (serializable across the IPC boundary)
  media/         # filesystem scan + image/video classification
  catalog/       # SQLite store: media rows + embedding BLOBs
  embed/         # Embedder trait + Gemini provider (swap for local model later)
  search/        # brute-force cosine top-k (swap for ANN when it grows)
  index/         # the scan→embed→store pipeline
  commands.rs    # Tauri IPC: index_directory, search, catalog_stats
```

Frontend follows [bulletproof-react](https://github.com/alan2207/bulletproof-react)
structure under `src/` (unchanged from the template for now).

## Cross-platform

One codebase ships to **Windows** (WebView2) and **macOS** (WKWebView) — no
per-OS code. The backend uses `rusqlite` (`bundled`) and `reqwest` (`rustls`),
so there are **no system libraries to install** on either OS.

- **Dev:** run/test natively on the OS you're on. (Avoid WSL — webkit under
  WSLg is painful and isn't your target anyway.)
- **Release:** push a `vX.Y.Z` tag → `.github/workflows/release.yml` builds the
  Windows installer + macOS bundles (Intel & Apple Silicon) and attaches them
  to a draft GitHub Release. macOS signing/notarization secrets are stubbed in
  that workflow, commented out until you're ready.

## Prerequisites (per dev machine)

- **Windows:** [Rust](https://rustup.rs) + MSVC C++ build tools ("Desktop
  development with C++"). WebView2 ships with Win 10/11.
- **macOS:** [Rust](https://rustup.rs) + Xcode Command Line Tools (`xcode-select --install`).
- Both: Node 20+.

## Develop

```bash
npm install
npm run tauri dev      # launch the app with hot reload
npm run tauri build    # produce an installer for the current OS
```

## Package manager

This repo is set up for **npm**. To switch to pnpm/yarn/bun, update
`beforeDevCommand`/`beforeBuildCommand` in `src-tauri/tauri.conf.json`, the
`.husky/pre-commit` hook, and the `lint-staged` entry in `package.json`.

---

Scaffolded from [`create-tauri-react`](https://github.com/MrLightful/create-tauri-react).
