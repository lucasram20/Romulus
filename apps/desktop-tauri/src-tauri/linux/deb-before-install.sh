#!/bin/sh
set -eu

# Debian preinst hook: detect an existing Romulus (Electron v0.1.x or Tauri v2)
# installation for in-place upgrades while preserving ~/.rom/userdata/statev2.sqlite
# and legacy ~/.t3/userdata/statev2.sqlite.
# Never terminates running processes by pattern.
action="${1:-}"
old_version="${2:-}"

resolve_user_home() {
  if [ -n "${SUDO_USER:-}" ] && command -v getent >/dev/null 2>&1; then
    sudo_home="$(getent passwd "$SUDO_USER" 2>/dev/null | cut -d: -f6 || true)"
    if [ -n "$sudo_home" ]; then
      printf '%s\n' "$sudo_home"
      return 0
    fi
  fi
  printf '%s\n' "${HOME:-}"
}

detect_existing_install() {
  if [ "$action" = "upgrade" ] && [ -n "$old_version" ]; then
    printf 'Romulus: detected existing package (v%s); upgrading in place while preserving user data.\n' "$old_version"
    return 0
  fi

  if command -v dpkg-query >/dev/null 2>&1; then
    for pkg in romulus romulus-nightly desktop t3tools-desktop t3code t3code-nightly; do
      installed_version="$(dpkg-query -W -f='${Status}\t${Version}\n' "$pkg" 2>/dev/null | awk -F'\t' '$1 ~ /install ok installed/ { print $2; exit }' || true)"
      if [ -n "$installed_version" ]; then
        printf 'Romulus: detected existing %s package (v%s); upgrading in place to Tauri v2 while preserving user data.\n' "$pkg" "$installed_version"
        return 0
      fi
    done
  fi

  if [ -f "/opt/Romulus/resources/app.asar" ]; then
    printf 'Romulus: detected existing Electron installation in /opt/Romulus; upgrading in place to Tauri v2 while preserving user data.\n'
    return 0
  fi

  if [ -x "/opt/Romulus/romulus" ]; then
    printf 'Romulus: detected existing installation in /opt/Romulus; upgrading in place while preserving user data.\n'
    return 0
  fi

  if [ -x "/usr/bin/romulus" ]; then
    printf 'Romulus: detected existing installation at /usr/bin/romulus; upgrading in place while preserving user data.\n'
    return 0
  fi

  return 0
}

confirm_userdata_preserved() {
  user_home="$(resolve_user_home)"
  if [ -n "$user_home" ] && [ -f "$user_home/.rom/userdata/statev2.sqlite" ]; then
    printf 'Romulus: preserving existing database at %s/.rom/userdata/statev2.sqlite untouched.\n' "$user_home"
  fi
  if [ -n "$user_home" ] && [ -f "$user_home/.t3/userdata/statev2.sqlite" ]; then
    printf 'Romulus: preserving legacy database at %s/.t3/userdata/statev2.sqlite untouched.\n' "$user_home"
  fi
}

detect_existing_install
confirm_userdata_preserved

exit 0
