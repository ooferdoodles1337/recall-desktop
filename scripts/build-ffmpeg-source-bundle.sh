#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE="$(cd "${SCRIPT_DIR}/.." && pwd)"
MANIFEST="${1:-${SCRIPT_DIR}/ffmpeg-runtime.json}"
OUTPUT_DIRECTORY="${2:-${WORKSPACE}/.scratch/ffmpeg-source}"

command -v docker >/dev/null 2>&1 || {
  echo "Docker is required to reproduce BtbN's corresponding-source cache." >&2
  exit 1
}
command -v jq >/dev/null 2>&1 || {
  echo "jq is required to read the FFmpeg runtime manifest." >&2
  exit 1
}
command -v zip >/dev/null 2>&1 || {
  echo "zip is required to create the corresponding-source archive." >&2
  exit 1
}

SCHEMA_VERSION="$(jq -r '.schemaVersion' "${MANIFEST}")"
[[ "${SCHEMA_VERSION}" == "1" ]] || {
  echo "Unsupported FFmpeg runtime manifest schema: ${SCHEMA_VERSION}" >&2
  exit 1
}

REPOSITORY="$(jq -r '.windowsX64.buildRecipe.repository' "${MANIFEST}")"
RECIPE_REF="$(jq -r '.windowsX64.buildRecipe.ref' "${MANIFEST}")"
RECIPE_COMMIT="$(jq -r '.windowsX64.buildRecipe.commit' "${MANIFEST}")"
FFMPEG_REPOSITORY="$(jq -r '.windowsX64.buildRecipe.ffmpegRepository' "${MANIFEST}")"
FFMPEG_COMMIT="$(jq -r '.windowsX64.buildRecipe.ffmpegCommit' "${MANIFEST}")"
TARGET="$(jq -r '.windowsX64.buildRecipe.target' "${MANIFEST}")"
VARIANT="$(jq -r '.windowsX64.buildRecipe.variant' "${MANIFEST}")"
SOURCE_ASSET="$(jq -r '.windowsX64.source.assetName' "${MANIFEST}")"
mapfile -t ADDINS < <(jq -r '.windowsX64.buildRecipe.addins[]' "${MANIFEST}")

mkdir -p "${OUTPUT_DIRECTORY}"
RECIPE_DIRECTORY="${OUTPUT_DIRECTORY}/FFmpeg-Builds"
if [[ ! -d "${RECIPE_DIRECTORY}/.git" ]]; then
  git clone --branch "${RECIPE_REF}" "${REPOSITORY}" "${RECIPE_DIRECTORY}"
fi

git -C "${RECIPE_DIRECTORY}" fetch --depth 1 origin "refs/tags/${RECIPE_REF}:refs/tags/${RECIPE_REF}"
git -C "${RECIPE_DIRECTORY}" checkout --detach "${RECIPE_COMMIT}"
ACTUAL_COMMIT="$(git -C "${RECIPE_DIRECTORY}" rev-parse HEAD)"
[[ "${ACTUAL_COMMIT}" == "${RECIPE_COMMIT}" ]] || {
  echo "Build recipe commit mismatch: expected ${RECIPE_COMMIT}, received ${ACTUAL_COMMIT}" >&2
  exit 1
}

(
  cd "${RECIPE_DIRECTORY}"
  ./download.sh
)

BUNDLE_ROOT="${OUTPUT_DIRECTORY}/bundle"
DOWNLOAD_ROOT="${BUNDLE_ROOT}/downloads"
rm -rf "${BUNDLE_ROOT}"
mkdir -p "${DOWNLOAD_ROOT}"

while IFS= read -r -d '' source_archive; do
  cp "${source_archive}" "${DOWNLOAD_ROOT}/"
done < <(find "${RECIPE_DIRECTORY}/.cache/downloads" -maxdepth 1 -type f -name '*.tar.xz' -print0)

SOURCE_COUNT="$(find "${DOWNLOAD_ROOT}" -maxdepth 1 -type f -name '*.tar.xz' | wc -l)"
[[ "${SOURCE_COUNT}" -gt 0 ]] || {
  echo "BtbN did not produce any dependency source snapshots." >&2
  exit 1
}

FFMPEG_DIRECTORY="${OUTPUT_DIRECTORY}/FFmpeg"
if [[ ! -d "${FFMPEG_DIRECTORY}/.git" ]]; then
  git clone --filter=blob:none --no-checkout "${FFMPEG_REPOSITORY}" "${FFMPEG_DIRECTORY}"
fi
git -C "${FFMPEG_DIRECTORY}" fetch --depth 1 origin "${FFMPEG_COMMIT}"
git -C "${FFMPEG_DIRECTORY}" checkout --detach "${FFMPEG_COMMIT}"
ACTUAL_FFMPEG_COMMIT="$(git -C "${FFMPEG_DIRECTORY}" rev-parse HEAD)"
[[ "${ACTUAL_FFMPEG_COMMIT}" == "${FFMPEG_COMMIT}" ]] || {
  echo "FFmpeg commit mismatch: expected ${FFMPEG_COMMIT}, received ${ACTUAL_FFMPEG_COMMIT}" >&2
  exit 1
}
git -C "${FFMPEG_DIRECTORY}" archive \
  --format=tar.gz \
  --output="${BUNDLE_ROOT}/FFmpeg-${FFMPEG_COMMIT}.tar.gz" \
  "${FFMPEG_COMMIT}"

git -C "${RECIPE_DIRECTORY}" archive \
  --format=tar.gz \
  --output="${BUNDLE_ROOT}/BtbN-FFmpeg-Builds-${RECIPE_COMMIT}.tar.gz" \
  "${RECIPE_COMMIT}"
cp "${MANIFEST}" "${BUNDLE_ROOT}/ffmpeg-runtime.json"

cat > "${BUNDLE_ROOT}/README.txt" <<EOF
Recall FFmpeg complete corresponding-source bundle

This archive contains the exact source snapshots downloaded by the pinned
BtbN FFmpeg build recipe, plus that recipe and Recall's runtime manifest.

Build recipe repository: ${REPOSITORY}
Build recipe ref: ${RECIPE_REF}
Build recipe commit: ${RECIPE_COMMIT}
FFmpeg repository: ${FFMPEG_REPOSITORY}
FFmpeg commit: ${FFMPEG_COMMIT}
Target: ${TARGET}
Variant: ${VARIANT}
Add-ins: ${ADDINS[*]}

The FFmpeg tarball is the exact core revision reported by the packaged binary.
The downloads directory contains content-addressed dependency source snapshots
produced by BtbN's download.sh for this recipe. Rebuild instructions are in the
archived BtbN repository.
EOF

SOURCE_ARCHIVE="${OUTPUT_DIRECTORY}/${SOURCE_ASSET}"
rm -f "${SOURCE_ARCHIVE}"
(
  cd "${BUNDLE_ROOT}"
  zip -q -9 -X -r "${SOURCE_ARCHIVE}" .
)

SOURCE_SHA256="$(sha256sum "${SOURCE_ARCHIVE}" | cut -d ' ' -f 1)"
printf '%s  %s\n' "${SOURCE_SHA256}" "${SOURCE_ASSET}" > "${SOURCE_ARCHIVE}.sha256"
echo "Created ${SOURCE_ARCHIVE}"
echo "SHA-256 ${SOURCE_SHA256}"
