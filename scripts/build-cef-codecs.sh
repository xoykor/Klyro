#!/usr/bin/env bash
set -euo pipefail

# Compila o CEF 158.0.7+g8900448+chromium-158.0.8127.108 com codecs proprietários
# (H.264, AAC, MP4, HLS) no HD de 500 GB via symlink sem espaços (/home/x/cef_build).
#
# Uso:
#   ./scripts/build-cef-codecs.sh --fetch-only   # só baixa depot_tools + Chromium + CEF + sysroot
#   ./scripts/build-cef-codecs.sh                # baixa (se faltar) e compila Release

HDD_DIR="/run/media/x/500 gb/cef-build"
LINK_DIR="$HOME/cef_build"
BRANCH="8127"
CHECKOUT="8900448"

export PATH="$HOME/.local/bin:$PATH"

if [[ ! -d "/run/media/x/500 gb" ]]; then
    echo "Erro: HD de 500 GB não está montado em /run/media/x/500 gb" >&2
    exit 1
fi

mkdir -p "$HDD_DIR"
ln -sfn "$HDD_DIR" "$LINK_DIR"

if [[ ! -f "$LINK_DIR/automate-git.py" ]]; then
    echo "==> Baixando automate-git.py..."
    curl -fsSL "https://bitbucket.org/chromiumembedded/cef/raw/master/tools/automate/automate-git.py" \
        -o "$LINK_DIR/automate-git.py"
fi

FETCH_ONLY=0
if [[ "${1:-}" == "--fetch-only" ]]; then
    FETCH_ONLY=1
fi

if [[ "$FETCH_ONLY" -eq 0 ]] && ! command -v gperf >/dev/null 2>&1; then
    echo "Erro: 'gperf' não encontrado. Instale com: sudo pacman -S --needed gperf" >&2
    exit 1
fi

# Flags otimizadas para 31 GiB RAM + 24 threads (sem ThinLTO e com symbol_level=1).
export CEF_USE_GN=1
export GN_DEFINES="is_official_build=true use_sysroot=true symbol_level=1 is_cfi=false use_thin_lto=false chrome_pgo_phase=0 proprietary_codecs=true ffmpeg_branding=Chrome"
export NINJA_STATUS="[%f/%t %p %e] "

ARGS=(
    --download-dir="$LINK_DIR"
    --depot-tools-dir="$LINK_DIR/depot_tools"
    --branch="$BRANCH"
    --checkout="$CHECKOUT"
    --no-chromium-history
    --no-debug-build
    --no-debug-tests
    --no-release-tests
    --x64-build
    --minimal-distrib-only
    --no-distrib-docs
    --no-distrib-symbols
    --no-distrib-archive
    --build-log-file
)

if [[ "$FETCH_ONLY" -eq 1 ]]; then
    ARGS+=(--no-build --no-distrib)
fi

echo "==> Diretório real: $HDD_DIR"
echo "==> Symlink sem espaços: $LINK_DIR"
echo "==> GN_DEFINES: $GN_DEFINES"
python3 "$LINK_DIR/automate-git.py" "${ARGS[@]}"

if [[ "$FETCH_ONLY" -eq 0 ]]; then
    echo ""
    echo "==> Build concluído! Distribuições geradas em:"
    ls -ld "$LINK_DIR/chromium/src/cef/binary_distrib"/cef_binary_* 2>/dev/null || true
    echo ""
    echo "Para instalar o novo libcef.so com H.264/AAC no Klyro:"
    echo "  cp -a \"<distrib>/Release/\"* target/release/"
    echo "  cp -a \"<distrib>/Resources/\"* target/release/"
    echo "  strings target/release/libcef.so | grep -m1 'vorbis,libopus,.*aac'"
fi
