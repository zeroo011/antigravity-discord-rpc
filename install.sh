#!/usr/bin/env bash
set -euo pipefail

REPO="zeroo011/antigravity-discord-rpc"
BIN_NAME="antigravity-rpc"
INSTALL_DIR="${ANTIGRAVITY_RPC_INSTALL_DIR:-$HOME/.local/bin}"

echo "=== Antigravity Discord RPC Installer ==="

# Parse --from-source at any position and forward all other args to `antigravity-rpc install`
FROM_SOURCE=false
INSTALL_ARGS=()
for arg in "$@"; do
    if [ "$arg" = "--from-source" ]; then
        FROM_SOURCE=true
    else
        INSTALL_ARGS+=("$arg")
    fi
done

TMP_DIR=""
CARGO_TMP_ROOT=""
cleanup() {
    [ -n "$TMP_DIR" ] && rm -rf "$TMP_DIR"
    [ -n "$CARGO_TMP_ROOT" ] && rm -rf "$CARGO_TMP_ROOT"
}
trap cleanup EXIT

detect_target() {
    local os arch
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Linux)  os="linux" ;;
        Darwin) os="macos" ;;
        *)
            echo "Error: Unsupported OS '$os'." >&2
            exit 1
            ;;
    esac

    case "$arch" in
        x86_64|amd64)  arch="x86_64" ;;
        aarch64|arm64) arch="aarch64" ;;
        *)
            echo "Error: Unsupported architecture '$arch'." >&2
            exit 1
            ;;
    esac

    if [ "$os" = "macos" ] && [ "$arch" = "aarch64" ]; then
        arch="arm64"
    fi

    echo "${os}-${arch}"
}

download_file() {
    local url="$1"
    local out="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "$url" -o "$out" 2>/dev/null
    elif command -v wget >/dev/null 2>&1; then
        wget -qO "$out" "$url" 2>/dev/null
    else
        return 1
    fi
}

# Atomically install binary via sibling temp file + rename (avoids ETXTBSY and ENOENT race for live hooks)
install_binary_atomic() {
    local src="$1"
    local dst="${INSTALL_DIR}/${BIN_NAME}"
    local stage="${INSTALL_DIR}/.${BIN_NAME}.stage.$$"
    cp "$src" "$stage"
    chmod 755 "$stage"
    mv -f "$stage" "$dst"
}

mkdir -p "$INSTALL_DIR"
TARGET="$(detect_target)"
ASSET="${BIN_NAME}-${TARGET}.tar.gz"
DOWNLOAD_URL="https://github.com/${REPO}/releases/latest/download/${ASSET}"

SCRIPT_DIR=""
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

installed=false

# 1. Try downloading prebuilt binary from GitHub Releases unless --from-source was requested
if [ "$FROM_SOURCE" = false ]; then
    TMP_DIR="$(mktemp -d)"
    echo "Downloading ${ASSET} from GitHub Releases..."
    if download_file "$DOWNLOAD_URL" "${TMP_DIR}/${ASSET}" \
        && tar -xzf "${TMP_DIR}/${ASSET}" -C "$TMP_DIR" 2>/dev/null \
        && [ -f "${TMP_DIR}/${BIN_NAME}" ]; then
        install_binary_atomic "${TMP_DIR}/${BIN_NAME}"
        installed=true
        echo "Installed prebuilt binary to ${INSTALL_DIR}/${BIN_NAME}"
    else
        echo "Prebuilt release asset not available for ${TARGET}; falling back to Cargo build..."
    fi
fi

# 2. Source build (explicit --from-source or fallback when release unavailable)
if [ "$installed" = false ]; then
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Error: Could not download prebuilt binary and 'cargo' is not installed." >&2
        echo "Install Rust (https://rustup.rs) or download a release binary from:" >&2
        echo "  https://github.com/${REPO}/releases" >&2
        exit 1
    fi

    if [ -n "$SCRIPT_DIR" ] && [ -f "$SCRIPT_DIR/Cargo.toml" ] \
        && grep -q 'name = "antigravity-rpc"' "$SCRIPT_DIR/Cargo.toml" 2>/dev/null; then
        echo "Building from local checkout ($SCRIPT_DIR) with Cargo..."
        (cd "$SCRIPT_DIR" && cargo build --release --locked)
        install_binary_atomic "$SCRIPT_DIR/target/release/${BIN_NAME}"
    else
        echo "Installing from GitHub repository via cargo..."
        CARGO_TMP_ROOT="$(mktemp -d)"
        cargo install --git "https://github.com/${REPO}.git" --locked --force --root "$CARGO_TMP_ROOT"
        install_binary_atomic "${CARGO_TMP_ROOT}/bin/${BIN_NAME}"
    fi
    installed=true
fi

# Ensure PATH hint
case ":$PATH:" in
    *":${INSTALL_DIR}:"*) ;;
    *)
        SHELL_RC="~/.bashrc"
        if [ "$(uname -s)" = "Darwin" ] || [ "${SHELL:-}" = "/bin/zsh" ] || [ "${SHELL:-}" = "/usr/bin/zsh" ]; then
            SHELL_RC="~/.zshrc"
        fi
        echo ""
        echo "Note: ${INSTALL_DIR} is not in your PATH. Add this to ${SHELL_RC}:"
        echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
        ;;
esac

echo ""
echo "Running '${BIN_NAME} install'..."
if [ "${#INSTALL_ARGS[@]}" -gt 0 ]; then
    "${INSTALL_DIR}/${BIN_NAME}" install "${INSTALL_ARGS[@]}"
else
    "${INSTALL_DIR}/${BIN_NAME}" install
fi
