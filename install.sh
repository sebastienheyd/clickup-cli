#!/bin/sh
# Installs the clickup-cli binary from GitHub releases.
#
#   curl -fsSL https://raw.githubusercontent.com/sebastienheyd/clickup-cli/main/install.sh | sh
#
# Options, also read from the environment:
#   --version vX.Y.Z   CLICKUP_CLI_VERSION       release to install (default: the latest)
#   --dir <path>       CLICKUP_CLI_INSTALL_DIR   where to put the binary (default: ~/.local/bin)
#
# Supported: Linux x86_64 and ARM64, macOS Apple Silicon and Intel.

set -eu

REPO="sebastienheyd/clickup-cli"
BIN="clickup-cli"

say() { printf '%s\n' "$*"; }
err() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

usage() {
    say "Usage: install.sh [--version vX.Y.Z] [--dir <path>]"
    say ""
    say "Installs $BIN from https://github.com/$REPO/releases"
    say "Default: the latest release, in ~/.local/bin."
}

detect_target() {
    os=$(uname -s)
    arch=$(uname -m)

    case "$arch" in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) err "unsupported architecture: $arch" ;;
    esac

    case "$os" in
        Linux) printf '%s-unknown-linux-musl' "$arch" ;;
        Darwin)
            # A shell running under Rosetta reports x86_64 on Apple Silicon:
            # install the native binary anyway.
            if [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
                arch=aarch64
            fi
            printf '%s-apple-darwin' "$arch"
            ;;
        *) err "unsupported system: $os (Linux and macOS only)" ;;
    esac
}

download() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 3 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1"
    else
        err "curl or wget is required"
    fi
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        err "sha256sum or shasum is required to check the download"
    fi
}

main() {
    version="${CLICKUP_CLI_VERSION:-latest}"
    dir="${CLICKUP_CLI_INSTALL_DIR:-$HOME/.local/bin}"

    while [ $# -gt 0 ]; do
        case "$1" in
            --version) [ $# -ge 2 ] || err "--version needs a value"; version="$2"; shift 2 ;;
            --dir) [ $# -ge 2 ] || err "--dir needs a value"; dir="$2"; shift 2 ;;
            -h | --help) usage; exit 0 ;;
            *) err "unknown option: $1 (see --help)" ;;
        esac
    done

    target=$(detect_target)
    archive="$BIN-$target.tar.gz"

    if [ "$version" = latest ]; then
        base="https://github.com/$REPO/releases/latest/download"
    else
        case "$version" in v*) ;; *) version="v$version" ;; esac
        base="https://github.com/$REPO/releases/download/$version"
    fi
    # Mirror or local copy of the release files, for tests.
    base="${CLICKUP_CLI_DOWNLOAD_URL:-$base}"

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT INT TERM

    say "Downloading $archive ($version)..."
    download "$base/$archive" "$tmp/$archive" || err "download failed: $base/$archive"
    download "$base/SHA256SUMS" "$tmp/SHA256SUMS" || err "download failed: $base/SHA256SUMS"

    expected=$(awk -v f="$archive" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
    [ -n "$expected" ] || err "$archive is not listed in SHA256SUMS"
    actual=$(sha256 "$tmp/$archive")
    [ "$expected" = "$actual" ] || err "checksum mismatch for $archive"

    tar -xzf "$tmp/$archive" -C "$tmp"
    mkdir -p "$dir"
    # Through a temporary name, so that a running clickup-cli is never left
    # half-written.
    cp "$tmp/$BIN-$target/$BIN" "$dir/.$BIN.new"
    chmod 755 "$dir/.$BIN.new"
    mv -f "$dir/.$BIN.new" "$dir/$BIN"

    say "Installed $("$dir/$BIN" --version) to $dir/$BIN"

    case ":$PATH:" in
        *":$dir:"*) ;;
        *)
            say ""
            say "$dir is not in your PATH. Add this line to your shell profile:"
            say "  export PATH=\"$dir:\$PATH\""
            ;;
    esac
}

# Everything runs from here, so that a download cut short runs nothing.
main "$@"
