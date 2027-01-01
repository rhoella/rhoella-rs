#!/bin/sh
# rhoella CLI installer for Linux and macOS (rhoella/rhoella-rs).
#
# Downloads the release archive for this OS/architecture
# (rhoella-<version>-<target>.tar.gz), verifies its published .sha256,
# and installs rhoella, rhoella-lsp and rhoella-mcp into an install
# directory (default $HOME/.local/bin). On Windows use install.ps1.
#
#   curl -fsSL https://raw.githubusercontent.com/rhoella/rhoella-rs/main/install.sh | sh
#
# Environment / flags:
#   RHOELLA_VERSION       release version to install (default: latest)
#   RHOELLA_INSTALL_DIR   install directory (default: $HOME/.local/bin)
#   RHOELLA_TARGET        release target override (e.g. x86_64-unknown-linux-musl)
#   RHOELLA_RELEASE_BASE  release download base (default:
#                         https://github.com/rhoella/rhoella-rs/releases/download;
#                         a local directory path or file:// URL is accepted)
#   --version VER, --dir DIR, --target TARGET, --dry-run|-n, --help|-h
#
# POSIX sh: runs under dash, busybox ash and macOS /bin/sh (bash 3.2).

set -eu

usage() {
  cat <<'USAGE'
usage: install.sh [--version VER] [--dir DIR] [--target TARGET] [--dry-run] [--help]

Installs the rhoella CLI (rhoella, rhoella-lsp, rhoella-mcp) on Linux and macOS.
Downloads rhoella-<version>-<target>.tar.gz from the GitHub Release, verifies
its published .sha256 and installs the three binaries into the install directory.

options:
  --version VER     release version to install (default: latest; "v0.3.82" is accepted)
  --dir DIR         install directory (default: $HOME/.local/bin)
  --target TARGET   release target override (default: detected from uname)
  --dry-run, -n     print what would be downloaded and installed, then exit
  --help, -h        show this help

environment:
  RHOELLA_VERSION, RHOELLA_INSTALL_DIR, RHOELLA_TARGET, RHOELLA_RELEASE_BASE
USAGE
}

die() {
  echo "rhoella: $1" >&2
  exit "${2:-1}"
}

version="${RHOELLA_VERSION:-}"
install_dir="${RHOELLA_INSTALL_DIR:-}"
target="${RHOELLA_TARGET:-}"
base="${RHOELLA_RELEASE_BASE:-https://github.com/rhoella/rhoella-rs/releases/download}"
dry_run=0

while [ $# -gt 0 ]; do
  case "$1" in
    -n|--dry-run) dry_run=1 ;;
    -h|--help) usage; exit 0 ;;
    --version)
      [ $# -ge 2 ] || die "--version needs a value" 2
      version="$2"; shift ;;
    --version=*) version="${1#--version=}" ;;
    --dir)
      [ $# -ge 2 ] || die "--dir needs a value" 2
      install_dir="$2"; shift ;;
    --dir=*) install_dir="${1#--dir=}" ;;
    --target)
      [ $# -ge 2 ] || die "--target needs a value" 2
      target="$2"; shift ;;
    --target=*) target="${1#--target=}" ;;
    *) die "unknown argument: $1 (try --help)" 2 ;;
  esac
  shift
done

# --- 1. resolve the version -----------------------------------------------

case "$version" in
  ""|latest|main)
    target_url="$(curl -fsSL -o /dev/null -w '%{url_effective}' \
      "https://github.com/rhoella/rhoella-rs/releases/latest" || true)"
    version="${target_url##*/tag/}"
    version="${version#v}"
    case "$version" in
      [0-9]*.[0-9]*.[0-9]*) ;;
      *) die "could not resolve the latest rhoella release (pass --version or RHOELLA_VERSION)" 1 ;;
    esac
    ;;
esac
version="${version#v}"
case "$version" in
  [0-9]*.[0-9]*.[0-9]*) ;;
  *) die "invalid version: $version (expected e.g. 0.3.82)" 2 ;;
esac

# --- 2. detect the release target -----------------------------------------

if [ -z "$target" ]; then
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Linux)
      libc=gnu
      if [ -f /etc/alpine-release ]; then
        libc=musl
      elif command -v ldd >/dev/null 2>&1 && ldd --version 2>&1 | grep -qi musl; then
        libc=musl
      fi
      case "$arch" in
        x86_64|amd64) target="x86_64-unknown-linux-$libc" ;;
        aarch64|arm64) target="aarch64-unknown-linux-$libc" ;;
        *) die "unsupported Linux architecture: $arch" 2 ;;
      esac
      ;;
    Darwin)
      case "$arch" in
        x86_64) target="x86_64-apple-darwin" ;;
        arm64|aarch64) target="aarch64-apple-darwin" ;;
        *) die "unsupported macOS architecture: $arch" 2 ;;
      esac
      ;;
    *)
      die "unsupported operating system: $os — this installer supports Linux and macOS; on Windows use install.ps1" 2
      ;;
  esac
fi

# --- 3. resolve the install directory -------------------------------------

if [ -z "$install_dir" ]; then
  if [ -n "${HOME:-}" ]; then
    install_dir="$HOME/.local/bin"
  elif [ -w /usr/local/bin ]; then
    install_dir="/usr/local/bin"
  else
    die "cannot choose an install directory (pass --dir or set RHOELLA_INSTALL_DIR)" 2
  fi
fi
# Expand a leading "~/" the way a shell would (the value came from --dir
# or the environment, so the shell did not).
# shellcheck disable=SC2088
case "$install_dir" in
  "~/"*) install_dir="$HOME/${install_dir#\~/}" ;;
esac

# --- 4. plan ----------------------------------------------------------------

name="rhoella-${version}-${target}"
case "$base" in
  http://*|https://*) is_local=0 ;;
  file://*) is_local=1; base="${base#file://}" ;;
  *) is_local=1 ;;
esac
url="$base/v$version/$name.tar.gz"

if [ "$dry_run" = 1 ]; then
  echo "rhoella: version $version, target $target"
  echo "rhoella: would download $url"
  echo "rhoella: would verify $url.sha256"
  echo "rhoella: would install rhoella, rhoella-lsp, rhoella-mcp into $install_dir"
  exit 0
fi

# --- 5. tool checks ---------------------------------------------------------

if [ "$is_local" = 0 ]; then
  command -v curl >/dev/null 2>&1 || die "curl is required to download the release archive" 1
fi
command -v tar >/dev/null 2>&1 || die "tar is required" 1
if command -v sha256sum >/dev/null 2>&1; then
  sha_tool=sha256sum
elif command -v shasum >/dev/null 2>&1; then
  sha_tool=shasum
else
  die "no sha256 tool found (need sha256sum or shasum)" 1
fi

# --- 6. download, verify, unpack -------------------------------------------

tmp="$(mktemp -d "${TMPDIR:-/tmp}/rhoella-install.XXXXXX")" || die "could not create a temporary directory" 1
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fetch() {
  if [ "$is_local" = 1 ]; then
    cp "$1" "$2"
  else
    curl -fsSL -o "$2" "$1"
  fi
}

echo "rhoella: downloading $url"
fetch "$url" "$tmp/$name.tar.gz" || die "download failed: $url" 1
fetch "$url.sha256" "$tmp/$name.tar.gz.sha256" || die "download failed: $url.sha256" 1

want="$(awk 'NR == 1 { print $1 }' "$tmp/$name.tar.gz.sha256" | tr '[:upper:]' '[:lower:]')"
if [ "${#want}" -ne 64 ]; then
  die "malformed sha256 file for $name.tar.gz" 1
fi
if [ "$sha_tool" = sha256sum ]; then
  got="$(sha256sum "$tmp/$name.tar.gz" | awk '{ print $1 }')"
else
  got="$(shasum -a 256 "$tmp/$name.tar.gz" | awk '{ print $1 }')"
fi
got="$(printf '%s' "$got" | tr '[:upper:]' '[:lower:]')"
if [ "$want" != "$got" ]; then
  die "checksum mismatch for $name.tar.gz (expected $want, got $got)" 1
fi

mkdir -p "$tmp/unpack"
tar -xzf "$tmp/$name.tar.gz" -C "$tmp/unpack" || die "could not extract $name.tar.gz" 1
src_dir="$tmp/unpack/$name"
for bin in rhoella rhoella-lsp rhoella-mcp; do
  if [ ! -f "$src_dir/$bin" ]; then
    die "the $name.tar.gz archive did not contain $bin" 1
  fi
done

# --- 7. install -------------------------------------------------------------

mkdir -p "$install_dir" || die "could not create the install directory: $install_dir" 1
for bin in rhoella rhoella-lsp rhoella-mcp; do
  cp "$src_dir/$bin" "$install_dir/.$bin.tmp.$$" || die "could not install $bin into $install_dir" 1
  chmod 755 "$install_dir/.$bin.tmp.$$" || die "could not chmod $bin" 1
  mv -f "$install_dir/.$bin.tmp.$$" "$install_dir/$bin" || die "could not move $bin into place" 1
done

echo "rhoella: installed rhoella, rhoella-lsp and rhoella-mcp into $install_dir"
"$install_dir/rhoella" version 2>&1 || true
"$install_dir/rhoella-lsp" --version 2>&1 || true
"$install_dir/rhoella-mcp" --version 2>&1 || true

case ":${PATH:-}:" in
  *":$install_dir:"*) ;;
  *)
    echo "rhoella: note: $install_dir is not on your PATH — add it with: export PATH=\"$install_dir:\$PATH\""
    ;;
esac
