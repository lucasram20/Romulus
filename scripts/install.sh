#!/bin/sh
# Installs the standalone native Romulus CLI (`rom`) from a GitHub Release archive.
# Needs only sh, tar, sha256sum or shasum, and curl or wget; zero Node.js, npm, or compiler.
#
#   curl -fsSL https://raw.githubusercontent.com/lucasram20/Romulus/main/scripts/install.sh | sh
#
# Environment:
#   T3CODE_CHANNEL           release train to follow: stable, nightly, or preview
#                            (default: stable; also honors ROM_CHANNEL)
#   T3CODE_VERSION           exact version to install (overrides channel; also honors ROM_VERSION)
#   ROM_HOME                 Romulus data directory (default: ~/.rom; also honors T3CODE_HOME)
#   T3CODE_INSTALL_BIN_DIR   where the `rom` command goes (default: ~/.local/bin; also honors ROM_INSTALL_BIN_DIR)
#   T3CODE_RELEASE_BASE_URL  mirror for releases/download (default: GitHub; also honors ROM_RELEASE_BASE_URL)
#
# The archive is unpacked into $ROM_HOME/runtime/versions/<version>, the
# same layout `rom service install` uses, so the service reuses this download
# instead of fetching the release again.
set -eu

repo="lucasram20/Romulus"
base_url="${ROM_RELEASE_BASE_URL:-${T3CODE_RELEASE_BASE_URL:-https://github.com/${repo}/releases/download}}"
t3_home="${ROM_HOME:-${T3CODE_HOME:-$HOME/.rom}}"
case "$t3_home" in
  /*) ;;
  *)
    # Preserve cwd's trailing newlines; trim only pwd's newline and the sentinel.
    t3_cwd="$(pwd -P && printf .)"
    t3_home="${t3_cwd%??}/$t3_home"
    ;;
esac
bin_dir="${ROM_INSTALL_BIN_DIR:-${T3CODE_INSTALL_BIN_DIR:-$HOME/.local/bin}}"
# Trailing slashes would put `//` in the paths the rom command guard compares.
while [ "${t3_home%/}" != "$t3_home" ] && [ "$t3_home" != / ]; do t3_home="${t3_home%/}"; done
while [ "${bin_dir%/}" != "$bin_dir" ] && [ "$bin_dir" != / ]; do bin_dir="${bin_dir%/}"; done
# Absolute, so the PATH hint never adds a folder that changes with the working directory.
case "$bin_dir" in /*) ;; *) bin_dir="$PWD/$bin_dir" ;; esac

fail() {
  printf '\nrom install: %s\n' "$1" >&2
  exit 1
}

# ANSI stays on stderr, so `curl ... | sh` still gets progress.
interactive=false
if [ -t 2 ] && [ "${TERM:-}" != dumb ]; then interactive=true; fi
reset= bold= muted= accent= green=
if "$interactive" && [ -z "${NO_COLOR:-}" ]; then
  reset="$(printf '\033[0m')"; bold="$(printf '\033[1m')"
  muted="$(printf '\033[2m')"; accent="$(printf '\033[94m')"; green="$(printf '\033[32m')"
fi
step() {
  if "$interactive"; then printf '\r\033[2K  %s%s%s' "$muted" "$1" "$reset" >&2
  else printf '  %s\n' "$1" >&2; fi
}
if "$interactive"; then
  printf '\n%s' "$bold" >&2
  printf '  %s\n' '  ▄█████▄   ' >&2
  printf '  %s\n' ' █████████       Romulus' >&2
  printf '  %s%s     %sCLI installer%s\n' ' ██  ██  ██ ' "$reset" "$muted" "$reset$bold" >&2
  printf '  %s\n' '  ████  ██  ' >&2
  printf '  %s\n' '  ▀█████▀   ' >&2
  printf '%s\n' "$reset" >&2
fi
step "Finding your release..."

# Sleeps 1, 2, then 4 s before retrying a 408, 429, 5xx, or network error. Not curl
# --retry: older curl waits out any Retry-After, however long.
backoff() {
  case "$1" in 408 | 429) ;; 4??) return 1 ;; esac
  [ "$2" -lt 4 ] && sleep "$((1 << ($2 - 1)))"
}

# Exit 44 on a 404 so callers can tell "no such asset" from a network failure.
fetch() {
  if command -v curl >/dev/null 2>&1; then
    attempt=1
    while :; do
      code=0; status="$(curl -sSL -H "Accept: ${3:-*/*}" -w '%{http_code}' "$1" -o "$2")" || code=$?
      case "$code:$status" in 0:2??) break ;; esac
      backoff "$status" "$attempt" || break
      attempt=$((attempt + 1))
    done
    [ "$code" -eq 0 ] || return 1
    case "$status" in
      2??) return 0 ;;
      404) return 44 ;;
      *) printf 'GET %s returned HTTP %s\n' "$1" "$status" >&2; return 1 ;;
    esac
  elif command -v wget >/dev/null 2>&1; then
    wget -q --server-response --header="Accept: ${3:-*/*}" "$1" -O "$2" 2>"$2.headers" && rm -f "$2.headers" && return 0
    if grep -q ' 404 ' "$2.headers" 2>/dev/null; then rm -f "$2.headers"; return 44; fi
    cat "$2.headers" >&2; rm -f "$2.headers"; return 1
  else
    fail "curl or wget is required"
  fi
}

mb() {
  tenths=$((($1 * 10 + 524288) / 1048576))
  printf '%s.%s' "$((tenths / 10))" "$((tenths % 10))"
}
download_start() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL -w '%{http_code}' -D "$2.headers" "$1" -o "$2" >"$2.status" 2>"$2.errors" &
  else
    wget -q --server-response "$1" -O "$2" 2>"$2.headers" &
  fi
  download_pid=$!
}
# Reaps the finished download, then restarts it if curl hit a transient error.
download_retry() {
  result=0; wait "$download_pid" || result=$?
  download_pid=
  [ "$result" -ne 0 ] && [ -f "$2.status" ] && backoff "$(cat "$2.status")" "$attempt" || return 1
  attempt=$((attempt + 1))
  download_start "$1" "$2"
}
# Poll the file written by the downloader; no progress-output parsing or extra request.
download() {
  if ! "$interactive"; then fetch "$1" "$2"; return; fi
  attempt=1
  download_start "$1" "$2"
  previous=-1
  cr="$(printf '\r')"
  while kill -0 "$download_pid" 2>/dev/null || download_retry "$1" "$2"; do
    bytes=0; total=0
    if [ -f "$2" ]; then bytes="$(wc -c < "$2")"; fi
    if [ -f "$2.headers" ]; then
      while read -r key value; do
        case "$key" in
          HTTP/*) total=0 ;;
          [Cc]ontent-[Ll]ength:) total="${value%"$cr"}" ;;
        esac
      done < "$2.headers"
    fi
    case "$total" in ''|*[!0-9]*) total=0 ;; esac
    if [ "$bytes" -ne "$previous" ]; then
      if [ "$total" -gt 0 ]; then
        percent=$((bytes * 100 / total)); [ "$percent" -le 100 ] || percent=100
        filled=$((percent * 32 / 100)); bar=; rest=; n=0
        while [ "$n" -lt 32 ]; do
          if [ "$n" -lt "$filled" ]; then bar="${bar}■"; else rest="${rest}·"; fi
          n=$((n + 1))
        done
        printf '\r\033[2K  %s%s%s%s%s %3d%%  %s%s / %s MB%s' "$accent" "$bar" "$reset$muted" "$rest" "$reset" "$percent" "$muted" "$(mb "$bytes")" "$(mb "$total")" "$reset" >&2
      else
        printf '\r\033[2K  %sDownloading%s  %s MB' "$muted" "$reset" "$(mb "$bytes")" >&2
      fi
      previous="$bytes"
    fi
    sleep 0.1
  done
  if [ "$result" -ne 0 ]; then
    printf '\n' >&2
    if [ -f "$2.errors" ]; then cat "$2.errors" >&2; else cat "$2.headers" >&2; fi
    return "$result"
  fi
  size="$(mb "$(wc -c < "$2")")"
  printf '\r\033[2K  %s■■■■■■■■■■■■■■■■■■■■■■■■■■■■■■■■%s 100%%  %s%s / %s MB%s\n' "$accent" "$reset" "$muted" "$size" "$size" "$reset" >&2
  rm -f "$2.headers" "$2.errors" "$2.status"
}

case "$(uname -s)" in
  Darwin) platform="darwin" ;;
  Linux) platform="linux" ;;
  *) fail "unsupported operating system $(uname -s); use the desktop app from https://github.com/${repo}/releases" ;;
esac
case "$(uname -m)" in
  arm64 | aarch64) arch="arm64" ;;
  x86_64 | amd64) arch="x64" ;;
  *) fail "unsupported architecture $(uname -m)" ;;
esac
command -v tar >/dev/null 2>&1 || fail "tar is required"
if command -v sha256sum >/dev/null 2>&1; then
  checksum() { sha256sum < "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
  checksum() { shasum -a 256 < "$1" | cut -d' ' -f1; }
else
  fail "sha256sum or shasum is required"
fi

channel="${ROM_CHANNEL:-${T3CODE_CHANNEL:-stable}}"
version="${ROM_VERSION:-${T3CODE_VERSION:-}}"
if [ -z "$version" ]; then
  case "$channel" in
    stable) tag_pattern='v\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)' ;;
    nightly | preview) tag_pattern="v\([0-9][^\"]*-${channel}\.[0-9][0-9.]*\)" ;;
    *) fail "T3CODE_CHANNEL must be stable, nightly, or preview" ;;
  esac
  tmp_index="$(mktemp)"
  if [ "$channel" = stable ]; then
    # release.yml marks only plain stable releases latest. This is a github.com
    # page, so it is not cut off by a page of newer nightlies or the API quota.
    fetch "https://github.com/${repo}/releases/latest" "$tmp_index" application/json
    version="$(sed -n "s/.*\"tag_name\": *\"${tag_pattern}\".*/\1/p" "$tmp_index" | head -n 1)"
  else
    page=1
    while [ -z "$version" ] && [ "$page" -le 10 ]; do
      fetch "https://api.github.com/repos/${repo}/releases?per_page=100&page=${page}" "$tmp_index"
      version="$(sed -n "s/.*\"tag_name\": *\"${tag_pattern}\".*/\1/p" "$tmp_index" | head -n 1)"
      grep -q '"tag_name"' "$tmp_index" || break
      page=$((page + 1))
    done
  fi
  rm -f "$tmp_index"
  [ -n "$version" ] || fail "could not find a ${channel} release; set T3CODE_VERSION"
fi
case "$version" in
  *-preview.*)
    printf '%s\n' \
      "Romulus ${version} is a preview build." \
      "  Preview builds are cut by maintainers from unreleased branches to exercise the release" \
      "  pipeline. They can be broken, receive no fixes, and are never offered as updates." \
      "  Set T3CODE_CHANNEL=stable (the default) for a supported build." >&2
    if [ "$channel" != "preview" ] && [ -z "${ROM_VERSION:-${T3CODE_VERSION:-}}" ]; then
      fail "refusing a preview build that was not explicitly requested"
    fi
    ;;
esac

native_archive="rom-${version}-${platform}-${arch}.tar.gz"
legacy_archive="t3-${version}-${platform}-${arch}.tar.gz"
versions_dir="${t3_home}/runtime/versions"
target_dir="${versions_dir}/${version}"

# Resolve the standalone native `rom` binary (or legacy `bin/rom` / `t3` layouts) inside $1.
resolve_binary() {
  if [ -f "$1/rom" ] && [ ! -L "$1/rom" ]; then
    printf '%s' "$1/rom"
  elif [ -f "$1/bin/rom" ] && [ ! -L "$1/bin/rom" ]; then
    printf '%s' "$1/bin/rom"
  elif [ -f "$1/t3" ] && [ ! -L "$1/t3" ]; then
    printf '%s' "$1/t3"
  elif [ -f "$1/bin/t3" ] && [ ! -L "$1/bin/t3" ]; then
    printf '%s' "$1/bin/t3"
  fi
}

# Exec by absolute path so argv0 resolves beside the installed runtime directory.
nl='
'
launcher_head="#!/bin/sh${nl}exec '"
launcher_tail="' \"\$@\"${nl}"
# The x keeps a trailing newline in the path through command substitution.
launcher_script() {
  quoted="$(printf '%sx' "$1" | sed "s/'/'\\\\''/g")"
  printf '%s%s%s' "$launcher_head" "${quoted%x}" "$launcher_tail"
}
# The executable an unedited launcher script at $1 runs; a user's own wrapper prints nothing.
script_rom() {
  [ -f "$1" ] && [ ! -L "$1" ] && [ "$(wc -c < "$1")" -le 4096 ] || return 0
  contents="$(cat "$1"; printf x)"
  contents="${contents%x}"
  case "$contents" in "$launcher_head"*"$launcher_tail") ;; *) return 0 ;; esac
  quoted="${contents#"$launcher_head"}"
  unquoted="$(printf '%sx' "${quoted%"$launcher_tail"}" | sed "s/'\\\\''/'/g")"
  unquoted="${unquoted%x}"
  [ -n "$unquoted" ] && [ "$(launcher_script "$unquoted"; printf x)" = "${contents}x" ] && printf '%s' "$unquoted"
  return 0
}
# Replace only this home's own rom launchers: into its versions, or the desktop app's launcher.
# Anything else (a user's script, a copied binary) belongs to someone else.
# Matches <versions>/<version>/(rom|bin/rom|t3|bin/t3) ($1 under $2).
version_rom() {
  case "$1" in "$2"/*) ;; *) return 1 ;; esac
  rel="${1#"$2"/}"
  case "$rel" in
    */*/*/*) return 1 ;;
    */bin/rom | */bin/t3) return 0 ;;
    */*/*) return 1 ;;
    */rom | */t3) return 0 ;;
    *) return 1 ;;
  esac
}

previous_version=
if [ -e "${bin_dir}/rom" ] || [ -L "${bin_dir}/rom" ]; then
  if [ -L "${bin_dir}/rom" ]; then
    detected="$(readlink "${bin_dir}/rom" 2>/dev/null || true)"
    case "$detected" in /*) ;; *) detected="${bin_dir}/${detected}" ;; esac
  else
    detected="$(script_rom "${bin_dir}/rom")"
  fi
  if [ -n "$detected" ]; then
    real_versions_probe=
    if [ -d "$versions_dir" ]; then
      real_versions_probe="$(CDPATH='' cd -P -- "$versions_dir" && pwd)"
    fi
    case "$detected" in
      */./* | */../* | */. | */..) ;;
      *)
        if version_rom "$detected" "$versions_dir"; then
          rel_prev="${detected#"$versions_dir"/}"
          previous_version="${rel_prev%%/*}"
        elif [ -n "$real_versions_probe" ] && version_rom "$detected" "$real_versions_probe"; then
          rel_prev="${detected#"$real_versions_probe"/}"
          previous_version="${rel_prev%%/*}"
        fi
        ;;
    esac
    if [ -z "$previous_version" ] && [ -n "$real_versions_probe" ]; then
      detected_dir="$(CDPATH='' cd -P -- "$(dirname -- "$detected")" 2>/dev/null && pwd || true)"
      if [ -n "$detected_dir" ] && version_rom "${detected_dir}/${detected##*/}" "$real_versions_probe"; then
        rel_prev="${detected_dir#"$real_versions_probe"/}"
        previous_version="${rel_prev%%/*}"
      fi
    fi
  fi
fi

if [ -f "${target_dir}/.install-complete" ] && [ "$(cat "${target_dir}/.install-complete")" = "$version" ] && [ -n "$(resolve_binary "$target_dir")" ]; then
  if [ -n "$previous_version" ] && [ "$previous_version" != "$version" ]; then
    step "Version ${version} is already downloaded; updating from ${previous_version}."
  else
    step "Version ${version} is already downloaded."
  fi
else
  mkdir -p "$versions_dir"
  staging="$(mktemp -d "${versions_dir}/.staging-XXXXXX")"
  download_pid=
  trap '[ -z "$download_pid" ] || { kill "$download_pid" 2>/dev/null || true; wait "$download_pid" 2>/dev/null || true; }; rm -rf "$staging"' EXIT
  trap 'printf "\n" >&2; exit 130' INT
  trap 'printf "\n" >&2; exit 143' TERM

  if "$interactive"; then printf '\r\033[2K' >&2; fi
  if [ -n "$previous_version" ] && [ "$previous_version" != "$version" ]; then
    printf '  %sUpdating%s Romulus %s to %s%s%s\n\n' "$muted" "$reset" "$previous_version" "$bold" "$version" "$reset" >&2
  else
    printf '  %sInstalling%s Romulus %s%s%s\n\n' "$muted" "$reset" "$bold" "$version" "$reset" >&2
  fi
  step "Downloading..."
  fetch_status=0
  fetch "${base_url}/v${version}/SHA256SUMS" "${staging}/SHA256SUMS" || fetch_status=$?
  if [ "$fetch_status" -eq 44 ]; then
    fail "Romulus ${version} has no release archive for ${platform}-${arch}; see https://github.com/${repo}/releases"
  elif [ "$fetch_status" -ne 0 ]; then
    fail "could not download the release checksums"
  fi

  archive=
  expected=
  for candidate in "$native_archive" "$legacy_archive"; do
    escaped_candidate="$(printf '%s' "$candidate" | sed 's#[][\.^$*+?(){}|/]#\\&#g')"
    sum_match="$(tr -d '\r' < "${staging}/SHA256SUMS" | grep -iE "^[0-9a-f]{64}[[:space:]]+\*?${escaped_candidate}\$" | head -n 1 | sed 's/[[:space:]].*//' | tr 'A-F' 'a-f' || true)"
    if [ -n "$sum_match" ]; then
      archive="$candidate"
      expected="$sum_match"
      break
    fi
  done
  [ -n "$expected" ] || fail "Romulus ${version} has no release archive for ${platform}-${arch}"
  download "${base_url}/v${version}/${archive}" "${staging}/${archive}" || fail "could not download ${archive}"

  step "Verifying the download..."
  actual="$(checksum "${staging}/${archive}" | tr 'A-F' 'a-f')"
  [ "$actual" = "$expected" ] || fail "checksum mismatch for ${archive}"

  step "Extracting Romulus..."
  mkdir -p "${staging}/extract"
  tar -xzf "${staging}/${archive}" -C "${staging}/extract"
  rm -f "${staging}/${archive}" "${staging}/SHA256SUMS"

  # Support both flat native archives (`rom` at archive root) and wrapped top-level folders.
  unwrap_dir=
  entry_count=0
  for entry in "${staging}/extract"/* "${staging}/extract"/.[!.]* "${staging}/extract"/..?*; do
    [ -e "$entry" ] || [ -L "$entry" ] || continue
    entry_count=$((entry_count + 1))
    if [ "$entry_count" -eq 1 ] && [ -d "$entry" ] && [ ! -L "$entry" ]; then
      unwrap_dir="$entry"
    else
      unwrap_dir=
    fi
  done
  src_dir="${staging}/extract"
  if [ -n "$unwrap_dir" ]; then
    src_dir="$unwrap_dir"
  fi
  for item in "$src_dir"/* "$src_dir"/.[!.]* "$src_dir"/..?*; do
    [ -e "$item" ] || [ -L "$item" ] || continue
    mv "$item" "${staging}/"
  done
  rm -rf "${staging}/extract"

  staged_bin="$(resolve_binary "$staging")"
  [ -n "$staged_bin" ] || fail "downloaded archive did not contain a rom executable"
  chmod 755 "$staged_bin"
  "$staged_bin" --version >/dev/null || fail "the downloaded executable does not run"
  printf '%s\n' "$version" > "${staging}/.install-complete"

  rm -rf "$target_dir"
  mv "$staging" "$target_dir"
  # When a concurrent install published first, mv moved this copy inside it; keep only theirs.
  rm -rf "${target_dir}/${staging##*/}"
  trap - EXIT
fi

target_bin="$(resolve_binary "$target_dir")"
[ -n "$target_bin" ] || fail "could not locate the installed rom executable in ${target_dir}"

step "Setting up the rom command..."
mkdir -p "$bin_dir"
slot_empty=true
if [ -e "${bin_dir}/rom" ] || [ -L "${bin_dir}/rom" ]; then
  slot_empty=false
  owned=false
  real_versions_dir="$(CDPATH='' cd -P -- "$versions_dir" && pwd)"
  if [ -L "${bin_dir}/rom" ]; then
    existing="$(readlink "${bin_dir}/rom" 2>/dev/null || true)"
    case "$existing" in /*) ;; *) existing="${bin_dir}/${existing}" ;; esac
  else
    existing="$(script_rom "${bin_dir}/rom")"
  fi
  if [ -n "$existing" ]; then
    # Through a symlinked Romulus home the path names the alias; resolve its folder to compare.
    existing_dir="$(CDPATH='' cd -P -- "$(dirname -- "$existing")" 2>/dev/null && pwd || true)"
    # The text alone counts only without . or .. segments (a pruned version leaves a dangling path).
    case "$existing" in
      */./* | */../* | */. | */..) ;;
      *)
        if version_rom "$existing" "$versions_dir" || version_rom "$existing" "$real_versions_dir" ||
          [ "$existing" = "${t3_home}/bin/rom" ] || [ "$existing" = "${t3_home}/bin/t3" ]; then owned=true; fi
        ;;
    esac
    if [ -n "$existing_dir" ] && version_rom "${existing_dir}/${existing##*/}" "$real_versions_dir"; then
      owned=true
    fi
  fi
  "$owned" || fail "another rom is already at ${bin_dir}/rom. Remove it and run this again, or run ${target_bin} directly."
fi
launcher_tmp="$(mktemp "${bin_dir}/.rom.XXXXXX")"
trap 'rm -f "$launcher_tmp"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
launcher_script "$target_bin" > "$launcher_tmp"
chmod 755 "$launcher_tmp"
# An empty spot is hard-linked without -f, so a file that appears after the check above is kept.
if "$slot_empty"; then
  ln "$launcher_tmp" "${bin_dir}/rom" || fail "could not write ${bin_dir}/rom; something else was created there."
else
  # Known race, accepted: a file written here after the ownership check above is overwritten.
  # mv replaces a legacy symlink rather than writing through it.
  mv -f "$launcher_tmp" "${bin_dir}/rom"
fi
rm -f "$launcher_tmp"
trap - EXIT
# Pruning keeps what this launcher points at; a background service cannot see bin_dir otherwise.
launcher="$(CDPATH='' cd -P -- "$bin_dir" && pwd)/rom"
launchers="${t3_home}/runtime/launchers"
grep -qxF "$launcher" "$launchers" 2>/dev/null || printf '%s\n' "$launcher" >> "$launchers"
if "$interactive"; then printf '\r\033[2K' >&2; fi
if [ -n "$previous_version" ] && [ "$previous_version" != "$version" ]; then
  printf '  %sUpdated Romulus %s to %s%s\n\n' "$green" "$previous_version" "$version" "$reset" >&2
else
  printf '  %sInstalled Romulus %s%s\n\n' "$green" "$version" "$reset" >&2
fi
# The folder a shell reads its startup file from: $1 when set and safe to paste, else $2 when
# unset. A set but unsafe folder prints nothing, since the default would never be read.
read_from() {
  case "$1" in
    "") printf '%s' "$2" ;;
    /*) case "$1" in *[!A-Za-z0-9_./-]*) ;; *) printf '%s' "$1" ;; esac ;;
  esac
}
# A command to paste for zsh, Linux bash, or fish. macOS bash reads only one of several startup
# files, so no single file is safe to change there.
path_command=
path_rest="$bin_dir"
path_prefix=
case "$bin_dir" in "$HOME"/*) path_rest="${bin_dir#"$HOME"}" path_prefix='$HOME' ;; esac
case "$path_rest" in *[!A-Za-z0-9_./-]*) path_rest= ;; esac
if [ -n "$path_rest" ]; then
  # Last on PATH, so it never shadows another rom.
  path_line="export PATH=\"\$PATH:${path_prefix}${path_rest}\""
  shell_name="${SHELL:-}"
  case "${shell_name##*/}" in
    zsh)
      # zsh reads .zshrc from ZDOTDIR when it is set; ~/.zshrc would never be read then.
      zsh_dir="$(read_from "${ZDOTDIR:-}" '~')"
      [ -z "$zsh_dir" ] || path_command="printf '\\n%s\\n' '${path_line}' >> ${zsh_dir}/.zshrc" ;;
    bash) [ "$platform" = darwin ] || path_command="printf '\\n%s\\n' '${path_line}' >> ~/.bashrc" ;;
    fish)
      # --path changes $PATH itself; fish_user_paths would go ahead of the system folders.
      config_dir="$(read_from "${XDG_CONFIG_HOME:-}" '~/.config')"
      fish_dir="${config_dir}/fish"
      [ -z "$config_dir" ] || path_command="mkdir -p ${fish_dir} && printf '\\n%s\\n' 'fish_add_path --append --path ${path_prefix}${path_rest}' >> ${fish_dir}/config.fish" ;;
  esac
fi
# A rom earlier on PATH runs instead; the PATH command adds this folder last.
# A PATH entry with a trailing slash gives `dir//rom`.
first_rom="$(command -v rom 2>/dev/null | tr -s / || true)"
case "$first_rom" in "" | "${bin_dir}/rom") first_rom= ;; esac
if [ -n "$first_rom" ]; then
  shown="$(printf '%sx' "${bin_dir}/rom" | sed "s/'/'\\\\''/g")"
  printf "  Another rom at %s runs first, so run %s'%s'%s to use this one.\\n\\n" "$first_rom" "$bold" "${shown%x}" "$reset"
else
  case ":${PATH}:" in
    *":${bin_dir}:"* | *":${bin_dir}/:"*) printf '  Run %srom%s to use Romulus here, or %srom up%s to use it from your other devices.\n\n' "$bold" "$reset" "$bold" "$reset" ;;
    *)
      if [ -n "$path_command" ]; then
        printf '  %s is not on your PATH yet. Add it with:\n\n    %s\n\n  Then open a new terminal and run %srom%s.\n\n' "$bin_dir" "$path_command" "$bold" "$reset"
      else
        printf '  Add %s to your PATH, then run %srom%s.\n\n' "$bin_dir" "$bold" "$reset"
      fi
      ;;
  esac
fi
