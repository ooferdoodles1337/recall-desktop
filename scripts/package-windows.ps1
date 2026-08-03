param(
    [Parameter(Mandatory = $true)]
    [string]$FfmpegPath,

    [Parameter(Mandatory = $true)]
    [string]$FfprobePath,

    [Parameter(Mandatory = $true)]
    [string]$SourceArchivePath,

    [Parameter(Mandatory = $true)]
    [uri]$SourceUrl,

    [string]$LicensePath,

    [string]$BuildReadmePath,

    [string]$RuntimeManifestPath,

    [switch]$StageOnly
)

$ErrorActionPreference = "Stop"

function Resolve-PhysicalFilePath {
    param([Parameter(Mandatory = $true)][string]$Path)

    $resolved = (Resolve-Path -LiteralPath $Path).Path
    $item = Get-Item -LiteralPath $resolved -Force
    while ($item.LinkType -and $item.Target) {
        $target = @($item.Target)[0]
        if (-not [System.IO.Path]::IsPathRooted($target)) {
            $target = Join-Path $item.DirectoryName $target
        }
        $resolved = (Resolve-Path -LiteralPath $target).Path
        $item = Get-Item -LiteralPath $resolved -Force
    }
    return $item.FullName
}

$workspace = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$ffmpeg = Resolve-PhysicalFilePath $FfmpegPath
$ffprobe = Resolve-PhysicalFilePath $FfprobePath
$sourceArchive = (Resolve-Path -LiteralPath $SourceArchivePath).Path
$runtimeManifest = if ($RuntimeManifestPath) {
    Get-Content -LiteralPath (Resolve-Path -LiteralPath $RuntimeManifestPath).Path -Raw |
        ConvertFrom-Json
} else {
    $null
}

function Assert-CorrespondingSourceBundle {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,

        [object]$RuntimeManifest
    )

    $archive = [System.IO.Compression.ZipFile]::OpenRead($Path)
    try {
        $entries = @($archive.Entries.FullName)
        foreach ($required in @("README.txt", "ffmpeg-runtime.json")) {
            if ($required -notin $entries) {
                throw "The corresponding-source bundle is missing '$required'."
            }
        }
        if (-not ($entries | Where-Object { $_ -match "^downloads/.+\.tar\.xz$" })) {
            throw "The corresponding-source bundle contains no dependency source snapshots."
        }
        if ($RuntimeManifest) {
            $recipeCommit = $RuntimeManifest.windowsX64.buildRecipe.commit
            $ffmpegCommit = $RuntimeManifest.windowsX64.buildRecipe.ffmpegCommit
            foreach ($required in @(
                "BtbN-FFmpeg-Builds-$recipeCommit.tar.gz",
                "FFmpeg-$ffmpegCommit.tar.gz"
            )) {
                if ($required -notin $entries) {
                    throw "The corresponding-source bundle is missing '$required'."
                }
            }
        }
    }
    finally {
        $archive.Dispose()
    }
}

if (-not ($ffmpeg.EndsWith(".exe", [System.StringComparison]::OrdinalIgnoreCase))) {
    throw "FFmpeg must be a Windows executable."
}
if (-not ($ffprobe.EndsWith(".exe", [System.StringComparison]::OrdinalIgnoreCase))) {
    throw "FFprobe must be a Windows executable."
}
if ((Split-Path -Parent $ffmpeg) -ne (Split-Path -Parent $ffprobe)) {
    throw "FFmpeg and FFprobe must come from the same distribution directory."
}
if (-not ($sourceArchive.EndsWith(".zip", [System.StringComparison]::OrdinalIgnoreCase))) {
    throw "The complete corresponding-source bundle must be supplied as a .zip archive."
}
if ($SourceUrl.Scheme -ne "https") {
    throw "SourceUrl must be a permanent HTTPS URL."
}
Assert-CorrespondingSourceBundle -Path $sourceArchive -RuntimeManifest $runtimeManifest

$distributionRoot = Split-Path -Parent (Split-Path -Parent $ffmpeg)
$license = if ($LicensePath) {
    (Resolve-Path -LiteralPath $LicensePath).Path
} else {
    (Resolve-Path -LiteralPath (Join-Path $distributionRoot "LICENSE")).Path
}
$buildReadme = if ($BuildReadmePath) {
    (Resolve-Path -LiteralPath $BuildReadmePath).Path
} else {
    (Resolve-Path -LiteralPath (Join-Path $distributionRoot "README.txt")).Path
}

$ffmpegDescription = (& $ffmpeg -version 2>&1) -join "`n"
if ($LASTEXITCODE -ne 0) {
    throw "FFmpeg did not pass its version check."
}
$ffprobeDescription = (& $ffprobe -version 2>&1) -join "`n"
if ($LASTEXITCODE -ne 0) {
    throw "FFprobe did not pass its version check."
}
$ffmpegVersion = [regex]::Match($ffmpegDescription, "(?m)^ffmpeg version ([^\s]+)").Groups[1].Value
$ffprobeVersion = [regex]::Match($ffprobeDescription, "(?m)^ffprobe version ([^\s]+)").Groups[1].Value
if (-not $ffmpegVersion -or $ffmpegVersion -ne $ffprobeVersion) {
    throw "FFmpeg and FFprobe versions do not match."
}
$configuration = [regex]::Match($ffmpegDescription, "(?m)^configuration:\s*(.+)$").Groups[1].Value
if (-not $configuration) {
    throw "FFmpeg did not report its build configuration."
}
if ($configuration -match "(?:^|\s)--enable-gpl(?:\s|$)") {
    throw "Release packaging rejects GPL-enabled FFmpeg builds. Supply an LGPL build without --enable-gpl."
}
if ($configuration -match "(?:^|\s)--enable-nonfree(?:\s|$)") {
    throw "Release packaging rejects unredistributable FFmpeg builds using --enable-nonfree."
}

$encoders = (& $ffmpeg -hide_banner -encoders 2>&1) -join "`n"
if ($LASTEXITCODE -ne 0) {
    throw "FFmpeg did not report its encoders."
}
foreach ($encoder in @("mpeg4", "aac")) {
    if ($encoders -notmatch "(?m)^\s*[A-Z\.]{6}\s+$encoder\s") {
        throw "The FFmpeg build is missing the required '$encoder' encoder."
    }
}

$staging = Join-Path $workspace "src-tauri\target\package-resources"
$stagedFfmpeg = Join-Path $staging "ffmpeg.exe"
$stagedFfprobe = Join-Path $staging "ffprobe.exe"
$stagedLicense = Join-Path $staging "FFMPEG-LICENSE.txt"
$stagedReadme = Join-Path $staging "FFMPEG-README.txt"
$stagedSource = Join-Path $staging "FFMPEG-SOURCE.zip"
$stagedProvenance = Join-Path $staging "FFMPEG-PROVENANCE.json"
New-Item -ItemType Directory -Force -Path $staging | Out-Null

$provenance = [ordered]@{
    version = $ffmpegVersion
    license = if ($configuration -match "(?:^|\s)--enable-version3(?:\s|$)") { "LGPLv3+" } else { "LGPLv2.1+" }
    sourceUrl = $SourceUrl.AbsoluteUri
    configuration = $configuration
    files = [ordered]@{
        "ffmpeg.exe" = (Get-FileHash -LiteralPath $ffmpeg -Algorithm SHA256).Hash.ToLowerInvariant()
        "ffprobe.exe" = (Get-FileHash -LiteralPath $ffprobe -Algorithm SHA256).Hash.ToLowerInvariant()
        "FFMPEG-SOURCE.zip" = (Get-FileHash -LiteralPath $sourceArchive -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}
if ($runtimeManifest) {
    if ($runtimeManifest.schemaVersion -ne 1) {
        throw "Unsupported FFmpeg runtime manifest schema: $($runtimeManifest.schemaVersion)"
    }
    $ffmpegCommit = $runtimeManifest.windowsX64.buildRecipe.ffmpegCommit
    if (-not $ffmpegCommit -or -not $ffmpegVersion.Contains($ffmpegCommit.Substring(0, 10))) {
        throw "The FFmpeg executable version does not match the pinned core commit."
    }
    $provenance.provider = $runtimeManifest.windowsX64.provider
    $provenance.binaryArchive = [ordered]@{
        releaseTag = $runtimeManifest.windowsX64.binary.releaseTag
        name = $runtimeManifest.windowsX64.binary.assetName
        url = $runtimeManifest.windowsX64.binary.url
        sha256 = $runtimeManifest.windowsX64.binary.sha256
    }
    $provenance.buildRecipe = $runtimeManifest.windowsX64.buildRecipe
}

try {
    Copy-Item -LiteralPath $ffmpeg -Destination $stagedFfmpeg -Force
    Copy-Item -LiteralPath $ffprobe -Destination $stagedFfprobe -Force
    Copy-Item -LiteralPath $license -Destination $stagedLicense -Force
    Copy-Item -LiteralPath $buildReadme -Destination $stagedReadme -Force
    Copy-Item -LiteralPath $sourceArchive -Destination $stagedSource -Force
    $provenance | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $stagedProvenance -Encoding utf8NoBOM
    if ($StageOnly) {
        Write-Host "Staged verified FFmpeg release resources in $staging"
    } else {
        npm run tauri -- build --config src-tauri/tauri.package-windows.conf.json
    }
}
finally {
    if (-not $StageOnly) {
        Remove-Item -LiteralPath $stagedFfmpeg -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $stagedFfprobe -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $stagedLicense -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $stagedReadme -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $stagedSource -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $stagedProvenance -Force -ErrorAction SilentlyContinue
    }
}
