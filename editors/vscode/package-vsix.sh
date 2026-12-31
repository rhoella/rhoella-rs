#!/usr/bin/env bash
# Package the Rhoella VS Code extension (editors/vscode) into a .vsix.
#
#   package-vsix.sh [VERSION]
#
# VERSION defaults to the crate version in the repository Cargo.toml
# (the release tag). The tarball lands in dist/rhoella-lang-<VERSION>.vsix
# and the checked-in package.json keeps its own version.
set -euo pipefail
cd "$(dirname "$0")"

version="${1:-}"
if [ -z "$version" ]; then
  version="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' ../../Cargo.toml | head -n 1)"
fi
if [ -z "$version" ]; then
  echo "package-vsix.sh: cannot determine the version" >&2
  exit 1
fi

if [ ! -d node_modules ]; then
  npm ci --no-audit --no-fund
fi

# Stamp the release version into package.json for the package, then put
# the checked-in file back (also on failure). The backup lives outside
# the extension directory so it is never packaged.
backup="$(mktemp "${TMPDIR:-/tmp}/rhoella-package-json.XXXXXX")"
cp package.json "$backup"
trap 'cp "$backup" package.json && rm -f "$backup"' EXIT
node -e '
  const fs = require("fs");
  const pkg = JSON.parse(fs.readFileSync("package.json", "utf8"));
  pkg.version = process.argv[1];
  fs.writeFileSync("package.json", JSON.stringify(pkg, null, 2) + "\n");
' "$version"

mkdir -p dist
out="dist/rhoella-lang-${version}.vsix"
npx --yes @vscode/vsce@4.1.1 package --allow-missing-repository --out "$out"
ls -la "$out"
