; Romulus Tauri v2 NSIS branding and in-place upgrade hooks (Electron v0.1.x -> Tauri v2 v0.2.x).
; Guarantees:
;   1. Brands the installer and uninstaller with the Romulus icon (matching icon.ico).
;   2. Detects existing Electron (v0.1.x GUID keys & $LOCALAPPDATA\Programs\Romulus) and Tauri v2
;      installations on launch via MUI_CUSTOMFUNCTION_GUIINIT before the Welcome page appears,
;      redirects $INSTDIR in place (unless /D= was explicitly passed), and prompts interactively
;      (while keeping silent, passive /P, and /UPDATE runs fully unattended).
;   3. Preserves $PROFILE\.rom\userdata\statev2.sqlite (and legacy $PROFILE\.t3\userdata) unconditionally.
;   4. Cleans obsolete Electron runtime sidecars and stale Electron Uninstall registry keys ONLY
;      after the Tauri v2 binary is verified in $INSTDIR.
;   5. Never terminates processes by image name or pattern.

!ifdef TAURIDIR
  !ifndef MUI_UNICON
    !define MUI_UNICON "${TAURIDIR}\icons\icon.ico"
  !endif
!endif

!define MUI_CUSTOMFUNCTION_GUIINIT RomulusOnGuiInit

Var RomulusExistingDir
Var RomulusExistingVersion
Var RomulusLegacyUninstKey
Var RomulusLegacyUninstRoot

!macro ROMULUS_SCAN_UNINSTALL_ROOT ROOT_HIVE ROOT_LABEL
  StrCpy $0 0
  ${Do}
    EnumRegKey $1 ${ROOT_HIVE} "${WINDOWSUNINSTKEY}" $0
    ${If} $1 == ""
      ${ExitDo}
    ${EndIf}
    IntOp $0 $0 + 1
    ReadRegStr $2 ${ROOT_HIVE} "${WINDOWSUNINSTKEY}\$1" "DisplayName"
    ${If} $2 == "${PRODUCTNAME}"
    ${OrIf} $2 == "${PRODUCTNAME} (Nightly)"
      ReadRegStr $3 ${ROOT_HIVE} "${WINDOWSUNINSTKEY}\$1" "InstallLocation"
      Push $3
      Call RomulusStripQuotes
      Pop $3
      ReadRegStr $4 ${ROOT_HIVE} "${WINDOWSUNINSTKEY}\$1" "DisplayVersion"
      ${If} $RomulusExistingDir == ""
      ${AndIf} $3 != ""
        StrCpy $RomulusExistingDir $3
      ${EndIf}
      ${If} $RomulusExistingVersion == ""
      ${AndIf} $4 != ""
        StrCpy $RomulusExistingVersion $4
      ${EndIf}
      ${If} $1 != "${PRODUCTNAME}"
      ${AndIf} $RomulusLegacyUninstKey == ""
        StrCpy $RomulusLegacyUninstKey $1
        StrCpy $RomulusLegacyUninstRoot "${ROOT_LABEL}"
      ${EndIf}
    ${EndIf}
  ${Loop}
!macroend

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

    Delete "${TARGET_DIR}\Uninstall Romulus.exe"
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

; Defined in NSIS_HOOK_PREFINISHPAGE so it expands after Tauri's !defines/Vars and before MUI_LANGUAGE.
!macro NSIS_HOOK_PREFINISHPAGE
  Function RomulusStripQuotes
    Exch $R0
    Push $R1
    StrCpy $R1 $R0 1
    ${If} $R1 == '"'
      StrCpy $R0 $R0 "" 1
    ${EndIf}
    StrCpy $R1 $R0 1 -1
    ${If} $R1 == '"'
      StrCpy $R0 $R0 -1
    ${EndIf}
    StrCpy $R1 $R0 1 -1
    ${If} $R1 == '\'
      StrCpy $R0 $R0 -1
    ${EndIf}
    Pop $R1
    Exch $R0
  FunctionEnd

  Function RomulusOnGuiInit
    Push $0
    Push $1
    Push $2
    Push $3
    Push $4

    StrCpy $RomulusExistingDir ""
    StrCpy $RomulusExistingVersion ""
    StrCpy $RomulusLegacyUninstKey ""
    StrCpy $RomulusLegacyUninstRoot ""

    ; Scan HKCU first (electron-builder v0.1.x GUID keys + Tauri v2 currentUser installs),
    ; then HKLM for any prior per-machine install.
    !insertmacro ROMULUS_SCAN_UNINSTALL_ROOT HKCU "HKCU"
    ${If} $RomulusExistingDir == ""
    ${OrIf} $RomulusExistingVersion == ""
      !insertmacro ROMULUS_SCAN_UNINSTALL_ROOT HKLM "HKLM"
    ${EndIf}

    ; Fallback detection for unregistered installs in Electron's or Tauri's default locations.
    ${If} $RomulusExistingDir == ""
      ${If} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\resources\app.asar"
        StrCpy $RomulusExistingDir "$LOCALAPPDATA\Programs\Romulus"
      ${ElseIf} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\Romulus.exe"
        StrCpy $RomulusExistingDir "$LOCALAPPDATA\Programs\Romulus"
      ${ElseIf} ${FileExists} "$LOCALAPPDATA\Romulus\romulus.exe"
        StrCpy $RomulusExistingDir "$LOCALAPPDATA\Romulus"
      ${ElseIf} ${FileExists} "$PROGRAMFILES64\Romulus\Romulus.exe"
        StrCpy $RomulusExistingDir "$PROGRAMFILES64\Romulus"
      ${EndIf}
    ${EndIf}

    ${If} $RomulusExistingDir != ""
    ${OrIf} $RomulusExistingVersion != ""
      ; Respect an explicit /D= override; otherwise update the existing installation directory in-place.
      ${If} $CmdLineInstallDir == ""
      ${AndIf} $RomulusExistingDir != ""
        StrCpy $INSTDIR $RomulusExistingDir
      ${EndIf}

      ${If} $ExistingVersion == ""
      ${AndIf} $RomulusExistingVersion != ""
        StrCpy $ExistingVersion $RomulusExistingVersion
      ${EndIf}

      ; Keep silent, passive (/P), and auto-updater (/UPDATE) runs unattended; prompt interactively otherwise.
      ${IfNot} ${Silent}
      ${AndIf} $PassiveMode != "1"
      ${AndIf} $UpdateMode != "1"
        ${If} $RomulusExistingVersion == "${VERSION}"
          StrCpy $0 "${PRODUCTNAME} $RomulusExistingVersion is already installed in:$\r$\n$INSTDIR$\r$\n$\r$\nReinstall or update it with ${PRODUCTNAME} ${VERSION}? Your existing data and settings will be preserved."
        ${ElseIf} $RomulusExistingVersion != ""
          StrCpy $0 "${PRODUCTNAME} $RomulusExistingVersion is already installed in:$\r$\n$INSTDIR$\r$\n$\r$\nUpdate it to ${PRODUCTNAME} ${VERSION}? Your existing data and settings will be preserved."
        ${Else}
          StrCpy $0 "An existing ${PRODUCTNAME} installation was detected in:$\r$\n$INSTDIR$\r$\n$\r$\nUpdate it to ${PRODUCTNAME} ${VERSION}? Your existing data and settings will be preserved."
        ${EndIf}
        MessageBox MB_YESNO|MB_ICONINFORMATION "$0" /SD IDYES IDYES romulusContinueInstall
        Pop $4
        Pop $3
        Pop $2
        Pop $1
        Pop $0
        Quit
        romulusContinueInstall:
      ${EndIf}
    ${EndIf}

    Pop $4
    Pop $3
    Pop $2
    Pop $1
    Pop $0
  FunctionEnd
!macroend

!macro NSIS_HOOK_PREINSTALL
  ${If} $RomulusExistingDir != ""
    ${If} $RomulusExistingVersion != ""
      DetailPrint "Romulus: updating existing installation v$RomulusExistingVersion in $INSTDIR in place."
    ${Else}
      DetailPrint "Romulus: updating existing installation in $INSTDIR in place."
    ${EndIf}
  ${EndIf}

  ; Confirm user databases under $PROFILE\.rom\userdata and legacy $PROFILE\.t3\userdata stay untouched.
  ${If} ${FileExists} "$PROFILE\.rom\userdata\statev2.sqlite"
    DetailPrint "Romulus: preserving existing database at $PROFILE\.rom\userdata\statev2.sqlite."
  ${EndIf}
  ${If} ${FileExists} "$PROFILE\.t3\userdata\statev2.sqlite"
    DetailPrint "Romulus: preserving legacy database at $PROFILE\.t3\userdata\statev2.sqlite."
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $0

  ; Only clean obsolete Electron sidecars and stale Uninstall keys once Tauri v2 is verified in $INSTDIR.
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

    ; Remove stale Electron v0.1.x GUID Uninstall registry entry so Apps & Features shows one Romulus entry.
    ${If} $RomulusLegacyUninstKey != ""
    ${AndIf} $RomulusLegacyUninstKey != "${PRODUCTNAME}"
      ${If} $RomulusLegacyUninstRoot == "HKCU"
        DeleteRegKey HKCU "${WINDOWSUNINSTKEY}\$RomulusLegacyUninstKey"
        DetailPrint "Romulus: cleaned obsolete Electron uninstall entry ($RomulusLegacyUninstKey)."
      ${EndIf}
    ${EndIf}
  ${EndIf}

  ${If} ${FileExists} "$PROFILE\.rom\userdata\statev2.sqlite"
    DetailPrint "Romulus: verified user database preserved at $PROFILE\.rom\userdata\statev2.sqlite."
  ${EndIf}

  Pop $0
!macroend
