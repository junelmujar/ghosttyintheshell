#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="Shellbay"
APP_BUNDLE="${ROOT_DIR}/target/${APP_NAME}.app"
CONTENTS_DIR="${APP_BUNDLE}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"
BINARY_SRC="${ROOT_DIR}/target/release/shellbay"
CODESIGN_IDENTITY="${CODESIGN_IDENTITY:--}"

export PATH="/opt/homebrew/bin:/usr/local/bin:${PATH}"

echo "==> Building release binary..."
cargo build --release --offline --manifest-path "${ROOT_DIR}/Cargo.toml"

if [[ ! -f "${BINARY_SRC}" ]]; then
  echo "error: release binary not found at ${BINARY_SRC}" >&2
  exit 1
fi

echo "==> Assembling ${APP_BUNDLE}..."
rm -rf "${APP_BUNDLE}"
mkdir -p "${MACOS_DIR}" "${RESOURCES_DIR}"

cp "${BINARY_SRC}" "${MACOS_DIR}/shellbay"
chmod +x "${MACOS_DIR}/shellbay"
cp "${ROOT_DIR}/Info.plist" "${CONTENTS_DIR}/Info.plist"
printf 'APPL????' > "${CONTENTS_DIR}/PkgInfo"

if [[ -f "${ROOT_DIR}/assets/AppIcon.icns" ]]; then
  cp "${ROOT_DIR}/assets/AppIcon.icns" "${RESOURCES_DIR}/AppIcon.icns"
fi

echo "==> Signing ${APP_BUNDLE} (identity: ${CODESIGN_IDENTITY})..."
codesign --force --deep --sign "${CODESIGN_IDENTITY}" "${APP_BUNDLE}"
codesign --verify --deep --strict "${APP_BUNDLE}"

SIZE="$(du -sh "${APP_BUNDLE}" | awk '{print $1}')"
echo "==> Done! Built signed bundle: ${APP_BUNDLE} (${SIZE})"
