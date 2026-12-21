#!/usr/bin/env bash
set -euo pipefail

BIN="./target/release/klyro"
if [[ ! -x "$BIN" ]]; then
    BIN="./target/debug/klyro"
fi

if [[ ! -x "$BIN" ]]; then
    echo "Binário Klyro não encontrado. Execute: cargo build --release"
    exit 1
fi

BIN_DIR="$(cd "$(dirname "$BIN")" && pwd)"
CEF_DIR="${CEF_PATH:-$BIN_DIR}"
export CEF_PATH="$CEF_DIR"
export LD_LIBRARY_PATH="${BIN_DIR}:${CEF_DIR}${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

# X11/XWayland permite embedding windowed zero-copy na GPU (evita memcpy de frames na CPU).
export GDK_BACKEND=x11

# Aceleração de vídeo por hardware (AMD Radeon RX 6700 XT / radeonsi).
export LIBVA_DRIVER_NAME="${LIBVA_DRIVER_NAME:-radeonsi}"

exec "$BIN" "$@"
