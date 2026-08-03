param(
    [Parameter(Mandatory = $true)]
    [string]$SourceArchivePath,

    [Parameter(Mandatory = $true)]
    [uri]$SourceUrl,

    [string]$ManifestPath = (Join-Path $PSScriptRoot "ffmpeg-runtime.json"),
    [string]$CacheDirectory = (Join-Path (Split-Path -Parent $PSScriptRoot) ".scratch\ffmpeg-runtime"),

    [switch]$StageOnly
)

$ErrorActionPreference = "Stop"

$runtime = & (Join-Path $PSScriptRoot "fetch-ffmpeg-windows.ps1") `
    -ManifestPath $ManifestPath `
    -DestinationDirectory $CacheDirectory

& (Join-Path $PSScriptRoot "package-windows.ps1") `
    -FfmpegPath $runtime.Ffmpeg `
    -FfprobePath $runtime.Ffprobe `
    -SourceArchivePath $SourceArchivePath `
    -SourceUrl $SourceUrl `
    -LicensePath $runtime.License `
    -BuildReadmePath $runtime.BuildReadme `
    -RuntimeManifestPath $ManifestPath `
    -StageOnly:$StageOnly
