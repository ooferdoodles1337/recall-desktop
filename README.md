# Recall Desktop

Recall is a local-first Tauri desktop application for semantic search over personal images, videos, and audio. Originals stay in the folders the user selects; the application stores only catalog data, previews, temporary embedding derivatives, and search vectors in its application-data directory.

## Current prototype

The implementation uses:

- Tauri 2 with a Rust core and React/TypeScript UI.
- One embedded SQLite database for sources, media, operations, embedding metadata, and vector search.
- `sqlite-vector` 1.0 with separate, configurable content and metadata vectors stored as ordinary SQLite BLOBs.
- Persisted TurboQuant 4-bit acceleration with 4x candidate oversampling and exact cosine reranking.
- `gemini-embedding-2` for visual content, standalone and video-extracted audio, metadata documents, and one query embedding per search.
- File-linked embedding units: long video uses overlapping 120-second visual segments, audio uses overlapping 180-second segments, and every segment retains its original timestamp.
- Weighted reciprocal-rank fusion (70% content, 30% metadata).
- `nom-exif` for selected EXIF and MP4/MOV track metadata.
- Native OS credential storage (Windows Credential Manager or macOS Keychain) for the Gemini API key.
- A direct FFmpeg adapter for thumbnails, previews, visual video segments, audio segments, and video-audio extraction.

There is no Python runtime, local HTTP server, PostgreSQL service, or ChromaDB.

## Data and privacy

Recall never moves, renames, or modifies original media. It sends selected visual/audio content and normalized metadata fields to Google to generate embeddings. Video audio is embedded separately because Gemini's video embedding input ignores audio tracks. It does not send raw metadata dumps or application-local paths. Large media uses the Gemini Files API and is deleted after embedding (Google also automatically expires uploaded files).

Recall is a reference-in-place semantic catalog. It does not provide lexical or
offline search, OCR, tags, ratings, managed imports, file modification,
original-file deletion, or an internal media viewer. Browsing, metadata
extraction, and thumbnails work without a Gemini key; semantic search and
embedding work remain pending until credentials are configured.

The API key is sent to Rust once, stored directly in Windows Credential Manager or macOS Keychain, and never returned to frontend JavaScript or written to SQLite, local storage, settings JSON, logs, or command-line arguments. Developers and CI can supply `RECALL_GEMINI_API_KEY`; when present at application startup it overrides the stored credential for that process without being persisted by Recall.

## Supported formats

- Images: JPEG/JPG/JFIF, PNG/APNG, WebP, GIF, HEIC/HEIF/HIF, AVIF, BMP/DIB, TIFF, and ICO.
- Videos: MP4, M4V, MOV, AVI, MKV, WebM, WMV, FLV, 3GP/3G2, MPEG/MPG, MTS, and M2TS.
- Audio: MP3, WAV, FLAC, M4A, AAC, OGG/Vorbis, Opus, AIFF, ALAC, WMA, and AMR.

Static and animated image variants remain source images in the catalog. GIF, APNG, and WebP frame streams are inspected rather than classified by extension alone: a one-frame GIF is a `still`, a multi-frame GIF is an `animation`, and neither becomes a source `video`. Animated images are transcoded to a temporary MP4 only for multimodal embedding. HEIC/HEIF, AVIF, and other non-WebView still formats receive a persistent JPEG preview while the original remains untouched. JPEG/PNG originals up to 2 MB are embedded directly; larger stills and non-native formats use temporary derivatives bounded to a 1,536-pixel edge, with PNG retained for transparency and graphic-like content. Native videos up to 18 MB are embedded directly, while oversized or non-native videos use 720p, 1 Mbps visual-only MP4 derivatives. Long videos are split into complete overlapping visual segments, videos with audio receive independent 128 kbps AAC segments, MP3/M4A originals up to 4 MB are embedded directly, and lossless or oversized audio is normalized to temporary AAC/M4A. Every temporary derivative is removed after embedding, and originals are never modified. Generated video uses FFmpeg's native MPEG-4 encoder, so the release runtime does not require GPL-only `libx264`.

FFmpeg and FFprobe are required for HEIC/HEIF, AVIF, animated-image embedding, video thumbnails, and non-native video transcoding. During development, Recall automatically discovers and executes `ffmpeg` from `PATH`; keep the matching FFprobe in the same directory. `RECALL_FFMPEG_PATH` remains available as an explicit override. A distributable build places both target-specific executables beside the app or in its bundled `binaries` resource directory. Formats decoded directly by Rust (including JPEG, PNG, WebP, GIF, BMP, TIFF, and ICO) can still be cataloged without FFmpeg when no animation transcode is needed.

## Catalog format model

The SQLite row describes three separate things so derivative processing never changes what the original asset is:

- `media_type`: the broad source family (`image`, `video`, or `audio`).
- `source_format` and `mime_type`: the original container/encoding and original MIME type.
- `visual_kind`: how the original presents (`unknown`, `still`, `animation`, `video`, or `audio`), plus an optional `frame_count`.
- `preview_path`: an optional WebView-compatible derivative; `thumbnail_path` remains a separate small grid image.
- `embedding_mime_type`, `embedding_transform`, `embedding_duration_seconds`, and `embedding_truncated`: exactly what was sent for content embedding without persisting a temporary embedding path.

SQLite constraints and migration triggers reject impossible combinations such as an original `image` row whose `visual_kind` is `video`.

## Prerequisites

- Node.js 20 or newer
- Rust stable
- Windows: Microsoft C++ Build Tools with “Desktop development with C++”, a Windows SDK, and WebView2
- macOS: Xcode Command Line Tools
- FFmpeg and FFprobe for video/audio indexing

The Rust compiler alone is not enough on Windows: Tauri and native Rust dependencies require MSVC’s `link.exe` and Windows SDK import libraries.

## Develop

```powershell
npm ci
npm run tauri dev
```

On first launch, select a media folder. Recall scans recursively without following directory symlinks, extracts metadata and thumbnails, and emits progressive UI updates. Configure Gemini Embedding 2 in Settings when semantic search is needed.

For development, the key can be supplied without using the Settings UI:

```powershell
$env:RECALL_GEMINI_API_KEY = Read-Host "Gemini API key" -MaskInput
npm run tauri dev
Remove-Item Env:RECALL_GEMINI_API_KEY
```

## Verify

```powershell
npm run typecheck
npm run test:run
npm run build
cd src-tauri
cargo fmt --all -- --check
cargo test
```

## Diagnostics

Recall writes structured timing diagnostics to the terminal and to a persistent log:

```text
%LOCALAPPDATA%\com.recall.desktop\logs\recall.log
```

The log rotates at 10 MB and retains one `recall.previous.log`. The default level is `debug` for Recall code; override it with `RUST_LOG` when launching the app. For example, `RUST_LOG=recall_desktop=trace` enables the most detailed local diagnostics.

On Windows, follow the live log with:

```powershell
Get-Content "$env:LOCALAPPDATA\com.recall.desktop\logs\recall.log" -Wait
```

Timing events include startup and OS credential-store access, discovery, media preparation and FFmpeg, provider queueing and every Gemini HTTP attempt/backoff, embedding persistence, vector-index rebuilds, query embedding, vector retrieval, and result fusion. Events correlate work using generated request, upload, operation, media, and embedding-unit IDs. Logs omit API keys, query text, media contents, absolute personal-media paths, and provider response bodies; only safe properties such as lengths, MIME types, status codes, counts, and elapsed milliseconds are recorded.

The ignored 10,000-item benchmark inserts 20,000 768-dimensional vectors, builds persisted TurboQuant representations, and searches both indexes:

```powershell
cargo test --release benchmark_10k_dual_768_sqlite_vector_search -- --ignored --nocapture
```

[Gemini Embedding 2 uses Matryoshka Representation Learning](https://ai.google.dev/gemini-api/docs/embeddings#controlling-embedding-size), so Recall persists a choice of Google's recommended 768, 1,536, or 3,072 dimensions and sends it as `output_dimensionality`. The 768 default reduces vector storage and distance work by 4x versus 3,072. Reducing the setting preserves the compatible vector prefixes; increasing it clears only derived embeddings and marks media pending for a rescan because the missing suffix cannot be reconstructed. SQLite vector tables are rebuilt at the chosen dimension, while quantized data remains in the main database. Recall preloads it at startup, retrieves 4x the requested candidates, reranks those candidates using exact cosine distance over the authoritative Float32 BLOBs, and falls back to an exact scan whenever vector changes have not yet been re-quantized.

Ordinary tests use local fixtures and mocks and never call Gemini.

### Embedding throughput strategy and benchmarks

Indexing keeps up to 16 assets in flight while limiting metadata extraction, derivative generation, and FFmpeg work to the machine's available parallelism, capped at eight concurrent preparations. Completed micro-batches may overlap under a four-request background Gemini limit, with a separate global permit reserved for latency-sensitive queries. Concurrent metadata is coalesced into synchronous `batchEmbedContents` requests of up to 16 items; small JPEG/PNG inputs are coalesced into separate per-file embed requests without concatenating media. Queries bypass these queues. Scans of at least 1,000 assets embed the first 32 items interactively, then submit durable metadata jobs in groups of 512. Groups of 256 or more use Files API JSONL; smaller tails use inline async requests. Batch jobs and request hashes live in SQLite, are reconciled every 30 seconds, survive restart, reject stale results, and preserve per-item failures.

Run the repeatable local benchmark suite from the repository root:

```powershell
.\scripts\benchmark-embeddings.ps1
```

Reports and generated audio/video fixtures are written beneath the Git-ignored `.scratch` directory. The suite compares sequential versus production-concurrency preparation across the checked-in JPEG/GIF gallery and, when FFmpeg is available, generated WAV and MP4 fixtures. Set `RECALL_BENCHMARK_WORKERS` to test an explicit worker count. The suite also compares 64 sequential metadata calls with the 16-item synchronous micro-batcher. These are synthetic/local measurements, not provider latency claims. The ignored live Gemini test remains the provider contract check; use a separately budgeted gallery run to measure real request latency, quota behavior, cost, and retrieval quality at 768, 1,536, and 3,072 dimensions.

Pass `-FfmpegPath C:\path\to\ffmpeg.exe` for full modality preparation coverage. With `RECALL_GEMINI_API_KEY` set explicitly, pass `-LiveProvider` to run the single-request contract, a two-item async Batch API round trip, and a three-image cross-modal Recall@1 smoke benchmark. Live mode consumes API quota and may wait up to ten minutes for the Batch API job.

The live provider test is deliberately ignored. To run it without placing the key in shell history, enter it through a masked prompt in PowerShell 7:

```powershell
$env:RECALL_GEMINI_API_KEY = Read-Host "Gemini API key" -MaskInput
cd src-tauri
cargo test live_gemini_embedding_2_returns_configured_dimensions -- --ignored
# Optional: enqueues two real async requests and may poll for up to ten minutes.
cargo test live_gemini_async_embedding_batch_round_trip -- --ignored --nocapture
Remove-Item Env:RECALL_GEMINI_API_KEY
```

## Package

Windows releases use the immutable runtime definition in `scripts/ffmpeg-runtime.json`. It pins a BtbN x64 LGPL archive, release tag, archive layout, SHA-256, and exact build-recipe commit. The downloader rejects floating `latest` URLs, verifies the archive before extraction, then executes FFmpeg and FFprobe to confirm matching versions, LGPL configuration, and the native `mpeg4` and `aac` encoders.

Build the corresponding-source archive on Linux, WSL, or GitHub Actions with Docker, `jq`, and `zip` available:

```bash
bash scripts/build-ffmpeg-source-bundle.sh
```

Then build the self-contained Windows installer. `SourceUrl` must be the permanent URL where that exact source ZIP will remain available:

```powershell
$manifest = Get-Content scripts/ffmpeg-runtime.json -Raw | ConvertFrom-Json
$source = Join-Path ".scratch/ffmpeg-source" $manifest.windowsX64.source.assetName
.\scripts\package-windows-online.ps1 `
  -SourceArchivePath $source `
  -SourceUrl "https://github.com/OWNER/REPOSITORY/releases/download/v0.1.0/$($manifest.windowsX64.source.assetName)"
```

The source builder checks out the pinned BtbN recipe commit and archives its content-addressed dependency source cache together with the patches and rebuild recipe. Packaging records the binary archive URL and SHA-256, executable hashes, complete FFmpeg configuration, recipe commit, source URL, and source ZIP hash in `FFMPEG-PROVENANCE.json`. The installer bundles FFmpeg, FFprobe, the license, build README, provenance, and source ZIP under its private resources; it does not install FFmpeg globally or modify `PATH`.

Tagged GitHub releases build the source archive first, stage the verified runtime for the Windows Tauri build, and upload the same source ZIP beside the NSIS installer. A missing source artifact, changed runtime checksum, GPL/nonfree configuration, mismatched FFprobe, or missing encoder fails the release. The common Gyan `full_build` installed by WinGet remains suitable for local development but is intentionally rejected for redistribution. Release artifacts still require signing when a certificate is available and a clean-machine smoke test covering installation, bundled-runtime detection, image/video/audio indexing, HEIC/AVIF decoding, real opt-in Gemini search, opening/revealing originals, and restart persistence.

## Architecture

Rust services under `src-tauri/src` own filesystem access, metadata parsing, indexing, credentials, SQLite, vector search, and Tauri commands. Frontend JavaScript receives typed summaries and scoped asset paths only; it cannot request arbitrary filesystem paths.

The planned keyboard interaction model and default keymap are documented in [docs/keyboard-interaction-plan.md](docs/keyboard-interaction-plan.md).
