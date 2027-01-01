#!/usr/bin/env bash
# Reproducible-build check for the rhoella CLI binary (rhoella/rhoella#466):
# builds `rhoella` (release) twice in clean target directories with the
# canonical reproducible environment — the same environment the release
# archives are built with in cli-binaries.yml:
#
#   SOURCE_DATE_EPOCH=<the commit timestamp>
#   RUSTFLAGS="--remap-path-prefix=<workspace>=/rhoella
#              --remap-path-prefix=<cargo home>=/cargo"
#
# and compares the two binaries byte for byte. Exit 0 when identical, 1
# when they differ.
#
#   bash tools/repro_check.sh
#
# The scope is honest: identical output is expected on the same platform /
# toolchain / target (the CI `repro` job runs this on ubuntu-latest, and
# it passes on macOS arm64). Cross-platform bit equality is not claimed —
# the release archives are made deterministic per target by fixed mtimes,
# uid/gid 0, sorted members, ustar format and `gzip -n`.

set -euo pipefail
cd "$(dirname "$0")/.."

if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
  SOURCE_DATE_EPOCH="$(git log -1 --format=%ct 2>/dev/null || echo 0)"
  export SOURCE_DATE_EPOCH
fi
workspace="$(pwd)"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
export RUSTFLAGS="--remap-path-prefix=${workspace}=/rhoella --remap-path-prefix=${cargo_home}=/cargo${RUSTFLAGS:+ ${RUSTFLAGS}}"

dir_a="$(mktemp -d "${TMPDIR:-/tmp}/rhoella-repro-a.XXXXXX")"
dir_b="$(mktemp -d "${TMPDIR:-/tmp}/rhoella-repro-b.XXXXXX")"
cleanup() { rm -rf "$dir_a" "$dir_b"; }
trap cleanup EXIT

sha256_of() {
  if command -v sha256sum > /dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

echo "SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH}"
echo "RUSTFLAGS=${RUSTFLAGS}"

CARGO_TARGET_DIR="$dir_a" cargo build --release --bin rhoella
CARGO_TARGET_DIR="$dir_b" cargo build --release --bin rhoella

bin_a="$dir_a/release/rhoella"
bin_b="$dir_b/release/rhoella"
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) bin_a="$bin_a.exe"; bin_b="$bin_b.exe" ;; esac

# aarch64 macOS release binaries are ad-hoc signed by default; the
# embedded signature is deterministic, so no special handling is needed.
hash_a="$(sha256_of "$bin_a")"
hash_b="$(sha256_of "$bin_b")"
echo "build A: ${hash_a}"
echo "build B: ${hash_b}"
if [ "$hash_a" = "$hash_b" ]; then
  echo "reproducible build: IDENTICAL (${hash_a})"
else
  echo "reproducible build: DIFFERENT — the rhoella binary is not byte-identical across clean builds" >&2
  exit 1
fi
