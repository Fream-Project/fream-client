#!/usr/bin/env bash
# Runs INSIDE the build container: /src = the client folder (read-only), /work = cached workspace,
# /out = output folder on the host.
set -euo pipefail

echo "==> Syncing sources"
mkdir -p /work/client
rsync -a --delete \
    --exclude node_modules --exclude .svelte-kit --exclude build \
    --exclude src-tauri/target --exclude src-tauri/binaries \
    --exclude fream-capture/target --exclude 'appimage/out' \
    /src/ /work/client/
cd /work/client

echo "==> npm ci"
npm ci --no-audit --no-fund

# Ubuntu keeps the GStreamer plugins in the multiarch dir; point linuxdeploy's GStreamer plugin there
# (otherwise it bundles nothing usable). Stripping is not needed.
export NO_STRIP=true
export GSTREAMER_PLUGINS_DIR=/usr/lib/x86_64-linux-gnu/gstreamer-1.0
export GSTREAMER_HELPERS_DIR=/usr/lib/x86_64-linux-gnu/gstreamer1.0/gstreamer-1.0

echo "==> tauri build (AppImage)"
npx tauri build --bundles appimage

# Libraries that must match the TARGET system's graphics driver stack are taken from the system instead:
# * libwayland-*: Mesa's libEGL on newer systems (Arch based) needs a newer libwayland; the bundled one made
#   WebKit abort with "Could not create default EGL display: EGL_BAD_PARAMETER" (reproduced in an Arch container).
# * libva*: the VA-API driver of the system must be loaded by a matching libva (hardware H.264).
# * libvulkan: the Vulkan loader must match the system's ICDs.
# * libpipewire-0.3: it loads its SPA plugins from a path compiled in at build time (Ubuntu:
#   /usr/lib/x86_64-linux-gnu/spa-0.2), which does not exist on other distributions (Arch based: /usr/lib/spa-0.2,
#   Fedora: /usr/lib64/spa-0.2) -> "pw_loop_new: can't make support.system handle", screen capture gets no frame.
#   It must also match the running PipeWire daemon. Every system that can screen-cast has its own libpipewire.
# Tauri names the AppDir and the AppImage after productName and version of tauri.conf.json
product=$(node -p "require('./src-tauri/tauri.conf.json').productName")
version=$(node -p "require('./src-tauri/tauri.conf.json').version")
bundle=src-tauri/target/release/bundle/appimage
appdir="$bundle/$product.AppDir"
out="$bundle/${product}_${version}_amd64.AppImage"
if [ ! -d "$appdir" ]; then
    echo "AppDir $appdir not found, contents of $bundle:" >&2
    ls -la "$bundle" >&2
    exit 1
fi
echo "==> removing driver-stack libraries from the AppDir"
rm -fv "$appdir"/usr/lib/libwayland-*.so* "$appdir"/usr/lib/libva*.so* "$appdir"/usr/lib/libvulkan.so* \
    "$appdir"/usr/lib/libpipewire-0.3.so*
rm -f "$out"
# Readable/executable for every user, the build runs as root, the AppImage as a normal user
chmod -R a+rX "$appdir"
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 appimagetool --no-appstream "$appdir" "$out"

mkdir -p /out
cp -v "$out" /out/
echo "==> highest glibc version required by the bundle:"
find "$appdir" -type f \( -name '*.so*' -o -path '*/usr/bin/*' \) -exec objdump -T {} + 2>/dev/null \
    | grep -o 'GLIBC_2\.[0-9]*' | sort -t. -k2 -n | tail -1 || true
