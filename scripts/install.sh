#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="Shellbay.app"
BUNDLE_SRC="${ROOT_DIR}/target/${APP_NAME}"
INSTALL_DIR="${INSTALL_DIR:-/Applications}"
DEST_APP="${INSTALL_DIR}/${APP_NAME}"
SKIP_BUILD=0

for arg in "$@"; do
  case "${arg}" in
    --skip-build)
      SKIP_BUILD=1
      ;;
    -h|--help)
      cat <<EOF
Usage: $(basename "$0") [--skip-build]

Builds (unless --skip-build is passed) and installs ${APP_NAME} into ${INSTALL_DIR}.

Environment variables:
  INSTALL_DIR        Target Applications directory (default: /Applications)
  CODESIGN_IDENTITY  Signing identity passed to scripts/bundle.sh (default: ad-hoc "-")
EOF
      exit 0
      ;;
    *)
      echo "error: unknown option '${arg}'" >&2
      exit 1
      ;;
  esac
done

if pgrep -x shellbay >/dev/null 2>&1; then
  echo "error: Shellbay is currently running. Please quit Shellbay before installing." >&2
  exit 1
fi

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  "${ROOT_DIR}/scripts/bundle.sh"
fi

if [[ ! -d "${BUNDLE_SRC}" ]]; then
  echo "error: ${BUNDLE_SRC} not found. Run scripts/bundle.sh first or omit --skip-build." >&2
  exit 1
fi

echo "==> Installing ${APP_NAME} to ${DEST_APP}..."

USE_SUDO=0
CHECK_DIR="${INSTALL_DIR}"
if [[ ! -e "${CHECK_DIR}" ]]; then
  CHECK_DIR="$(dirname "${CHECK_DIR}")"
fi
if [[ ! -w "${CHECK_DIR}" ]]; then
  echo "==> ${INSTALL_DIR} requires elevated permissions; prompting with sudo..."
  USE_SUDO=1
fi

run_cmd() {
  if [[ "${USE_SUDO}" -eq 1 ]]; then
    sudo "$@"
  else
    "$@"
  fi
}

run_cmd mkdir -p "${INSTALL_DIR}"
run_cmd rm -rf "${DEST_APP}"
run_cmd ditto "${BUNDLE_SRC}" "${DEST_APP}"
run_cmd xattr -dr com.apple.quarantine "${DEST_APP}" 2>/dev/null || true

codesign --verify --deep --strict "${DEST_APP}"

echo "==> Installed ${DEST_APP} successfully."
echo "    Launch from Spotlight, Launchpad, or run: open -a Shellbay"
