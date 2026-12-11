#!/usr/bin/env bash
set -euo pipefail

REPO="feudracode/ia-lang"
BIN_DIR="${HOME}/.local/bin"
mkdir -p "$BIN_DIR"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LOCAL_BIN="${SCRIPT_DIR}/../target/release/ia"
LOCAL_LIB="${SCRIPT_DIR}/../target/release/libia_rt_native.a"

if [ -x "$LOCAL_BIN" ]; then
  echo "Installing local release build from ${LOCAL_BIN}..."
  cp "$LOCAL_BIN" "${BIN_DIR}/ia"
  chmod +x "${BIN_DIR}/ia"
  if [ -f "$LOCAL_LIB" ]; then
    cp "$LOCAL_LIB" "${BIN_DIR}/libia_rt_native.a"
  fi
else
  OS="$(uname -s)"
  ARCH="$(uname -m)"
  case "${OS}-${ARCH}" in
    Linux-x86_64) TARGET="linux-x86_64" ;;
    Darwin-arm64|Darwin-aarch64) TARGET="macos-aarch64" ;;
    *)
      echo "Unsupported platform ${OS}-${ARCH}; build from source with: cargo build --release -p ia-rt-native -p ia-cli" >&2
      exit 1
      ;;
  esac
  URL="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" | grep -oE "https://[^\"]+ia-[^\"]+-${TARGET}\.tar\.gz" | head -n1)"
  if [ -z "$URL" ]; then
    echo "Could not find release asset for ${TARGET}." >&2
    exit 1
  fi
  TMP_DIR="$(mktemp -d)"
  trap 'rm -rf "$TMP_DIR"' EXIT
  curl -fsSL "$URL" -o "${TMP_DIR}/ia.tar.gz"
  tar -xzf "${TMP_DIR}/ia.tar.gz" -C "$TMP_DIR"
  cp "${TMP_DIR}/ia" "${BIN_DIR}/ia"
  chmod +x "${BIN_DIR}/ia"
  if [ -f "${TMP_DIR}/libia_rt_native.a" ]; then
    cp "${TMP_DIR}/libia_rt_native.a" "${BIN_DIR}/libia_rt_native.a"
  fi
fi

"${BIN_DIR}/ia" self-install
echo "Ensure ${BIN_DIR} is in your PATH."
