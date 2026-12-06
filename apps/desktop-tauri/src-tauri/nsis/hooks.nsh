; Romulus Tauri v2 NSIS branding and in-place upgrade hooks (Electron v0.1.x -> Tauri v2 v0.2.x).
; Guarantees:
;   1. Brands the installer and uninstaller with the Romulus icon (matching icon.ico).
;   2. Detects existing Electron (v0.1.x GUID keys such as `9cb37c8b-a11a-5d10-b604-9f273f5a3a04`
;      with `DisplayName` `"Romulus <version>"`, `Software\<GUID>\InstallLocation`, and
;      `$LOCALAPPDATA\Programs\Romulus`) and Tauri v2 installations on launch via
;      `MUI_CUSTOMFUNCTION_GUIINIT`, redirects `$INSTDIR` in place (unless `/D=` was passed), and
;      prompts interactively on legacy migrations (keeping silent, `/P`, and `/UPDATE` unattended).
;   3. Preserves `$PROFILE\.rom\userdata\statev2.sqlite` (and legacy `$PROFILE\.t3\userdata`)
;      unconditionally.
;   4. Cleans ALL obsolete Electron runtime sidecars and BOTH stale Electron registry keys
;      (`Uninstall\<GUID>` and `Software\<GUID>`) ONLY after the Tauri v2 binary is verified in
;      `$INSTDIR`, and refreshes any existing Desktop shortcut so it targets the new Tauri binary.
;   5. Never terminates processes by image name or pattern.

!ifdef TAURIDIR
  !ifndef MUI_UNICON
    !define MUI_UNICON "${TAURIDIR}\icons\icon.ico"
  !endif
!endif

!define MUI_CUSTOMFUNCTION_GUIINIT RomulusOnGuiInit
!define ROMULUS_ELECTRON_GUID "9cb37c8b-a11a-5d10-b604-9f273f5a3a04"

Var RomulusExistingDir
Var RomulusExistingVersion
Var RomulusLegacyUninstKey
Var RomulusLegacyUninstRoot
Var RomulusLegacyElectronDir
Var RomulusHasTauriInstall

!macro ROMULUS_SCAN_UNINSTALL_ROOT ROOT_HIVE ROOT_LABEL
  StrCpy $0 0
  ${Do}
    EnumRegKey $1 ${ROOT_HIVE} "${WINDOWSUNINSTKEY}" $0
    ${If} $1 == ""
      ${ExitDo}
    ${EndIf}
    IntOp $0 $0 + 1
    ReadRegStr $2 ${ROOT_HIVE} "${WINDOWSUNINSTKEY}\$1" "DisplayName"
    ; Match exact product names ("Romulus", "Romulus (Nightly)"), Electron versioned names
    ; ("Romulus 0.1.15"), and the known Milestone 1 Electron GUID key directly.
    StrCpy $5 $2 8
    ${If} $1 == "${ROMULUS_ELECTRON_GUID}"
    ${OrIf} $2 == "${PRODUCTNAME}"
    ${OrIf} $2 == "${PRODUCTNAME} (Nightly)"
    ${OrIf} $5 == "Romulus "
      ${If} $1 == "${PRODUCTNAME}"
        StrCpy $RomulusHasTauriInstall "1"
      ${EndIf}

      ; Electron-builder leaves Uninstall\InstallLocation empty and writes InstallLocation under
      ; Software\<GUID>, plus DisplayIcon inside the install directory. Check all three.
      ReadRegStr $3 ${ROOT_HIVE} "${WINDOWSUNINSTKEY}\$1" "InstallLocation"
      ${If} $3 == ""
        ReadRegStr $3 ${ROOT_HIVE} "Software\$1" "InstallLocation"
      ${EndIf}
      ${If} $3 == ""
        ReadRegStr $3 ${ROOT_HIVE} "${WINDOWSUNINSTKEY}\$1" "DisplayIcon"
        ${If} $3 != ""
          Push $3
          Call RomulusStripQuotes
          Pop $3
          ${GetParent} $3 $3
        ${EndIf}
      ${EndIf}
      Push $3
      Call RomulusStripQuotes
      Pop $3

      ReadRegStr $4 ${ROOT_HIVE} "${WINDOWSUNINSTKEY}\$1" "DisplayVersion"

      ${If} $1 != "${PRODUCTNAME}"
        ${If} $RomulusLegacyUninstKey == ""
          StrCpy $RomulusLegacyUninstKey $1
          StrCpy $RomulusLegacyUninstRoot "${ROOT_LABEL}"
        ${EndIf}
        ${If} $RomulusLegacyElectronDir == ""
        ${AndIf} $3 != ""
          StrCpy $RomulusLegacyElectronDir $3
        ${EndIf}
      ${EndIf}

      ${If} $RomulusExistingDir == ""
      ${AndIf} $3 != ""
        StrCpy $RomulusExistingDir $3
      ${EndIf}
      ${If} $RomulusExistingVersion == ""
      ${AndIf} $4 != ""
        StrCpy $RomulusExistingVersion $4
      ${EndIf}
    ${EndIf}
  ${Loop}
!macroend

!macro ROMULUS_CLEAN_ELECTRON_SIDECARS TARGET_DIR
  ${If} ${FileExists} "${TARGET_DIR}\resources\app.asar"
  ${OrIf} ${FileExists} "${TARGET_DIR}\Uninstall Romulus.exe"
  ${OrIf} ${FileExists} "${TARGET_DIR}\icudtl.dat"
  ${OrIf} ${FileExists} "${TARGET_DIR}\LICENSES.chromium.html"
    DetailPrint "Romulus: cleaning obsolete Electron runtime sidecars in ${TARGET_DIR} (user data untouched)."
    Delete "${TARGET_DIR}\resources\app.asar"
    Delete "${TARGET_DIR}\resources\app-update.yml"
    Delete "${TARGET_DIR}\resources\elevate.exe"
    ${If} ${FileExists} "${TARGET_DIR}\resources\app.asar.unpacked\*.*"
      RMDir /r "${TARGET_DIR}\resources\app.asar.unpacked"
    ${EndIf}
    ${If} ${FileExists} "${TARGET_DIR}\resources\resource-monitor\*.*"
      RMDir /r "${TARGET_DIR}\resources\resource-monitor"
    ${EndIf}
    RMDir "${TARGET_DIR}\resources"

    Delete "${TARGET_DIR}\Uninstall Romulus.exe"
    Delete "${TARGET_DIR}\uninstallerIcon.ico"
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
    Delete "${TARGET_DIR}\vk_swiftshader_icd.json"
    Delete "${TARGET_DIR}\vulkan-1.dll"
    Delete "${TARGET_DIR}\d3dcompiler_47.dll"
    Delete "${TARGET_DIR}\dxcompiler.dll"
    Delete "${TARGET_DIR}\dxil.dll"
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
    Push $5

    StrCpy $RomulusExistingDir ""
    StrCpy $RomulusExistingVersion ""
    StrCpy $RomulusLegacyUninstKey ""
    StrCpy $RomulusLegacyUninstRoot ""
    StrCpy $RomulusLegacyElectronDir ""
    StrCpy $RomulusHasTauriInstall ""

    ; Scan HKCU first (electron-builder v0.1.x GUID keys + Tauri v2 currentUser installs),
    ; then HKLM for any prior per-machine install.
    !insertmacro ROMULUS_SCAN_UNINSTALL_ROOT HKCU "HKCU"
    ${If} $RomulusExistingDir == ""
    ${OrIf} $RomulusExistingVersion == ""
    ${OrIf} $RomulusLegacyUninstKey == ""
      !insertmacro ROMULUS_SCAN_UNINSTALL_ROOT HKLM "HKLM"
    ${EndIf}

    ; Direct fallback read of electron-builder's Software\<GUID>\InstallLocation key.
    ${If} $RomulusLegacyElectronDir == ""
      ReadRegStr $3 HKCU "Software\${ROMULUS_ELECTRON_GUID}" "InstallLocation"
      ${If} $3 != ""
        Push $3
        Call RomulusStripQuotes
        Pop $3
        StrCpy $RomulusLegacyElectronDir $3
        ${If} $RomulusExistingDir == ""
          StrCpy $RomulusExistingDir $3
        ${EndIf}
        ${If} $RomulusLegacyUninstKey == ""
          StrCpy $RomulusLegacyUninstKey "${ROMULUS_ELECTRON_GUID}"
          StrCpy $RomulusLegacyUninstRoot "HKCU"
        ${EndIf}
      ${EndIf}
    ${EndIf}

    ; Fallback detection for unregistered installs in Electron's or Tauri's default locations.
    ${If} $RomulusExistingDir == ""
      ${If} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\resources\app.asar"
      ${OrIf} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\Uninstall Romulus.exe"
        StrCpy $RomulusExistingDir "$LOCALAPPDATA\Programs\Romulus"
        StrCpy $RomulusLegacyElectronDir "$LOCALAPPDATA\Programs\Romulus"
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

      ; Prompt interactively when migrating a legacy Electron or unregistered install (Tauri-to-Tauri
      ; upgrades already have Tauri's built-in PageReinstall, avoiding duplicate prompts while
      ; POSTINSTALL still unconditionally removes any leftover Electron sidecars and registry keys).
      ${IfNot} ${Silent}
      ${AndIf} $PassiveMode != "1"
      ${AndIf} $UpdateMode != "1"
        ${If} $RomulusHasTauriInstall != "1"
          ${If} $RomulusExistingVersion == "${VERSION}"
            StrCpy $0 "${PRODUCTNAME} $RomulusExistingVersion is already installed in:$\r$\n$INSTDIR$\r$\n$\r$\nReinstall or update it with ${PRODUCTNAME} ${VERSION}? Your existing data and settings will be preserved."
          ${ElseIf} $RomulusExistingVersion != ""
            StrCpy $0 "${PRODUCTNAME} $RomulusExistingVersion is already installed in:$\r$\n$INSTDIR$\r$\n$\r$\nUpdate it to ${PRODUCTNAME} ${VERSION}? Your existing data and settings will be preserved."
          ${Else}
            StrCpy $0 "An existing ${PRODUCTNAME} installation was detected in:$\r$\n$INSTDIR$\r$\n$\r$\nUpdate it to ${PRODUCTNAME} ${VERSION}? Your existing data and settings will be preserved."
          ${EndIf}
          MessageBox MB_YESNO|MB_ICONINFORMATION "$0" /SD IDYES IDYES romulusContinueInstall
          Pop $5
          Pop $4
          Pop $3
          Pop $2
          Pop $1
          Pop $0
          Quit
          romulusContinueInstall:
        ${EndIf}
      ${EndIf}
    ${EndIf}

    Pop $5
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

  ; If migrating from an Electron install in a different directory, ask the user to close it first
  ; using Tauri's standard RestartManager check (never killing processes by broad pattern).
  ${If} $RomulusLegacyElectronDir != ""
  ${AndIf} "$RomulusLegacyElectronDir" != "$INSTDIR"
    ${If} ${FileExists} "$RomulusLegacyElectronDir\Romulus.exe"
      !insertmacro CheckIfAppIsRunning "$RomulusLegacyElectronDir\Romulus.exe" "${PRODUCTNAME}"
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

  ; Only clean obsolete Electron sidecars and stale registry keys once Tauri v2 is verified in $INSTDIR.
  StrCpy $0 "0"
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    StrCpy $0 "1"
  ${ElseIf} ${FileExists} "$INSTDIR\romulus.exe"
    StrCpy $0 "1"
  ${ElseIf} ${FileExists} "$INSTDIR\Romulus.exe"
    StrCpy $0 "1"
  ${EndIf}

  ${If} $0 == "1"
    !insertmacro ROMULUS_CLEAN_ELECTRON_SIDECARS "$INSTDIR"

    ; If the user migrated from an Electron directory other than $INSTDIR, remove that obsolete
    ; Electron binary and its sidecars so two copies of Romulus cannot coexist.
    ${If} $RomulusLegacyElectronDir != ""
    ${AndIf} "$RomulusLegacyElectronDir" != "$INSTDIR"
      ${If} ${FileExists} "$RomulusLegacyElectronDir\resources\app.asar"
      ${OrIf} ${FileExists} "$RomulusLegacyElectronDir\Uninstall Romulus.exe"
      ${OrIf} ${FileExists} "$RomulusLegacyElectronDir\icudtl.dat"
        !insertmacro ROMULUS_CLEAN_ELECTRON_SIDECARS "$RomulusLegacyElectronDir"
        Delete "$RomulusLegacyElectronDir\Romulus.exe"
        RMDir "$RomulusLegacyElectronDir"
      ${EndIf}
    ${EndIf}

    ${If} "$INSTDIR" != "$LOCALAPPDATA\Programs\Romulus"
    ${AndIf} "$RomulusLegacyElectronDir" != "$LOCALAPPDATA\Programs\Romulus"
      ${If} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\resources\app.asar"
      ${OrIf} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\Uninstall Romulus.exe"
      ${OrIf} ${FileExists} "$LOCALAPPDATA\Programs\Romulus\icudtl.dat"
        !insertmacro ROMULUS_CLEAN_ELECTRON_SIDECARS "$LOCALAPPDATA\Programs\Romulus"
        Delete "$LOCALAPPDATA\Programs\Romulus\Romulus.exe"
        RMDir "$LOCALAPPDATA\Programs\Romulus"
      ${EndIf}
    ${EndIf}

    ; Remove stale Electron v0.1.x GUID Uninstall + Software registry entries so Apps & Features
    ; shows a single Romulus entry and legacy installers no longer see ghost v0.1.x state.
    ${If} $RomulusLegacyUninstKey != ""
    ${AndIf} $RomulusLegacyUninstKey != "${PRODUCTNAME}"
      ${If} $RomulusLegacyUninstRoot == "HKCU"
        DeleteRegKey HKCU "${WINDOWSUNINSTKEY}\$RomulusLegacyUninstKey"
        DeleteRegKey HKCU "Software\$RomulusLegacyUninstKey"
        DetailPrint "Romulus: cleaned obsolete Electron registry entries ($RomulusLegacyUninstKey)."
      ${EndIf}
    ${EndIf}

    DeleteRegKey HKCU "${WINDOWSUNINSTKEY}\${ROMULUS_ELECTRON_GUID}"
    DeleteRegKey HKCU "Software\${ROMULUS_ELECTRON_GUID}"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "electron.app.Romulus"

    ; Clean stale Electron v0.1.x Chromium/updater AppData directories (never touching
    ; $PROFILE\.rom, $PROFILE\.t3, or Tauri v2's com.lucasram20.romulus profile).
    ${If} ${FileExists} "$APPDATA\t3code-v2\*.*"
      RMDir /r "$APPDATA\t3code-v2"
    ${EndIf}
    ${If} ${FileExists} "$LOCALAPPDATA\romulus-updater\*.*"
      RMDir /r "$LOCALAPPDATA\romulus-updater"
    ${EndIf}
    ${If} ${FileExists} "$LOCALAPPDATA\t3code-updater\*.*"
      RMDir /r "$LOCALAPPDATA\t3code-updater"
    ${EndIf}

    ; Refresh any existing Desktop shortcut so it points at the freshly installed Tauri binary.
    ${If} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
      CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    ${EndIf}
  ${EndIf}

  ${If} ${FileExists} "$PROFILE\.rom\userdata\statev2.sqlite"
    DetailPrint "Romulus: verified user database preserved at $PROFILE\.rom\userdata\statev2.sqlite."
  ${EndIf}

  Pop $0
!macroend
