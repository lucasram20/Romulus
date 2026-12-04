#!/bin/sh
set -eu

# Debian preinst hook: detect an existing Romulus installation for in-place upgrades.
# Never kill running Romulus processes here because in-app DebUpdater invokes dpkg
# from the running Electron process and relaunches cleanly after installation.
action="${1:-}"
old_version="${2:-}"

if [ "$action" = "upgrade" ] && [ -n "$old_version" ]; then
  printf 'Romulus: detected existing installation (v%s); upgrading in place while preserving user data.\n' "$old_version"
elif command -v dpkg-query >/dev/null 2>&1; then
  installed_version="$(dpkg-query -W -f='${Status}\t${Version}\n' romulus 2>/dev/null | awk -F'\t' '$1 ~ /install ok installed/ { print $2; exit }' || true)"
  if [ -n "$installed_version" ]; then
    printf 'Romulus: detected existing installation (v%s); upgrading in place while preserving user data.\n' "$installed_version"
  elif [ -x "/opt/Romulus/romulus" ]; then
    printf 'Romulus: detected existing installation in /opt/Romulus; upgrading in place while preserving user data.\n'
  fi
elif [ -x "/opt/Romulus/romulus" ]; then
  printf 'Romulus: detected existing installation in /opt/Romulus; upgrading in place while preserving user data.\n'
fi

exit 0
