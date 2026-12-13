#!/bin/sh
set -eu

case "$(uname -m)" in
  x86_64|amd64)
    APPIMAGE_ARCH=x86_64
    ;;
  aarch64|arm64)
    APPIMAGE_ARCH=aarch64
    ;;
  *)
    echo "Unsupported architecture: $(uname -m)" >&2
    exit 1
    ;;
esac

LINUXDEPLOY="linuxdeploy-${APPIMAGE_ARCH}.AppImage"
VERSION="${VERSION:-${GITHUB_REF_NAME:-dev}}"
export VERSION
export LDAI_UPDATE_INFORMATION="gh-releases-zsync|SayukiDev|WayvrLiteMd3|latest|WayVR-*-${APPIMAGE_ARCH}.AppImage.zsync"

echo "Packaging AppImage for ${APPIMAGE_ARCH}"

"./${LINUXDEPLOY}" \
  -dwayvr.desktop \
  -iwayvr.png \
  --appdir="${APPDIR}" \
  --output appimage \
  --exclude-library '*libpipewire*'

