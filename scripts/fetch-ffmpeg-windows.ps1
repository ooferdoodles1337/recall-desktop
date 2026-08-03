param(
    [string]$ManifestPath = (Join-Path $PSScriptRoot "ffmpeg-runtime.json"),
    [string]$DestinationDirectory = (Join-Path (Split-Path -Parent $PSScriptRoot) ".scratch\ffmpeg-runtime")
)

$ErrorActionPreference = "Stop"

function Assert-Sha256 {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,

        [Parameter(Mandatory = $true)]
        [string]$Expected
    )

    $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $Expected.ToLowerInvariant()) {
        throw "SHA-256 mismatch for '$Path'. Expected $Expected but received $actual."
    }
}

function Invoke-CheckedExecutable {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,

        [Parameter(Mandatory = $true)]
        [string[]]$Arguments
    )

    $output = (& $Path @Arguments 2>&1) -join "`n"
    if ($LASTEXITCODE -ne 0) {
        throw "'$Path $($Arguments -join ' ')' failed with exit code $LASTEXITCODE."
    }
    return $output
}

$manifestFile = (Resolve-Path -LiteralPath $ManifestPath).Path
$manifest = Get-Content -LiteralPath $manifestFile -Raw | ConvertFrom-Json
if ($manifest.schemaVersion -ne 1) {
    throw "Unsupported FFmpeg runtime manifest schema: $($manifest.schemaVersion)"
}

$runtime = $manifest.windowsX64
$binary = $runtime.binary
if (-not $binary.url.StartsWith("https://github.com/BtbN/FFmpeg-Builds/releases/download/", [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "The pinned Windows runtime must use an HTTPS BtbN GitHub release URL."
}
if ($binary.url -match "/latest/") {
    throw "The Windows runtime URL must use an immutable release tag, not 'latest'."
}
if ($binary.sha256 -notmatch "^[a-fA-F0-9]{64}$") {
    throw "The Windows runtime manifest must contain a complete SHA-256 digest."
}

$destination = [System.IO.Path]::GetFullPath($DestinationDirectory)
New-Item -ItemType Directory -Force -Path $destination | Out-Null
$archive = Join-Path $destination $binary.assetName

if (Test-Path -LiteralPath $archive) {
    try {
        Assert-Sha256 -Path $archive -Expected $binary.sha256
    }
    catch {
        Remove-Item -LiteralPath $archive -Force
    }
}
if (-not (Test-Path -LiteralPath $archive)) {
    Write-Host "Downloading pinned FFmpeg runtime $($binary.assetName)"
    $partial = "$archive.partial"
    Remove-Item -LiteralPath $partial -Force -ErrorAction SilentlyContinue
    try {
        Invoke-WebRequest -Uri $binary.url -OutFile $partial
        Assert-Sha256 -Path $partial -Expected $binary.sha256
        Move-Item -LiteralPath $partial -Destination $archive -Force
    }
    finally {
        Remove-Item -LiteralPath $partial -Force -ErrorAction SilentlyContinue
    }
}

Assert-Sha256 -Path $archive -Expected $binary.sha256
$expanded = Join-Path $destination "expanded"
$distribution = Join-Path $expanded $binary.rootDirectory
$ffmpeg = Join-Path $distribution "bin\ffmpeg.exe"
$ffprobe = Join-Path $distribution "bin\ffprobe.exe"
$license = Join-Path $distribution "LICENSE.txt"

if (-not ((Test-Path -LiteralPath $ffmpeg) -and
          (Test-Path -LiteralPath $ffprobe) -and
          (Test-Path -LiteralPath $license))) {
    $temporary = Join-Path $destination "expanded.partial"
    Remove-Item -LiteralPath $temporary -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $temporary | Out-Null
    try {
        Expand-Archive -LiteralPath $archive -DestinationPath $temporary
        $temporaryDistribution = Join-Path $temporary $binary.rootDirectory
        foreach ($required in @(
            (Join-Path $temporaryDistribution "bin\ffmpeg.exe"),
            (Join-Path $temporaryDistribution "bin\ffprobe.exe"),
            (Join-Path $temporaryDistribution "LICENSE.txt")
        )) {
            if (-not (Test-Path -LiteralPath $required -PathType Leaf)) {
                throw "The verified FFmpeg archive is missing '$required'."
            }
        }
        Remove-Item -LiteralPath $expanded -Recurse -Force -ErrorAction SilentlyContinue
        Move-Item -LiteralPath $temporary -Destination $expanded
    }
    finally {
        Remove-Item -LiteralPath $temporary -Recurse -Force -ErrorAction SilentlyContinue
    }
}

$ffmpegDescription = Invoke-CheckedExecutable -Path $ffmpeg -Arguments @("-version")
$ffprobeDescription = Invoke-CheckedExecutable -Path $ffprobe -Arguments @("-version")
$ffmpegVersion = [regex]::Match($ffmpegDescription, "(?m)^ffmpeg version ([^\s]+)").Groups[1].Value
$ffprobeVersion = [regex]::Match($ffprobeDescription, "(?m)^ffprobe version ([^\s]+)").Groups[1].Value
if (-not $ffmpegVersion -or $ffmpegVersion -ne $ffprobeVersion) {
    throw "The pinned FFmpeg and FFprobe versions do not match."
}

$configuration = [regex]::Match($ffmpegDescription, "(?m)^configuration:\s*(.+)$").Groups[1].Value
if (-not $configuration) {
    throw "The pinned FFmpeg executable did not report its build configuration."
}
if ($configuration -match "(?:^|\s)--enable-gpl(?:\s|$)") {
    throw "The pinned FFmpeg runtime unexpectedly enables GPL components."
}
if ($configuration -match "(?:^|\s)--enable-nonfree(?:\s|$)") {
    throw "The pinned FFmpeg runtime unexpectedly enables nonfree components."
}

$encoders = Invoke-CheckedExecutable -Path $ffmpeg -Arguments @("-hide_banner", "-encoders")
foreach ($encoder in @("mpeg4", "aac")) {
    if ($encoders -notmatch "(?m)^\s*[A-Z\.]{6}\s+$encoder\s") {
        throw "The pinned FFmpeg runtime is missing the required '$encoder' encoder."
    }
}

$buildReadme = Join-Path $destination "FFMPEG-BUILD-README.txt"
@"
Recall bundled FFmpeg runtime

Provider: $($runtime.provider)
Release tag: $($binary.releaseTag)
Archive: $($binary.assetName)
Archive URL: $($binary.url)
Archive SHA-256: $($binary.sha256)
FFmpeg version: $ffmpegVersion
Build recipe: $($runtime.buildRecipe.repository) at $($runtime.buildRecipe.commit)

The installer includes ffmpeg.exe and ffprobe.exe from the verified archive.
See FFMPEG-LICENSE.txt for the runtime license and FFMPEG-PROVENANCE.json for
the hashes, build configuration, and corresponding-source location.
"@ | Set-Content -LiteralPath $buildReadme -Encoding utf8NoBOM

[pscustomobject]@{
    Archive = $archive
    ArchiveSha256 = $binary.sha256
    BuildReadme = $buildReadme
    Ffmpeg = $ffmpeg
    Ffprobe = $ffprobe
    License = $license
    Version = $ffmpegVersion
}
