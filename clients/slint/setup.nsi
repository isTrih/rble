Unicode true
RequestExecutionLevel user
ManifestDPIAware true
!ifdef RBLE_DELTA
  ; Keep the installed program visible to zstd's external dictionary.
  SetCompress off
!else
  SetCompressor /SOLID lzma
  SetCompressorDictSize 16
!endif
!include "MUI2.nsh"
!include "x64.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
Var AutoUpdate
Var ReturnCall
Var Retries

Name "Rble"
Caption "Rble 安装程序"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Rble"
ShowInstDetails nevershow
ShowUninstDetails nevershow
BrandingText "Rble · ${VERSION} · 预览版 ${BUILD}"
VIProductVersion "${VERSION}.${BUILD}"
VIAddVersionKey /LANG=2052 "ProductName" "Rble"
VIAddVersionKey /LANG=2052 "FileDescription" "Rble 安装程序"
VIAddVersionKey /LANG=2052 "FileVersion" "${VERSION}.${BUILD}"
VIAddVersionKey /LANG=2052 "ProductVersion" "${VERSION}.${BUILD}"
VIAddVersionKey /LANG=2052 "LegalCopyright" "Rble contributors"
!define MUI_ICON "rble.ico"
!define MUI_UNICON "rble.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "安装 Rble"
!define MUI_WELCOMEPAGE_TEXT "将为当前用户安装 Rble。$\r$\n$\r$\n更新前请先结束语音，右键单击托盘图标，选择「退出 Rble」。你的登录和声音设置会保留。"
!define MUI_FINISHPAGE_RUN "$INSTDIR\Rble.exe"
!define MUI_FINISHPAGE_RUN_TEXT "打开 Rble"
!define MUI_FINISHPAGE_SHOWREADME ""
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_TEXT "在桌面创建快捷方式"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateDesktopShortcut
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Rble"

Function .onInit
  ${IfNot} ${IsNativeAMD64}
    MessageBox MB_OK|MB_ICONSTOP "Rble 仅支持 64 位 x64 处理器。" /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
  ReadRegStr $0 HKLM "SOFTWARE\Microsoft\Windows NT\CurrentVersion" "CurrentBuildNumber"
  ${If} $0 < 19045
    MessageBox MB_OK|MB_ICONSTOP "需要 Windows 10 22H2 或更新版本。" /SD IDOK
    Abort
  ${EndIf}
  ReadRegDWORD $0 HKCU "${UNINSTALL_KEY}" "RbleBuild"
  ${If} $0 > ${BUILD}
    MessageBox MB_OK|MB_ICONSTOP "已经安装了更高版本的 Rble。" /SD IDOK
    Abort
  ${EndIf}
  ; A CI or unattended /S installation alone must never start the client.
  StrCpy $AutoUpdate 0
  StrCpy $ReturnCall 0
  StrCpy $Retries 60
  ${If} ${Silent}
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/RBLEAUTO" $1
    ${IfNot} ${Errors}
      StrCpy $AutoUpdate 1
      ClearErrors
      ${GetOptions} $0 "/RBLEVOICE" $1
      ${IfNot} ${Errors}
        StrCpy $ReturnCall 1
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ; Use a fixed per-user destination even when launched from a legacy ZIP.
  StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Rble"
FunctionEnd

; Preserve existing shortcuts, including user replacements made after install.
!macro MakeLink root key
  ${IfNot} ${FileExists} "${root}\Rble.lnk"
    ClearErrors
    CreateShortcut "${root}\Rble.lnk" "$INSTDIR\Rble.exe"
    ${IfNot} ${Errors}
      GetFileTime "${root}\Rble.lnk" $0 $1
      WriteRegStr HKCU "${UNINSTALL_KEY}" "${key}" "$0-$1"
    ${EndIf}
  ${EndIf}
!macroend

!macro RemoveLink root key
  ${If} ${FileExists} "${root}\Rble.lnk"
    ReadRegStr $2 HKCU "${UNINSTALL_KEY}" "${key}"
    GetFileTime "${root}\Rble.lnk" $0 $1
    ${If} $2 == "$0-$1"
      Delete "${root}\Rble.lnk"
    ${EndIf}
  ${EndIf}
!macroend

Function CreateDesktopShortcut
  SetRegView 64
  !insertmacro MakeLink "$DESKTOP" "DesktopLink"
FunctionEnd

Section "Rble"
  SetRegView 64
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  SetOverwrite on
  ; Extract before replacing the running copy. Never terminate an active call.
  File /oname=Rble.pending "${SOURCE}\Rble.exe"
  !ifdef RBLE_WEBVIEW_LOADER
    File /oname=WebView2Loader.pending "${SOURCE}\WebView2Loader.dll"
  !endif
  retry:
    IfFileExists "$INSTDIR\Rble.exe" backup install
  backup:
    ; A loaded image may be renameable on NTFS. Test for exclusive write
    ; first, without truncating the executable or terminating the process.
    ClearErrors
    FileOpen $0 "$INSTDIR\Rble.exe" a
    IfErrors busy
    FileClose $0
    Delete "$INSTDIR\Rble.previous"
    ClearErrors
    Rename "$INSTDIR\Rble.exe" "$INSTDIR\Rble.previous"
    IfErrors busy
  install:
    !ifdef RBLE_WEBVIEW_LOADER
      Delete "$INSTDIR\WebView2Loader.previous"
      ${If} ${FileExists} "$INSTDIR\WebView2Loader.dll"
        ClearErrors
        Rename "$INSTDIR\WebView2Loader.dll" "$INSTDIR\WebView2Loader.previous"
        IfErrors recover
      ${EndIf}
      ClearErrors
      Rename "$INSTDIR\WebView2Loader.pending" "$INSTDIR\WebView2Loader.dll"
      IfErrors restore_loader
    !endif
    ClearErrors
    Rename "$INSTDIR\Rble.pending" "$INSTDIR\Rble.exe"
    IfErrors restore_pair
    !ifdef RBLE_WEBVIEW_LOADER
      Delete "$INSTDIR\WebView2Loader.previous"
    !endif
    Delete "$INSTDIR\Rble.previous"
    SetOutPath "$INSTDIR\Notices"
    File "${SOURCE}\Notices\LICENSE"
    File "${SOURCE}\Notices\Lucide-License.txt"
    Delete "$INSTDIR\Notices\OpenMoji-Credits.md"
    Delete "$INSTDIR\Notices\OpenMoji-License.txt"
    File "${SOURCE}\Notices\TossFace-Credits.md"
    File "${SOURCE}\Notices\TossFace-License.txt"
    File "${SOURCE}\Notices\Third-Party.txt"
    SetOutPath "$INSTDIR"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    !insertmacro MakeLink "$SMPROGRAMS" "MenuLink"
    WriteRegStr HKCU "Software\Classes\AppUserModelId\Rble.Desktop" "DisplayName" "Rble"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Rble"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}.${BUILD}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Rble"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\Rble.exe"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "RbleBuild" ${BUILD}
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
    Goto done
  restore_pair:
    !ifdef RBLE_WEBVIEW_LOADER
      Rename "$INSTDIR\WebView2Loader.dll" "$INSTDIR\WebView2Loader.pending"
    restore_loader:
      Rename "$INSTDIR\WebView2Loader.previous" "$INSTDIR\WebView2Loader.dll"
    !endif
  recover:
    Rename "$INSTDIR\Rble.previous" "$INSTDIR\Rble.exe"
  busy:
    ; The app starts us before quitting. Never kill the old process, even on timeout.
    ${If} $AutoUpdate == 1
    ${AndIf} $Retries > 0
      IntOp $Retries $Retries - 1
      Sleep 250
      Goto retry
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "无法替换 Rble。请在托盘退出 Rble 后重试。" /SD IDCANCEL IDRETRY retry
    Delete "$INSTDIR\Rble.pending"
    !ifdef RBLE_WEBVIEW_LOADER
      Delete "$INSTDIR\WebView2Loader.pending"
    !endif
    Abort
  done:
    ${If} $AutoUpdate == 1
      ${If} $ReturnCall == 1
        Exec '"$INSTDIR\Rble.exe" --after-update-call'
      ${Else}
        Exec '"$INSTDIR\Rble.exe"'
      ${EndIf}
    ${EndIf}
SectionEnd

Section "Uninstall"
  SetRegView 64
  SetShellVarContext current
  retry:
    ClearErrors
    Delete "$INSTDIR\Rble.exe"
    IfErrors 0 cleanup
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "请先从托盘退出 Rble，再重试卸载。" /SD IDCANCEL IDRETRY retry
    Abort
  cleanup:
    !insertmacro RemoveLink "$SMPROGRAMS" "MenuLink"
    !insertmacro RemoveLink "$DESKTOP" "DesktopLink"
    Delete "$INSTDIR\Notices\LICENSE"
    Delete "$INSTDIR\Notices\Lucide-License.txt"
    Delete "$INSTDIR\Notices\TossFace-Credits.md"
    Delete "$INSTDIR\Notices\TossFace-License.txt"
    Delete "$INSTDIR\Notices\Third-Party.txt"
    !ifdef RBLE_WEBVIEW_LOADER
      Delete "$INSTDIR\WebView2Loader.dll"
    !endif
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR\Notices"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\Rble.Desktop"
SectionEnd
