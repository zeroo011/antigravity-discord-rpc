#!/usr/bin/env bash
set -euo pipefail

REPO="zeroo011/antigravity-discord-rpc"
BIN_NAME="antigravity-rpc"
INSTALL_DIR="${ANTIGRAVITY_RPC_INSTALL_DIR:-$HOME/.local/bin}"

echo "=== Antigravity Discord RPC Installer ==="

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

mkdir -p "$INSTALL_DIR"
TARGET="$(detect_target)"
ASSET="${BIN_NAME}-${TARGET}.tar.gz"
DOWNLOAD_URL="https://github.com/${REPO}/releases/latest/download/${ASSET}"

SCRIPT_DIR=""
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

installed=false

# 1. If running inside a local source checkout with Cargo, prefer building local code when --from-source is passed
if [ "${1:-}" = "--from-source" ] && [ -n "$SCRIPT_DIR" ] && [ -f "$SCRIPT_DIR/Cargo.toml" ]; then
    shift
    echo "Building from local source ($SCRIPT_DIR)..."
    (cd "$SCRIPT_DIR" && cargo build --release)
    # Use `install` instead of `cp` to atomically replace a running binary (avoids ETXTBSY)
    install -m 755 "$SCRIPT_DIR/target/release/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
    installed=true
fi

# 2. Try downloading prebuilt binary from GitHub Releases (curl or wget)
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

if [ "$installed" = false ]; then
    TMP_DIR="$(mktemp -d)"
    trap 'rm -rf "$TMP_DIR"' EXIT
    echo "Downloading ${ASSET} from GitHub Releases..."
    if download_file "$DOWNLOAD_URL" "${TMP_DIR}/${ASSET}"; then
        tar -xzf "${TMP_DIR}/${ASSET}" -C "$TMP_DIR"
        if [ -f "${TMP_DIR}/${BIN_NAME}" ]; then
            install -m 755 "${TMP_DIR}/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
            installed=true
            echo "Installed prebuilt binary to ${INSTALL_DIR}/${BIN_NAME}"
        fi
    else
        echo "Prebuilt release asset not available yet for ${TARGET}; falling back to local source build..."
    fi
fi

# 3. Fallback: build from source with Cargo
if [ "$installed" = false ]; then
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Error: Could not download prebuilt binary and 'cargo' is not installed." >&2
        echo "Install Rust (https://rustup.rs) or download a release binary from:" >&2
        echo "  https://github.com/${REPO}/releases" >&2
        exit 1
    fi

    if [ -n "$SCRIPT_DIR" ] && [ -f "$SCRIPT_DIR/Cargo.toml" ]; then
        echo "Building from local checkout with Cargo..."
        (cd "$SCRIPT_DIR" && cargo build --release)
        install -m 755 "$SCRIPT_DIR/target/release/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
    else
        echo "Installing from GitHub repository via cargo..."
        CARGO_TMP_ROOT="$(mktemp -d)"
        cargo install --git "https://github.com/${REPO}.git" --locked --force --root "$CARGO_TMP_ROOT"
        install -m 755 "${CARGO_TMP_ROOT}/bin/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
        rm -rf "$CARGO_TMP_ROOT"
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
"${INSTALL_DIR}/${BIN_NAME}" install "$@"
