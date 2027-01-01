#!/bin/sh
# Hermetic smoke test for install.sh (rhoella/rhoella-rs).
#
# Builds a fake release layout in a temporary directory (stand-in
# rhoella / rhoella-lsp / rhoella-mcp scripts that answer "version"),
# points RHOELLA_RELEASE_BASE at it and exercises install.sh:
#   - target detection (macOS arm64/x86_64, Linux x86_64/aarch64, musl
#     detection via ldd, unsupported OS/architecture errors);
#   - the download -> sha256 verification -> extract -> install path
#     under sh and (when present) bash;
#   - the tampered-archive failure (checksum mismatch, nothing installed);
#   - --dry-run (prints the plan, fetches nothing, creates nothing);
#   - --help and the flag forms (--version/--dir).
# No network, no Rust build. POSIX sh: run as `sh tools/test_install.sh`.

set -eu

root="$(cd "$(dirname "$0")/.." && pwd)"
installer="$root/install.sh"
work="$(mktemp -d "${TMPDIR:-/tmp}/rhoella-install-test.XXXXXX")"
trap 'rm -rf "$work"' EXIT HUP INT TERM

passed=0
failed=0
ok() { passed=$((passed + 1)); }
bad() {
  failed=$((failed + 1))
  echo "FAIL: $1" >&2
}

# --- the host's own release target (mirrors install.sh's detection) --------

host_os="$(uname -s)"
host_arch="$(uname -m)"
host_target=""
case "$host_os" in
  Linux)
    libc=gnu
    if [ -f /etc/alpine-release ]; then
      libc=musl
    elif command -v ldd >/dev/null 2>&1 && ldd --version 2>&1 | grep -qi musl; then
      libc=musl
    fi
    case "$host_arch" in
      x86_64|amd64) host_target="x86_64-unknown-linux-$libc" ;;
      aarch64|arm64) host_target="aarch64-unknown-linux-$libc" ;;
    esac
    ;;
  Darwin)
    case "$host_arch" in
      x86_64) host_target="x86_64-apple-darwin" ;;
      arm64|aarch64) host_target="aarch64-apple-darwin" ;;
    esac
    ;;
esac
if [ -z "$host_target" ]; then
  echo "install tests: skipped (no release archive for this host: $host_os/$host_arch)"
  exit 0
fi

# make_release VERSION TARGET DESTDIR — fake release archive + .sha256,
# laid out like the cli-binaries workflow: rhoella-<ver>-<target>.tar.gz
# with a rhoella-<ver>-<target>/ directory inside.
make_release() {
  ver="$1"
  tgt="$2"
  dest="$3"
  name="rhoella-$ver-$tgt"
  mkdir -p "$work/mk/$name" "$dest"
  for b in rhoella rhoella-lsp rhoella-mcp; do
    cat > "$work/mk/$name/$b" <<BIN
#!/bin/sh
case "\$1" in
  version|--version) echo "$b $ver" ;;
  *) echo "$b $ver" ;;
esac
BIN
    chmod 755 "$work/mk/$name/$b"
  done
  printf 'readme\n' > "$work/mk/$name/README.md"
  (cd "$work/mk" && tar -czf "$dest/$name.tar.gz" "$name")
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$dest" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
  else
    (cd "$dest" && shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256")
  fi
}

ver="0.0.0-test"
make_release "$ver" "$host_target" "$work/release/v$ver"

# --- 1. install under sh (dash on Debian/Ubuntu, bash 3.2 on macOS) --------

bin="$work/bin-sh"
if RHOELLA_VERSION="$ver" RHOELLA_INSTALL_DIR="$bin" RHOELLA_RELEASE_BASE="$work/release" \
  sh "$installer" > "$work/out-sh.txt" 2>&1; then
  if [ -x "$bin/rhoella" ] && [ -x "$bin/rhoella-lsp" ] && [ -x "$bin/rhoella-mcp" ] \
    && [ "$("$bin/rhoella" version)" = "rhoella $ver" ] \
    && [ "$("$bin/rhoella-lsp" --version)" = "rhoella-lsp $ver" ] \
    && [ "$("$bin/rhoella-mcp" --version)" = "rhoella-mcp $ver" ]; then
    ok
  else
    bad "install.sh (sh) did not install the three working binaries"
  fi
else
  bad "install.sh (sh) failed on the fake release: $(cat "$work/out-sh.txt")"
fi

# --- 2. install under bash, when present ------------------------------------

if command -v bash >/dev/null 2>&1; then
  bin_bash="$work/bin-bash"
  if RHOELLA_VERSION="$ver" RHOELLA_INSTALL_DIR="$bin_bash" RHOELLA_RELEASE_BASE="$work/release" \
    bash "$installer" > "$work/out-bash.txt" 2>&1 && [ -x "$bin_bash/rhoella" ]; then
    ok
  else
    bad "install.sh (bash) failed: $(cat "$work/out-bash.txt")"
  fi
fi

# --- 3. flags: --version and --dir ------------------------------------------

bin_flag="$work/bin-flag"
if RHOELLA_RELEASE_BASE="$work/release" \
  sh "$installer" --version "$ver" --dir "$bin_flag" > "$work/out-flag.txt" 2>&1 \
  && [ -x "$bin_flag/rhoella" ]; then
  ok
else
  bad "install.sh --version/--dir failed: $(cat "$work/out-flag.txt")"
fi

# --- 4. tampered archive: checksum mismatch, nothing installed --------------

tamper="$work/tamper/v$ver"
mkdir -p "$tamper"
cp "$work/release/v$ver/rhoella-$ver-$host_target.tar.gz" "$tamper/"
cp "$work/release/v$ver/rhoella-$ver-$host_target.tar.gz.sha256" "$tamper/"
printf 'tampered\n' >> "$tamper/rhoella-$ver-$host_target.tar.gz"
bin_tamper="$work/bin-tamper"
if RHOELLA_VERSION="$ver" RHOELLA_INSTALL_DIR="$bin_tamper" RHOELLA_RELEASE_BASE="$work/tamper" \
  sh "$installer" > "$work/out-tamper.txt" 2>&1; then
  bad "install.sh accepted a tampered archive"
else
  if grep -qi 'checksum mismatch' "$work/out-tamper.txt" && [ ! -e "$bin_tamper/rhoella" ]; then
    ok
  else
    bad "tampered archive: unexpected failure output: $(cat "$work/out-tamper.txt")"
  fi
fi

# --- 5. --dry-run prints the plan, fetches nothing, creates nothing ---------

bin_dry="$work/bin-dry"
if RHOELLA_VERSION=9.9.9 RHOELLA_INSTALL_DIR="$bin_dry" RHOELLA_RELEASE_BASE="http://127.0.0.1:1/releases" \
  sh "$installer" --dry-run > "$work/out-dry.txt" 2>&1; then
  if grep -q "rhoella-9.9.9-$host_target.tar.gz" "$work/out-dry.txt" \
    && grep -q 'would verify' "$work/out-dry.txt" \
    && grep -q 'would install' "$work/out-dry.txt" \
    && [ ! -e "$bin_dry" ]; then
    ok
  else
    bad "--dry-run output unexpected: $(cat "$work/out-dry.txt")"
  fi
else
  bad "--dry-run exited non-zero (it must not touch the network)"
fi

# --- 6. --help --------------------------------------------------------------

if sh "$installer" --help > "$work/out-help.txt" 2>&1 && grep -qi 'usage' "$work/out-help.txt"; then
  ok
else
  bad "--help did not print usage"
fi

# --- 7. target detection with fake uname / ldd ------------------------------

fake="$work/fake"
mkdir -p "$fake"
make_fake_uname() {
  # shellcheck disable=SC2016  # the fake uname script's own $1, not ours
  printf '#!/bin/sh\ncase "$1" in\n  -s) echo %s ;;\n  -m) echo %s ;;\n  *) echo %s ;;\nesac\n' "$1" "$2" "$1" > "$fake/uname"
  chmod 755 "$fake/uname"
}
det() {
  RHOELLA_VERSION=1.2.3 RHOELLA_INSTALL_DIR="$work/dry-det" RHOELLA_RELEASE_BASE="https://example.invalid/dl" \
    PATH="$fake:$PATH" sh "$installer" --dry-run 2>&1 || true
}
det_code() {
  set +e
  RHOELLA_VERSION=1.2.3 RHOELLA_INSTALL_DIR="$work/dry-det" RHOELLA_RELEASE_BASE="https://example.invalid/dl" \
    PATH="$fake:$PATH" sh "$installer" --dry-run > "$work/out-det-err.txt" 2>&1
  rc=$?
  set -e
  printf '%s' "$rc"
}

make_fake_uname Linux x86_64
case "$(det)" in
  *"rhoella-1.2.3-x86_64-unknown-linux-gnu.tar.gz"*) ok ;;
  *) bad "Linux x86_64 target detection: $(det)" ;;
esac

printf '#!/bin/sh\necho "musl libc (x86_64) 1.2.5"\n' > "$fake/ldd"
chmod 755 "$fake/ldd"
case "$(det)" in
  *"rhoella-1.2.3-x86_64-unknown-linux-musl.tar.gz"*) ok ;;
  *) bad "Linux x86_64 musl target detection: $(det)" ;;
esac
rm -f "$fake/ldd"

make_fake_uname Linux aarch64
case "$(det)" in
  *"rhoella-1.2.3-aarch64-unknown-linux-gnu.tar.gz"*) ok ;;
  *) bad "Linux aarch64 target detection: $(det)" ;;
esac

make_fake_uname Darwin arm64
case "$(det)" in
  *"rhoella-1.2.3-aarch64-apple-darwin.tar.gz"*) ok ;;
  *) bad "macOS arm64 target detection: $(det)" ;;
esac

make_fake_uname Darwin x86_64
case "$(det)" in
  *"rhoella-1.2.3-x86_64-apple-darwin.tar.gz"*) ok ;;
  *) bad "macOS x86_64 target detection: $(det)" ;;
esac

make_fake_uname SunOS i86pc
rc="$(det_code)"
if [ "$rc" = "2" ] && grep -qi 'unsupported operating system' "$work/out-det-err.txt"; then
  ok
else
  bad "unsupported OS: exit $rc, output: $(cat "$work/out-det-err.txt")"
fi

make_fake_uname Linux riscv64
rc="$(det_code)"
if [ "$rc" = "2" ] && grep -qi 'unsupported Linux architecture' "$work/out-det-err.txt"; then
  ok
else
  bad "unsupported Linux architecture: exit $rc, output: $(cat "$work/out-det-err.txt")"
fi

# --- 8. latest-version resolution (fake curl: the /releases/latest redirect) -

make_fake_uname Linux x86_64
# shellcheck disable=SC2016  # the fake curl script's own printf format
printf '#!/bin/sh\nprintf "%%s\\n" "https://github.com/rhoella/rhoella-rs/releases/tag/v1.2.3"\n' > "$fake/curl"
chmod 755 "$fake/curl"
out="$(RHOELLA_INSTALL_DIR="$work/dry-latest" RHOELLA_RELEASE_BASE="https://example.invalid/dl" \
  PATH="$fake:$PATH" sh "$installer" --dry-run 2>&1 || true)"
case "$out" in
  *"rhoella-1.2.3-x86_64-unknown-linux-gnu.tar.gz"*) ok ;;
  *) bad "latest-version resolution (v1.2.3 redirect): $out" ;;
esac

# shellcheck disable=SC2016
printf '#!/bin/sh\nprintf "%%s\\n" "https://github.com/rhoella/rhoella-rs/releases/tag/not-a-version"\n' > "$fake/curl"
set +e
RHOELLA_INSTALL_DIR="$work/dry-latest" RHOELLA_RELEASE_BASE="https://example.invalid/dl" \
  PATH="$fake:$PATH" sh "$installer" --dry-run > "$work/out-latest-bad.txt" 2>&1
rc=$?
set -e
if [ "$rc" = "1" ] && grep -qi 'could not resolve the latest rhoella release' "$work/out-latest-bad.txt"; then
  ok
else
  bad "bad latest redirect: exit $rc, output: $(cat "$work/out-latest-bad.txt")"
fi
rm -f "$fake/curl"

# --- summary ----------------------------------------------------------------

echo "install tests: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
