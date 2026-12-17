; 网易叭哥说 · Rust 原生 WebView 版 NSIS 安装包
!include "MUI2.nsh"

Name "网易叭哥说 (Rust 原生版)"
OutFile "bageshuo-native-0.1.0-setup.exe"
InstallDir "$LOCALAPPDATA\BageshuoNative"
RequestExecutionLevel user

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "Install"
  SetOutPath "$INSTDIR"
  File "..\target\x86_64-pc-windows-gnu\release\bageshuo-native.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  ; 创建桌面快捷方式
  CreateShortcut "$DESKTOP\网易叭哥说.lnk" "$INSTDIR\bageshuo-native.exe"
  ; 开始菜单
  CreateDirectory "$SMPROGRAMS\网易叭哥说"
  CreateShortcut "$SMPROGRAMS\网易叭哥说\网易叭哥说.lnk" "$INSTDIR\bageshuo-native.exe"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\bageshuo-native.exe"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$DESKTOP\网易叭哥说.lnk"
  Delete "$SMPROGRAMS\网易叭哥说\网易叭哥说.lnk"
  RMDir "$SMPROGRAMS\网易叭哥说"
  RMDir "$INSTDIR"
SectionEnd
