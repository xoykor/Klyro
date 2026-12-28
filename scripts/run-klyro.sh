#!/usr/bin/env bash
set -euo pipefail

# Garante binários instalados no perfil do usuário (ex.: ~/.local/bin/bw) mesmo quando iniciado pelo lançador do desktop.
for extra_bin in "$HOME/.local/bin" "$HOME/.cargo/bin"; do
    if [[ -d "$extra_bin" && ":${PATH:-}:" != *":${extra_bin}:"* ]]; then
        export PATH="${extra_bin}${PATH:+:$PATH}"
    fi
done

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${ROOT_DIR}/target/release/klyro"
if [[ ! -x "$BIN" ]]; then
    BIN="${ROOT_DIR}/target/debug/klyro"
fi

if [[ ! -x "$BIN" ]]; then
    echo "Binário Klyro não encontrado. Execute: cargo build --release --features klyro/cef-backend"
    exit 1
fi

BIN_DIR="$(cd "$(dirname "$BIN")" && pwd)"
if [[ -z "${CEF_PATH:-}" && -f "/usr/lib/cef/libcef.so" ]]; then
    CEF_DIR="/usr/lib/cef"
    export CEF_PATH="$CEF_DIR"
    export LD_LIBRARY_PATH="${CEF_DIR}:${BIN_DIR}${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
else
    CEF_DIR="${CEF_PATH:-$BIN_DIR}"
    export CEF_PATH="$CEF_DIR"
    export LD_LIBRARY_PATH="${BIN_DIR}:${CEF_DIR}${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
fi

# X11/XWayland permite embedding windowed zero-copy na GPU (evita memcpy de frames na CPU).
export GDK_BACKEND=x11

# Garante teclas mortas (acentos PT-BR: á, é, ã, ç...) nos inputs GTK4 sem IBus/Fcitx.
export GTK_IM_MODULE="${GTK_IM_MODULE:-simple}"

# Aceleração de vídeo por hardware (AMD Radeon RX 6700 XT / radeonsi).
export LIBVA_DRIVER_NAME="${LIBVA_DRIVER_NAME:-radeonsi}"

exec "$BIN" "$@"
