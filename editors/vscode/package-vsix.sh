#!/usr/bin/env bash
# Package the Rhoella VS Code extension (editors/vscode) into a .vsix.
#
#   package-vsix.sh [VERSION] [--platform <platform-key> --lsp <path>]
#
# VERSION defaults to the crate version in the repository Cargo.toml
# (the release tag). The universal package lands in
# dist/rhoella-lang-<VERSION>.vsix. With --platform and --lsp, the
# rhoella-lsp binary is bundled under bin/<platform-key>/ — the path the
# extension's bundledPath() resolves at runtime (process.platform +
# process.arch: linux-x64, linux-arm64, darwin-x64, darwin-arm64,
# win32-x64, win32-arm64) — and the package lands in
# dist/rhoella-lang-<VERSION>-<platform-key>.vsix. The checked-in
# package.json keeps its own version and the bundled copy is removed
# afterwards (rhoella/rhoella-rs#145).
set -euo pipefail
cd "$(dirname "$0")"

version=""
platform=""
lsp=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --platform)
      platform="${2:-}"
      shift 2
      ;;
    --lsp)
      lsp="${2:-}"
      shift 2
      ;;
    -*)
      echo "package-vsix.sh: unknown option $1" >&2
      exit 2
      ;;
    *)
      version="$1"
      shift
      ;;
  esac
done
if [ -z "$version" ]; then
  version="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' ../../Cargo.toml | head -n 1)"
fi
if [ -z "$version" ]; then
  echo "package-vsix.sh: cannot determine the version" >&2
  exit 1
fi
if [ -n "$platform" ] || [ -n "$lsp" ]; then
  if [ -z "$platform" ] || [ -z "$lsp" ]; then
    echo "package-vsix.sh: --platform and --lsp go together" >&2
    exit 2
  fi
  if [ ! -f "$lsp" ]; then
    echo "package-vsix.sh: rhoella-lsp binary not found: $lsp" >&2
    exit 1
  fi
fi

if [ ! -d node_modules ]; then
  npm ci --no-audit --no-fund
fi

# Stamp the release version into package.json for the package, then put
# the checked-in file back (also on failure). The backup lives outside
# the extension directory so it is never packaged.
backup="$(mktemp "${TMPDIR:-/tmp}/rhoella-package-json.XXXXXX")"
cp package.json "$backup"
bundle_dir=""
cleanup() {
  cp "$backup" package.json && rm -f "$backup"
  if [ -n "$bundle_dir" ] && [ -d "$bundle_dir" ]; then
    rm -rf "$bundle_dir"
    rmdir "$(dirname "$bundle_dir")" 2>/dev/null || true
  fi
}
trap cleanup EXIT
node -e '
  const fs = require("fs");
  const pkg = JSON.parse(fs.readFileSync("package.json", "utf8"));
  pkg.version = process.argv[1];
  fs.writeFileSync("package.json", JSON.stringify(pkg, null, 2) + "\n");
' "$version"

mkdir -p dist
out="dist/rhoella-lang-${version}.vsix"
if [ -n "$platform" ]; then
  out="dist/rhoella-lang-${version}-${platform}.vsix"
  bundle_dir="bin/${platform}"
  mkdir -p "$bundle_dir"
  exe="rhoella-lsp"
  case "$platform" in
    win32-*) exe="rhoella-lsp.exe" ;;
  esac
  cp "$lsp" "${bundle_dir}/${exe}"
  chmod +x "${bundle_dir}/${exe}" 2>/dev/null || true
fi
npx --yes @vscode/vsce@4.1.1 package --out "$out"
ls -la "$out"
