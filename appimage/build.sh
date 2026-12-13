#!/usr/bin/env bash
# Builds the Fream AppImage in an Ubuntu 24.04 container (glibc 2.39) so it runs on older systems too
# (handheld Linux devices). Output: client/appimage/out/*.AppImage
# Needs podman (or docker: CONTAINER=docker npm run build:appimage).
set -euo pipefail
cd "$(dirname "$0")"
ENGINE="${CONTAINER:-podman}"
IMAGE=fream-appimage-builder

"$ENGINE" build -t "$IMAGE" -f Containerfile .
mkdir -p out
# label=disable: no SELinux relabeling of the project folder. The named volumes cache node_modules, the cargo
# registry and the build output between runs.
"$ENGINE" run --rm --security-opt label=disable \
    -v "$(cd .. && pwd)":/src:ro \
    -v "$(pwd)/out":/out \
    -v fream-appimage-work:/work \
    -v fream-appimage-cargo:/usr/local/cargo/registry \
    "$IMAGE" build-in-container.sh
echo "AppImage: $(ls -t out/*.AppImage | head -1)"
