param(
    [string]$OutputDirectory = ".scratch\benchmarks",
    [string]$FfmpegPath,
    [switch]$LiveProvider
)

$ErrorActionPreference = "Stop"
$repository = Split-Path -Parent $PSScriptRoot
$outputRoot = Join-Path $repository $OutputDirectory
New-Item -ItemType Directory -Force $outputRoot | Out-Null
$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$reportPath = Join-Path $outputRoot "metadata-microbatch-$timestamp.json"
$mediaReportPath = Join-Path $outputRoot "media-preparation-$timestamp.json"
$qualityReportPath = Join-Path $outputRoot "live-image-quality-$timestamp.json"
$fixtureRoot = Join-Path $repository ".scratch\fixtures\embedding-benchmark-$timestamp"
New-Item -ItemType Directory -Force $fixtureRoot | Out-Null
Copy-Item (Join-Path $repository "test-data\sample-gallery\*") $fixtureRoot

$ffmpeg = if ($FfmpegPath) { Get-Item -LiteralPath $FfmpegPath } else { Get-Command ffmpeg -ErrorAction SilentlyContinue }
if ($ffmpeg) {
    $ffmpegExecutable = if ($ffmpeg.Source) { $ffmpeg.Source } else { $ffmpeg.FullName }
    $env:RECALL_FFMPEG_PATH = $ffmpegExecutable
    & $ffmpegExecutable -hide_banner -loglevel error -y -f lavfi -i "sine=frequency=440:duration=8" (Join-Path $fixtureRoot "09_synthetic_audio.wav")
    if ($LASTEXITCODE -ne 0) { throw "Could not generate the audio fixture" }
    & $ffmpegExecutable -hide_banner -loglevel error -y -f lavfi -i "testsrc=size=640x360:rate=24:duration=8" -f lavfi -i "sine=frequency=660:duration=8" -c:v mpeg4 -c:a aac -shortest (Join-Path $fixtureRoot "10_synthetic_video.mp4")
    if ($LASTEXITCODE -ne 0) { throw "Could not generate the video fixture" }
} else {
    Write-Warning "FFmpeg was not found; the representative benchmark will cover directly decoded still images only."
}

$env:RECALL_BENCHMARK_OUTPUT = $reportPath
$env:RECALL_BENCHMARK_FIXTURES = $fixtureRoot
$env:RECALL_MEDIA_BENCHMARK_OUTPUT = $mediaReportPath
$env:RECALL_QUALITY_BENCHMARK_OUTPUT = $qualityReportPath

Push-Location (Join-Path $repository "src-tauri")
try {
    cargo test benchmark_metadata_microbatch_throughput -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw "Metadata benchmark failed with exit code $LASTEXITCODE" }
    cargo test benchmark_representative_media_preparation -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw "Media preparation benchmark failed with exit code $LASTEXITCODE" }
    if ($LiveProvider) {
        if (-not $env:RECALL_GEMINI_API_KEY) { throw "LiveProvider requires RECALL_GEMINI_API_KEY" }
        cargo test live_gemini_embedding_2_returns_configured_dimensions -- --ignored --nocapture
        if ($LASTEXITCODE -ne 0) { throw "Live embedding contract test failed with exit code $LASTEXITCODE" }
        cargo test live_gemini_async_embedding_batch_round_trip -- --ignored --nocapture
        if ($LASTEXITCODE -ne 0) { throw "Live Batch API test failed with exit code $LASTEXITCODE" }
        cargo test live_gemini_image_retrieval_quality_smoke -- --ignored --nocapture
        if ($LASTEXITCODE -ne 0) { throw "Live quality benchmark failed with exit code $LASTEXITCODE" }
    }
}
finally {
    Pop-Location
    Remove-Item Env:RECALL_BENCHMARK_OUTPUT -ErrorAction SilentlyContinue
    Remove-Item Env:RECALL_BENCHMARK_FIXTURES -ErrorAction SilentlyContinue
    Remove-Item Env:RECALL_MEDIA_BENCHMARK_OUTPUT -ErrorAction SilentlyContinue
    Remove-Item Env:RECALL_FFMPEG_PATH -ErrorAction SilentlyContinue
    Remove-Item Env:RECALL_QUALITY_BENCHMARK_OUTPUT -ErrorAction SilentlyContinue
}

Write-Output "Metadata benchmark report: $reportPath"
Write-Output "Media preparation report: $mediaReportPath"
Write-Output "Fixture directory: $fixtureRoot"
if ($LiveProvider) { Write-Output "Live retrieval-quality report: $qualityReportPath" }
