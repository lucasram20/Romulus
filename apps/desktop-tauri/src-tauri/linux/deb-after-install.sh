#!/bin/sh
set -eu

# Debian postinst hook: once Tauri v2 /usr/bin/romulus is verified present, clean any
# obsolete Electron runtime sidecars left under /opt/Romulus and refresh desktop/icon caches.
# Preserves ~/.rom/userdata and legacy ~/.t3/userdata unconditionally; never kills by pattern.
if [ -x "/usr/bin/romulus" ] && [ -f "/opt/Romulus/resources/app.asar" ]; then
  printf 'Romulus: removing obsolete Electron runtime sidecars in /opt/Romulus (user data untouched).\n'
  rm -rf \
    /opt/Romulus/resources/app.asar \
    /opt/Romulus/resources/app.asar.unpacked \
    /opt/Romulus/resources/app-update.yml \
    /opt/Romulus/locales \
    /opt/Romulus/chrome_100_percent.pak \
    /opt/Romulus/chrome_200_percent.pak \
    /opt/Romulus/resources.pak \
    /opt/Romulus/icudtl.dat \
    /opt/Romulus/v8_context_snapshot.bin \
    /opt/Romulus/snapshot_blob.bin \
    /opt/Romulus/libffmpeg.so \
    /opt/Romulus/libEGL.so \
    /opt/Romulus/libGLESv2.so \
    /opt/Romulus/libvk_swiftshader.so \
    /opt/Romulus/libvulkan.so.1 \
    /opt/Romulus/LICENSE.electron.txt \
    /opt/Romulus/LICENSES.chromium.html
  rmdir /opt/Romulus/resources 2>/dev/null || true
fi

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications 2>/dev/null || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor 2>/dev/null || true
fi

exit 0
