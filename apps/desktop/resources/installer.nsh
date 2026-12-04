!include "StrFunc.nsh"
!ifdef BUILD_UNINSTALLER
  ${UnStrRep}
  !define T3StrRep '${UnStrRep}'
!else
  ${StrRep}
  !define T3StrRep '${StrRep}'
  Var t3AppWasRunning
  Var romulusExistingVersion
  Var romulusExistingDir

  !macro customInit
    Push $0
    Push $R0

    StrCpy $romulusExistingVersion ""
    StrCpy $romulusExistingDir ""

    # Detect an existing Romulus installation in the current install context so upgrades land in-place.
    ReadRegStr $romulusExistingDir SHELL_CONTEXT "${INSTALL_REGISTRY_KEY}" InstallLocation
    ${If} $romulusExistingDir == ""
      ReadRegStr $romulusExistingDir SHELL_CONTEXT "${UNINSTALL_REGISTRY_KEY}" InstallLocation
    ${EndIf}
    ReadRegStr $romulusExistingVersion SHELL_CONTEXT "${UNINSTALL_REGISTRY_KEY}" DisplayVersion

    ${If} $romulusExistingDir == ""
      ReadRegStr $romulusExistingDir HKCU "${INSTALL_REGISTRY_KEY}" InstallLocation
    ${EndIf}
    ${If} $romulusExistingVersion == ""
      ReadRegStr $romulusExistingVersion HKCU "${UNINSTALL_REGISTRY_KEY}" DisplayVersion
    ${EndIf}

    # Fall back to detecting an unregistered install in the target or default per-user directory.
    ${If} $romulusExistingDir == ""
      ${If} ${FileExists} "$INSTDIR\${APP_EXECUTABLE_FILENAME}"
        StrCpy $romulusExistingDir "$INSTDIR"
      ${ElseIf} ${FileExists} "$LOCALAPPDATA\Programs\${PRODUCT_FILENAME}\${APP_EXECUTABLE_FILENAME}"
        StrCpy $romulusExistingDir "$LOCALAPPDATA\Programs\${PRODUCT_FILENAME}"
      ${EndIf}
    ${EndIf}

    ${If} $romulusExistingDir != ""
    ${OrIf} $romulusExistingVersion != ""
      # Respect an explicit /D= override; otherwise update the existing installation directory in-place.
      !insertmacro GetDParameter $R0
      ${If} $R0 == ""
      ${AndIf} $romulusExistingDir != ""
        StrCpy $INSTDIR $romulusExistingDir
      ${EndIf}

      # Keep silent and electron-updater (--updated) runs unattended; confirm interactively for manual runs.
      ${IfNot} ${Silent}
      ${AndIfNot} ${isUpdated}
        ${If} $romulusExistingVersion == "${VERSION}"
          StrCpy $0 "${PRODUCT_NAME} $romulusExistingVersion is already installed in:$\r$\n$INSTDIR$\r$\n$\r$\nReinstall or update it with ${PRODUCT_NAME} ${VERSION}? Your existing data and settings will be preserved."
        ${ElseIf} $romulusExistingVersion != ""
          StrCpy $0 "${PRODUCT_NAME} $romulusExistingVersion is already installed in:$\r$\n$INSTDIR$\r$\n$\r$\nUpdate it to ${PRODUCT_NAME} ${VERSION}? Your existing data and settings will be preserved."
        ${Else}
          StrCpy $0 "An existing ${PRODUCT_NAME} installation was detected in:$\r$\n$INSTDIR$\r$\n$\r$\nUpdate it to ${PRODUCT_NAME} ${VERSION}? Your existing data and settings will be preserved."
        ${EndIf}
        MessageBox MB_YESNO|MB_ICONINFORMATION "$0" /SD IDYES IDYES romulusContinueInstall
        Pop $R0
        Pop $0
        !insertmacro quitSuccess
        romulusContinueInstall:
      ${EndIf}
    ${EndIf}

    Pop $R0
    Pop $0
  !macroend
!endif

!macro customAppRunningMessages
  !ifndef BUILD_UNINSTALLER
    StrCpy $t3AppWasRunning 1
  !endif
  Push $0
  Push $1
  ${If} $IsPowerShellAvailable == 0
    System::Call 'kernel32::SetEnvironmentVariable(t "T3CODE_INSTALL_DIR", t "$INSTDIR")'
    nsExec::ExecToStack /TIMEOUT=${POWERSHELL_TIMEOUT_MS} `"$PowerShellPath" -NoProfile -NonInteractive -C "Get-CimInstance -ClassName Win32_Process | Where-Object { $$_.ExecutablePath -and [IO.Path]::GetDirectoryName($$_.ExecutablePath) -eq $$env:T3CODE_INSTALL_DIR } | ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($$_.ExecutablePath) } | Where-Object { $$_ -in 'Romulus', 'Romulus (Nightly)', 'T3 Code (Alpha)', 'T3 Code (Beta)', 'T3 Code (Nightly)' } | Select-Object -First 1 | ForEach-Object { [Console]::Write($$_) }"`
    Pop $0
    Pop $1
    System::Call 'kernel32::SetEnvironmentVariable(t "T3CODE_INSTALL_DIR", p 0)'
    ${If} $0 == 0
      ${If} $1 == "Romulus"
      ${OrIf} $1 == "Romulus (Nightly)"
      ${OrIf} $1 == "T3 Code (Alpha)"
      ${OrIf} $1 == "T3 Code (Beta)"
      ${OrIf} $1 == "T3 Code (Nightly)"
        ${T3StrRep} $appRunningMessage $appRunningMessage "${PRODUCT_NAME}" $1
        ${T3StrRep} $appClosingMessage $appClosingMessage "${PRODUCT_NAME}" $1
        ${T3StrRep} $appCannotBeClosedMessage $appCannotBeClosedMessage "${PRODUCT_NAME}" $1
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Pop $1
  Pop $0
!macroend

!macro customInstall
  !ifndef DO_NOT_CREATE_START_MENU_SHORTCUT
    ${IfNot} ${FileExists} "$newStartMenuLink"
      !insertmacro createMenuDirectory
      CreateShortCut "$newStartMenuLink" "$appExe" "" "$appExe" 0 "" "" "${APP_DESCRIPTION}"
      ClearErrors
      WinShell::SetLnkAUMI "$newStartMenuLink" "${APP_ID}"
    ${EndIf}
  !endif

  # The template relaunches after a silent install only with --force-run, which WinGet does not pass.
  ${If} ${Silent}
  ${AndIfNot} ${isForceRun}
  ${AndIf} $t3AppWasRunning == 1
    HideWindow
    ${StdUtils.ExecShellAsUser} $0 "$launchLink" "open" ""
  ${EndIf}
!macroend
