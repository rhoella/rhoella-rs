#!/usr/bin/env bash
# rhoella composite-action driver (action.yml, rhoella/rhoella-rs).
#
# Resolves the `rhoella` binary (the `binary` input, or the release
# archive for this OS/architecture: downloaded, sha256-verified and
# unpacked to $RUNNER_TEMP/rhoella-bin), expands the `files` input and
# runs the requested CLI command. Works under bash 3.2 (macOS
# /bin/bash: no `globstar`) and Git Bash on Windows runners.

set -euo pipefail

command_name="${RHOELLA_COMMAND:-lint}"
files_input="${RHOELLA_FILES:-**/*.ftl}"
locale="${RHOELLA_LOCALE:-}"
cldr_path="${RHOELLA_CLDR_PATH:-}"
version="${RHOELLA_VERSION:-}"
binary="${RHOELLA_BINARY:-}"

die() {
  echo "::error::rhoella: $1" >&2
  exit "${2:-2}"
}

# --- 1. resolve the binary -------------------------------------------------

if [ -z "$binary" ]; then
  # Version: the input, else the action's own ref when it is a version
  # tag (uses: rhoella/rhoella-rs@v0.3.81), else the latest release.
  if [ -z "$version" ]; then
    ref="${GITHUB_ACTION_REF:-}"
    ref="${ref#v}"
    case "$ref" in
      [0-9]*.[0-9]*.[0-9]*) version="$ref" ;;
    esac
  fi
  case "$version" in
    ""|latest|main)
      # /releases/latest redirects to /releases/tag/v<version>.
      target_url="$(curl -fsSL -o /dev/null -w '%{url_effective}' \
        "https://github.com/rhoella/rhoella-rs/releases/latest" || true)"
      version="${target_url##*/tag/}"
      version="${version#v}"
      case "$version" in
        [0-9]*.[0-9]*.[0-9]*) ;;
        *) die "could not resolve the latest rhoella release (pass the version input explicitly)" ;;
      esac
      ;;
  esac
  version="${version#v}"

  # Target triple for this runner (the eight cli-binaries targets).
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Linux)
      case "$arch" in
        x86_64|amd64) target="x86_64-unknown-linux-gnu" ;;
        aarch64|arm64) target="aarch64-unknown-linux-gnu" ;;
        *) die "unsupported Linux architecture: $arch" ;;
      esac
      ;;
    Darwin)
      case "$arch" in
        x86_64) target="x86_64-apple-darwin" ;;
        arm64|aarch64) target="aarch64-apple-darwin" ;;
        *) die "unsupported macOS architecture: $arch" ;;
      esac
      ;;
    MINGW*|MSYS*|CYGWIN*)
      case "$arch" in
        x86_64|amd64) target="x86_64-pc-windows-msvc" ;;
        aarch64|arm64) target="aarch64-pc-windows-msvc" ;;
        *) die "unsupported Windows architecture: $arch" ;;
      esac
      ;;
    *) die "unsupported operating system: $os" ;;
  esac

  name="rhoella-${version}-${target}"
  url="https://github.com/rhoella/rhoella-rs/releases/download/v${version}/${name}.tar.gz"
  dest="${RUNNER_TEMP:-/tmp}/rhoella-bin"
  mkdir -p "$dest"
  echo "rhoella: downloading ${url}"
  curl -fsSL -o "$dest/${name}.tar.gz" "$url"
  curl -fsSL -o "$dest/${name}.tar.gz.sha256" "${url}.sha256"

  # Verify the archive against the published .sha256 before unpacking.
  want="$(awk '{print $1}' "$dest/${name}.tar.gz.sha256" | head -1 | tr '[:upper:]' '[:lower:]')"
  if command -v sha256sum >/dev/null 2>&1; then
    got="$(sha256sum "$dest/${name}.tar.gz" | awk '{print $1}')"
  elif command -v shasum >/dev/null 2>&1; then
    got="$(shasum -a 256 "$dest/${name}.tar.gz" | awk '{print $1}')"
  elif command -v certutil >/dev/null 2>&1; then
    got="$(certutil -hashfile "$dest/${name}.tar.gz" SHA256 | sed -n 2p | tr -d ' \r' | tr '[:upper:]' '[:lower:]')"
  else
    die "no sha256 tool found (sha256sum, shasum or certutil)"
  fi
  if [ -z "$want" ] || [ "$want" != "$got" ]; then
    die "checksum mismatch for ${name}.tar.gz (expected ${want:-<empty>}, got $got)" 1
  fi

  tar -xzf "$dest/${name}.tar.gz" -C "$dest"
  suffix=""
  case "$target" in *-pc-windows-msvc) suffix=".exe" ;; esac
  binary="${dest}/${name}/rhoella${suffix}"
  if [ ! -f "$binary" ]; then
    die "the ${name}.tar.gz archive did not contain rhoella${suffix}" 1
  fi
  chmod +x "$binary" 2>/dev/null || true
fi

if [ ! -x "$binary" ] && [ ! -f "$binary" ]; then
  die "rhoella binary not found: $binary"
fi

echo "rhoella: using $binary ($("$binary" version))"

# --- 2. expand the files input ---------------------------------------------

# Bash 3.2 (macOS /bin/bash) has no `globstar`; translate a pattern to an
# ERE over workspace-relative paths instead, where `**/` crosses any
# number of directories (or none).
glob_to_regex() {
  local g="$1" out="" i=0 c cls j len=${#1}
  while [ "$i" -lt "$len" ]; do
    c="${g:$i:1}"
    case "$c" in
      '*')
        if [ "${g:$((i + 1)):1}" = "*" ]; then
          i=$((i + 1))
          if [ "${g:$((i + 1)):1}" = "/" ]; then
            i=$((i + 1))
            out="${out}([^/]+/)*"
          else
            out="${out}.*"
          fi
        else
          out="${out}[^/]*"
        fi
        ;;
      '?') out="${out}[^/]" ;;
      '[')
        j=$((i + 1))
        cls="["
        if [ "${g:$j:1}" = "!" ] || [ "${g:$j:1}" = "^" ]; then
          cls="${cls}^"
          j=$((j + 1))
        fi
        if [ "${g:$j:1}" = "]" ]; then
          cls="${cls}]"
          j=$((j + 1))
        fi
        while [ "$j" -lt "$len" ] && [ "${g:$j:1}" != "]" ]; do
          cls="${cls}${g:$j:1}"
          j=$((j + 1))
        done
        out="${out}${cls}]"
        i="$j"
        ;;
      .|+|'('|')'|'{'|'}'|'^'|'$'|'|'|\\)
        out="${out}\\${c}"
        ;;
      *) out="${out}${c}" ;;
    esac
    i=$((i + 1))
  done
  printf '%s' "$out"
}

files=()
# Patterns are split on whitespace; a pattern containing whitespace is
# not supported (documented on the `files` input).
for pattern in $files_input; do
  before=${#files[@]}
  if shopt -s globstar 2>/dev/null; then
    shopt -s nullglob
    # shellcheck disable=SC2206  # intentional: the pattern is expanded
    for f in $pattern; do
      [ -f "$f" ] && files+=("$f")
    done
    shopt -u globstar nullglob
  else
    regex="$(glob_to_regex "$pattern")"
    while IFS= read -r f; do
      [ -n "$f" ] && files+=("$f")
    done < <(find . -path ./.git -prune -o -type f -print \
      | sed 's#^\./##' | LC_ALL=C sort | grep -E -x -- "$regex" || true)
  fi
  if [ "${#files[@]}" -eq "$before" ]; then
    echo "::warning::rhoella: no files match ${pattern}"
  fi
done

if [ "${#files[@]}" -eq 0 ]; then
  die "no files matched the files input: ${files_input}"
fi

# --- 3. run the command ----------------------------------------------------

case "$command_name" in
  lint)
    "$binary" lint "${files[@]}"
    ;;
  validate)
    args=(validate)
    if [ -n "$locale" ]; then args+=(--locale "$locale"); fi
    if [ -n "$cldr_path" ]; then args+=(--cldr "$cldr_path"); fi
    args+=("${files[@]}")
    "$binary" "${args[@]}"
    ;;
  extract)
    "$binary" extract "${files[@]}"
    ;;
  fmt)
    "$binary" fmt "${files[@]}"
    ;;
  fmt-check)
    "$binary" fmt --check "${files[@]}"
    ;;
  *)
    die "unknown command ${command_name} (expected lint | validate | fmt | fmt-check | extract)"
    ;;
esac
