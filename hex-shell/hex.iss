; Per-user Windows installer for Hex (网易叭哥说 kernel build).
; 可选择安装目录；默认 %APPDATA%\hex。
; Installs the same managed layout the updater (src/updater/windows.rs) expects:
;
;   <install dir>\versions\<version>\hex.exe  (default %APPDATA%\hex)
;   <install dir>\versions\<version>\hex.com  (console entry point)
;   <install dir>\bin\hex.com  (on the user's PATH)
;   <install dir>\current-version
;   <install dir>\install.json  (the direct-install receipt)
;   <install dir>\THIRD_PARTY_NOTICES.md
;   Start Menu\Programs\Hex.lnk + Desktop\Hex.lnk  (description "Hex managed install")
;
; Uninstaller lives outside versions\ because self-updates prune old version dirs.
; Settings, logs, history stay on uninstall.
;
; Compile with ISCC (Inno Setup 6):
;   ISCC.exe /DAppVersion=<ver> /DExecutable=<hex.exe> /DConsole=<hex.com>
;            /DNotices=<THIRD_PARTY_NOTICES.md> /DIcon=<hex.ico> /DOutputDir=<dir> hex.iss

#ifndef AppVersion
  #error Pass /DAppVersion=<version>
#endif
#ifndef Executable
  #error Pass /DExecutable=<path to hex.exe>
#endif
#ifndef Console
  #error Pass /DConsole=<hex.com>
#endif
#ifndef Notices
  #error Pass /DNotices=<THIRD_PARTY_NOTICES.md>
#endif
#ifndef Icon
  #error Pass /DIcon=<hex.ico>
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#define AllowedArchitectures "x64os"

[Setup]
; Keep this AppId forever: it names the Apps & Features entry that
; src/windows_updater.rs keeps current after self-updates.
AppId={{6ED48C92-5177-41F4-B8D6-37B7B02CFDF4}
AppName=Hex
AppVersion={#AppVersion}
AppVerName=Hex {#AppVersion}
AppPublisher=Hex NetEase
AppPublisherURL=https://github.com/mzh8308/bage
AppSupportURL=https://github.com/mzh8308/bage/issues
AppUpdatesURL=https://github.com/mzh8308/bage/releases
PrivilegesRequired=lowest
ArchitecturesAllowed={#AllowedArchitectures}
ArchitecturesInstallIn64BitMode={#AllowedArchitectures}
DefaultDirName={userappdata}\hex
DisableDirPage=no
UsePreviousAppDir=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
DisableWelcomePage=yes
UninstallFilesDir={app}\uninstall
UninstallDisplayName=Hex
UninstallDisplayIcon={app}\uninstall\hex.ico
SetupIconFile={#Icon}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename=HexSetup-{#AppVersion}-windows-x64
CloseApplications=yes
RestartApplications=no
; Adding or removing bin on PATH reaches new terminals without signing out.
ChangesEnvironment=yes
MinVersion=10.0

[Files]
Source: "{#Executable}"; DestDir: "{app}\versions\{#AppVersion}"; DestName: "hex.exe"; Flags: ignoreversion
Source: "{#Console}"; DestDir: "{app}\versions\{#AppVersion}"; DestName: "hex.com"; Flags: ignoreversion
Source: "{#Console}"; DestDir: "{app}\bin"; DestName: "hex.com"; Flags: ignoreversion
Source: "{#Notices}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Icon}"; DestDir: "{app}\uninstall"; DestName: "hex.ico"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Hex"; Filename: "{app}\versions\{#AppVersion}\hex.exe"; Parameters: "app"; WorkingDir: "{%USERPROFILE|{app}}"; Comment: "Hex managed install"
Name: "{userdesktop}\Hex"; Filename: "{app}\versions\{#AppVersion}\hex.exe"; Parameters: "app"; WorkingDir: "{%USERPROFILE|{app}}"; Comment: "Hex managed install"

[Run]
Filename: "{app}\versions\{#AppVersion}\hex.exe"; Parameters: "app"; Description: "Open Hex"; Flags: postinstall nowait skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\versions"
Type: filesandordirs; Name: "{app}\updates"
Type: filesandordirs; Name: "{app}\bin"
Type: files; Name: "{app}\current-version"
Type: files; Name: "{app}\current-version.partial"
Type: files; Name: "{app}\install.json"

[Code]
function InitializeSetup(): Boolean;
begin
  Result := True;
  { Installs this version whatever is installed now: versions are never
    compared, and the self-updater follows the channel's current release. }
end;

procedure StopManagedHex();
var
  ResultCode: Integer;
  Versions, Bin: String;
begin
  Versions := ExpandConstant('{app}\versions\');
  StringChangeEx(Versions, '''', '''''', True);
  Bin := ExpandConstant('{app}\bin\');
  StringChangeEx(Bin, '''', '''''', True);
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -WindowStyle Hidden -Command "Get-Process hex -ErrorAction SilentlyContinue | ' +
    'Where-Object { $_.Path -and ($_.Path.StartsWith(''' + Versions + ''', [StringComparison]::OrdinalIgnoreCase) -or ' +
    '$_.Path.StartsWith(''' + Bin + ''', [StringComparison]::OrdinalIgnoreCase)) } | ' +
    'Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 500"',
    '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

{ An earlier version left running would hold the instance lock. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopManagedHex();
  Result := '';
end;

function MoveFileExW(lpExistingFileName, lpNewFileName: String; dwFlags: DWORD): BOOL;
  external 'MoveFileExW@kernel32.dll stdcall';
function CreateFileW(
  lpFileName: String;
  dwDesiredAccess, dwShareMode: DWORD;
  lpSecurityAttributes: Longint;
  dwCreationDisposition, dwFlagsAndAttributes: DWORD;
  hTemplateFile: THandle): THandle;
  external 'CreateFileW@kernel32.dll stdcall';
function FlushFileBuffers(hFile: THandle): BOOL;
  external 'FlushFileBuffers@kernel32.dll stdcall';
function CloseHandle(hObject: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

const
  HEX_MOVEFILE_REPLACE_EXISTING = $1;
  HEX_MOVEFILE_WRITE_THROUGH = $8;
  HEX_GENERIC_WRITE = $40000000;
  HEX_FILE_SHARE_READ = $1;
  HEX_FILE_SHARE_WRITE = $2;
  HEX_OPEN_EXISTING = 3;
  HEX_FILE_ATTRIBUTE_NORMAL = $80;
  HEX_INVALID_HANDLE_VALUE = -1;

{ Flushes a newly extracted binary so the first launch does not stall waiting
  for Windows to flush dirty file-cache pages before image mapping. }
procedure FlushBinary(Path: String);
var
  Handle: THandle;
begin
  Handle := CreateFileW(Path, HEX_GENERIC_WRITE, HEX_FILE_SHARE_READ or HEX_FILE_SHARE_WRITE,
    0, HEX_OPEN_EXISTING, HEX_FILE_ATTRIBUTE_NORMAL, 0);
  if Handle <> HEX_INVALID_HANDLE_VALUE then
  begin
    try
      FlushFileBuffers(Handle);
    finally
      CloseHandle(Handle);
    end;
  end;
end;

{ Replaces Path with Partial atomically (never deleting Path before replacing). }
procedure ReplaceAtomically(Partial, Path: String);
begin
  if not MoveFileExW(Partial, Path, HEX_MOVEFILE_REPLACE_EXISTING or HEX_MOVEFILE_WRITE_THROUGH) then
  begin
    DeleteFile(Partial);
    RaiseException('Could not replace ' + Path);
  end;
end;

{ Replaces Path with Contents through a .partial file. }
procedure WriteAtomically(Path, Contents: String);
var
  Partial: String;
begin
  Partial := Path + '.partial';
  DeleteFile(Partial);
  if not SaveStringToFile(Partial, Contents, False) then
    RaiseException('Could not write ' + Partial);
  ReplaceAtomically(Partial, Path);
end;

{ The same as UTF-8 without a byte order mark: SaveStringToFile writes the
  ANSI code page, which turns a non-ASCII profile path in install.json into
  bytes Hex can't read, so the install stopped updating itself (#1352). }
procedure WriteUtf8Atomically(Path, Contents: String);
var
  Partial: String;
  Lines: TArrayOfString;
begin
  Partial := Path + '.partial';
  DeleteFile(Partial);
  SetArrayLength(Lines, 1);
  Lines[0] := Contents;
  if not SaveStringsToUTF8FileWithoutBOM(Partial, Lines, False) then
    RaiseException('Could not write ' + Partial);
  ReplaceAtomically(Partial, Path);
end;

{ Path's entries compared case-insensitively, ignoring a trailing backslash. }
function NormalPath(Path: String): String;
begin
  Result := ';' + AnsiLowercase(Path) + ';';
  StringChangeEx(Result, '\;', ';', True);
end;

function PathHas(Path, Folder: String): Boolean;
begin
  Result := Pos(';' + AnsiLowercase(Folder) + ';', NormalPath(Path)) > 0;
end;

{ Puts bin, where hex.com lives, on the user's PATH, so a terminal runs `hex`
  as the console program that waits for hex.exe. }
procedure AddBinToPath();
var
  Path, Bin: String;
begin
  Bin := ExpandConstant('{app}\bin');
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    Path := '';
  if PathHas(Path, Bin) then
    exit;
  if (Path <> '') and (Copy(Path, Length(Path), 1) <> ';') then
    Path := Path + ';';
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path + Bin);
end;

procedure RemoveBinFromPath();
var
  Path, Bin, Entry, Kept: String;
  At: Integer;
begin
  Bin := ExpandConstant('{app}\bin');
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    exit;
  if not PathHas(Path, Bin) then
    exit;
  { Rebuilt without the entry; the comparison form loses the original case. }
  Path := Path + ';';
  Kept := '';
  while Path <> '' do
  begin
    At := Pos(';', Path);
    Entry := Copy(Path, 1, At - 1);
    Delete(Path, 1, At);
    if (Entry <> '') and not PathHas(Entry, Bin) then
    begin
      if Kept <> '' then
        Kept := Kept + ';';
      Kept := Kept + Entry;
    end;
  end;
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Kept);
end;

{ Launch at login names a version's hex.exe, as src/windows/login_item.rs
  writes it. Point an enabled one at this version, as the app's updater does,
  so signing in doesn't start the version this replaced. A value outside the
  managed versions folder is the user's and stays; a disabled one stays off. }
procedure FollowLaunchAtLogin();
var
  Command: String;
begin
  if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Hex', Command) and
     (Pos(LowerCase(ExpandConstant('{app}\versions\')), LowerCase(Command)) > 0) then
    RegWriteStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Hex',
      '"' + ExpandConstant('{app}\versions\{#AppVersion}\hex.exe') + '" app --hidden');
end;

{ Point current-version at this version only once its files are in place,
  then mark the install as direct so the app updates itself
  (docs/plans/release-service.md). }
procedure CurStepChanged(CurStep: TSetupStep);
var
  Root: String;
begin
  if CurStep = ssPostInstall then
  begin
    FlushBinary(ExpandConstant('{app}\versions\{#AppVersion}\hex.exe'));
    FlushBinary(ExpandConstant('{app}\versions\{#AppVersion}\hex.com'));
    FlushBinary(ExpandConstant('{app}\bin\hex.com'));
    WriteAtomically(ExpandConstant('{app}\current-version'), '{#AppVersion}' + #10);
    Root := ExpandConstant('{app}');
    StringChangeEx(Root, '\', '\\', True);
    WriteUtf8Atomically(ExpandConstant('{app}\install.json'),
      '{"app":"hex","artifact":"desktop","channel":"stable","method":"direct","root":"' + Root + '"}');
    FollowLaunchAtLogin();
    AddBinToPath();
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    { Self-updates run from newer version directories this uninstaller did
      not create, so stop any Hex running from the managed layout. }
    StopManagedHex();
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Hex', Command) and
       (Pos(LowerCase(ExpandConstant('{app}\versions\')), LowerCase(Command)) > 0) then
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Hex');
    RemoveBinFromPath();
  end;
end;
