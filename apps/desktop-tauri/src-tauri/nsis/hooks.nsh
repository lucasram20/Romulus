; Romulus Tauri v2 NSIS in-place upgrade hooks (Electron v0.1.x -> Tauri v2 v0.2.x).
; Guarantees:
;   1. Detects existing Electron Romulus installations via HKCU uninstall registry keys
;      and $LOCALAPPDATA\Programs\Romulus.
;   2. Preserves $PROFILE\.rom\userdata\statev2.sqlite (and all user data) unconditionally.
;   3. Cleans obsolete Electron runtime sidecars ONLY after the Tauri binary is installed cleanly.
;   4. Never terminates processes by image name or pattern.

!macro ROMULUS_CLEAN_ELECTRON_SIDECARS TARGET_DIR
  ${If} ${FileExists} "${TARGET_DIR}\resources\app.asar"
    DetailPrint "Romulus: cleaning obsolete Electron runtime sidecars in ${TARGET_DIR} (user data untouched)."
    Delete "${TARGET_DIR}\resources\app.asar"
    Delete "${TARGET_DIR}\resources\app-update.yml"
    Delete "${TARGET_DIR}\resources\elevate.exe"
    ${If} ${FileExists} "${TARGET_DIR}\resources\app.asar.unpacked\*.*"
      RMDir /r "${TARGET_DIR}\resources\app.asar.unpacked"
    ${EndIf}
    RMDir "${TARGET_DIR}\resources"

    Delete "${TARGET_DIR}\chrome_100_percent.pak"
    Delete "${TARGET_DIR}\chrome_200_percent.pak"
    Delete "${TARGET_DIR}\resources.pak"
    Delete "${TARGET_DIR}\icudtl.dat"
    Delete "${TARGET_DIR}\v8_context_snapshot.bin"
    Delete "${TARGET_DIR}\snapshot_blob.bin"
    Delete "${TARGET_DIR}\ffmpeg.dll"
    Delete "${TARGET_DIR}\libEGL.dll"
    Delete "${TARGET_DIR}\libGLESv2.dll"
    Delete "${TARGET_DIR}\vk_swiftshader.dll"
    Delete "${TARGET_DIR}\vulkan-1.dll"
    Delete "${TARGET_DIR}\d3dcompiler_47.dll"
    Delete "${TARGET_DIR}\LICENSE.electron.txt"
    Delete "${TARGET_DIR}\LICENSES.chromium.html"
    Delete "${TARGET_DIR}\locales\*.pak"
    RMDir "${TARGET_DIR}\locales"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  Push $0
  Push $1
  Push $2
  Push $R0

  StrCpy $0 ""
  StrCpy $1 ""

  ; Inspect existing Electron Romulus v0.1.x HKCU uninstall registry entries.
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\com.lucasram20.romulus" "InstallLocation"
  ReadRegStr $1 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\com.lucasram20.romulus" "DisplayVersion"

  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Romulus" "InstallLocation"
  ${EndIf}
  ${If} $1 == ""
    ReadRegStr $1 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Romulus" "DisplayVersion"
  ${EndIf}

  ; Fallback detection in default per-user Electron install directory.
  ${If} $0 == ""
    ${If} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\resources\app.asar"
      StrCpy $0 "$LOCALAPPDATA\Programs\Romulus"
    ${ElseIf} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\Romulus.exe"
      StrCpy $0 "$LOCALAPPDATA\Programs\Romulus"
    ${EndIf}
  ${EndIf}

  ${If} $0 != ""
    ${If} $1 != ""
      DetailPrint "Romulus: detected existing installation v$1 in $0; upgrading in place to Tauri v2."
    ${Else}
      DetailPrint "Romulus: detected existing installation in $0; upgrading in place to Tauri v2."
    ${EndIf}
  ${EndIf}

  ; Confirm user database under $PROFILE\.rom\userdata is preserved unconditionally.
  ${If} ${FileExists} "$PROFILE\.rom\userdata\statev2.sqlite"
    DetailPrint "Romulus: preserving existing database at $PROFILE\.rom\userdata\statev2.sqlite."
  ${EndIf}

  Pop $R0
  Pop $2
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  Push $1

  ; Only clean obsolete Electron sidecars once the Tauri v2 executable is verified in $INSTDIR.
  StrCpy $0 "0"
  ${If} ${FileExists} "$INSTDIR\romulus.exe"
    StrCpy $0 "1"
  ${ElseIf} ${FileExists} "$INSTDIR\Romulus.exe"
    StrCpy $0 "1"
  ${EndIf}

  ${If} $0 == "1"
    !insertmacro ROMULUS_CLEAN_ELECTRON_SIDECARS "$INSTDIR"

    ${If} "$INSTDIR" != "$LOCALAPPDATA\Programs\Romulus"
      ${If} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\resources\app.asar"
        !insertmacro ROMULUS_CLEAN_ELECTRON_SIDECARS "$LOCALAPPDATA\Programs\Romulus"
      ${EndIf}
    ${EndIf}
  ${EndIf}

  ${If} ${FileExists} "$PROFILE\.rom\userdata\statev2.sqlite"
    DetailPrint "Romulus: verified user database preserved at $PROFILE\.rom\userdata\statev2.sqlite."
  ${EndIf}

  Pop $1
  Pop $0
!macroend
