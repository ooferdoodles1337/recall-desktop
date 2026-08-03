# 100-file indexing benchmark

Use a fixed corpus of exactly 100 assets in an isolated Recall profile. Measure elapsed time from the scan request and calculate cost from Gemini usage metadata in `api_usage_events`.

## Corpus

Use 80 images and 20 videos:

| Class | Count | Coverage |
| --- | ---: | --- |
| Direct images | 50 | JPEG/PNG no more than 2 MB |
| Prepared images | 20 | JPEG/PNG over 2 MB |
| Transcoded images | 10 | HEIC, HEIF, AVIF, TIFF, or another supported non-native format |
| Short videos | 10 | No more than 30 seconds |
| Medium videos | 6 | 2-5 minutes |
| Long videos | 4 | 10-20 minutes, including audio |

Version a manifest containing relative path, media type, source format, bytes, video duration, whether video has audio, and SHA-256. Report total video duration because it affects preparation time and provider tokens much more than file count.

Do not use 100 copies of a small fixture as the headline result. That can test concurrency, but it does not represent derivative generation, upload, chunking, or a realistic token mix.

## Run modes

1. `local-preparation`: no provider calls; measures discovery, metadata, thumbnails, and FFmpeg derivatives.
2. `live-cold`: new database, empty thumbnail directory, and no existing Gemini files.
3. `live-rescan`: reuse the completed cold database and unchanged source; should incur no new embedding cost.

The 100-file run uses Recall's standard request path. Discounted async metadata batching begins only at 1,000 assets, so do not present this as a bulk-library price or extrapolate it to the batch path.

Use a release build. Record the commit, OS, CPU, RAM, storage, FFmpeg version, network/region, embedding dimensions, and model. Disable source monitoring and do not search during a measured scan. Use an isolated application-data directory or disposable OS account so unrelated usage events and batch reconciliation cannot contaminate the result.

Run local preparation five times and report the median. Start with one paid cold calibration. Only run three paid trials when provider-latency variance matters, and report total benchmark spend.

## Timing

Report:

- `catalog_ready_ms`: from issuing `scan_source` until the operation reaches a terminal state.
- `index_settled_ms`: from issuing `scan_source` through `vector indexes refreshed after indexing`.
- Ready, failed, and partial asset counts.
- Throughput: `ready assets / (index_settled_ms / 1000)`.

`catalog_ready_ms` is user-visible completion. `index_settled_ms` includes the final vector rebuild and is the whole-task regression metric.

From structured diagnostics, also report discovery time; per-item p50/p95/max by media type; preparation/FFmpeg time by transform; provider queue and HTTP time including retry/backoff; embedding persistence; and vector rebuild time. Preserve the raw log.

## Cost

Immediately before scanning:

```sql
SELECT COALESCE(MAX(id), 0) AS usage_start_id
FROM api_usage_events;
```

After the index settles:

```sql
SELECT
  billing_mode,
  request_kind,
  SUM(request_count) AS requests,
  SUM(text_tokens) AS text_tokens,
  SUM(image_tokens) AS image_tokens,
  SUM(audio_tokens) AS audio_tokens,
  SUM(video_tokens) AS video_tokens,
  SUM(other_tokens) AS other_tokens
FROM api_usage_events
WHERE id > :usage_start_id
GROUP BY billing_mode, request_kind
ORDER BY billing_mode, request_kind;
```

Apply the same July 2026 Gemini Embedding 2 list prices used by Recall:

```text
standard_usd =
  (text_tokens + other_tokens) * 0.20 / 1,000,000
  + image_tokens * 0.45 / 1,000,000
  + audio_tokens * 6.50 / 1,000,000
  + video_tokens * 12.00 / 1,000,000

batch_usd =
  (text_tokens + other_tokens) * 0.10 / 1,000,000
  + image_tokens * 0.225 / 1,000,000
  + audio_tokens * 3.25 / 1,000,000
  + video_tokens * 6.00 / 1,000,000
```

Returned usage metadata is authoritative; do not estimate final cost from uploaded bytes or duration. Retain tokens by modality so historical results can be repriced.

The usage table is not operation-scoped. Isolation and the `MAX(id)` boundary are required. Any query, connection test, reconciliation, or second scan during the window invalidates the cost result.

## Report

Store one JSON file per run beneath `.scratch/benchmarks` with:

- Schema version, run mode, commit, and corpus-manifest SHA-256.
- Corpus counts, bytes, formats, and total video duration.
- Environment and embedding configuration.
- Both elapsed times, status counts, throughput, and phase timings.
- Requests, tokens by modality and billing mode, and estimated USD.

Use this headline:

```text
100 assets (80 images / 20 videos, N video minutes)
catalog ready: Xm Ys
index settled: Xm Ys
ready: N/100
throughput: N.N assets/s
provider usage: N requests, N tokens
estimated cost: $N.NNNN
```

A valid run discovers all 100 files, has no unrelated API events, reaches `completed`, and explains every failed or partial asset.
