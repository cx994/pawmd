#ifndef AppVersion
  #define AppVersion "0.2.12"
#endif
#ifndef AppSource
  #define AppSource "..\..\target\dist"
#endif

[Setup]
AppId={{8B3D7C41-6F2E-4A93-91D5-7E4C2F8A0D19}
AppName=PawMD
AppVersion={#AppVersion}
AppPublisher=PawMD
AppPublisherURL=https://github.com/s1dashu/quiet-md
; quiet.md before 0.2.1 (the app was PawMD.md): an earlier install keeps its folder (UsePreviousAppDir).
DefaultDirName={localappdata}\Programs\PawMD
DisableDirPage=no
DisableProgramGroupPage=yes
DisableWelcomePage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=..\..\dist\windows
OutputBaseFilename=pawmd-{#AppVersion}-windows-x64-setup
SetupIconFile=..\..\assets\branding\app-icon.ico
UninstallDisplayIcon={app}\pawmd.exe
WizardStyle=modern light
WizardSmallImageFile=wizard-logo.bmp
WizardSmallImageBackColor=$FFFFFF
WizardImageStretch=no
WizardSizePercent=105,105
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
ChangesAssociations=yes
; The quiet command on the user's PATH (task addtopath): running programs hear of it.
ChangesEnvironment=yes
SetupLogging=yes
#ifdef Signed
SignTool=pawmd
SignedUninstaller=yes
SignedUninstallerDir={#AppSource}
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
SelectDirLabel3=Choose an install folder. Your notes are stored separately.
SelectTasksLabel2=Make PawMD easier to reach.
FinishedLabel=PawMD is ready. A quiet place for your notes.

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
Name: "addtopath"; Description: "Add the paw command to PATH (for the terminal and AI agents)"

[Files]
Source: "{#AppSource}\pawmd.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#AppSource}\paw.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#AppSource}\vcruntime140.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"
Source: "..\..\THIRD_PARTY.md"; DestDir: "{app}"

; The shortcuts were named PawMD.md before 0.2.1.
[InstallDelete]
Type: files; Name: "{userprograms}\PawMD.md.lnk"
Type: files; Name: "{userdesktop}\PawMD.md.lnk"

[Icons]
Name: "{userprograms}\PawMD"; Filename: "{app}\pawmd.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\PawMD"; Filename: "{app}\pawmd.exe"; WorkingDir: "{app}"; Tasks: desktopicon

; "Open with" for Markdown files and folders (not the default app): they are edited in place.
[Registry]
Root: HKA; Subkey: "Software\Classes\PawMD.Markdown"; ValueType: string; ValueName: ""; ValueData: "Markdown"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\PawMD.Markdown\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\pawmd.exe,0"
Root: HKA; Subkey: "Software\Classes\PawMD.Markdown\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\pawmd.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: string; ValueName: "PawMD.Markdown"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: string; ValueName: "PawMD.Markdown"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\Applications\pawmd.exe\SupportedTypes"; ValueType: string; ValueName: ".md"; ValueData: ""; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\pawmd.exe\SupportedTypes"; ValueType: string; ValueName: ".markdown"; ValueData: ""
; Folders: "Open with PawMD" in the Explorer's context menu, listed under 本机文件.
Root: HKA; Subkey: "Software\Classes\Directory\shell\PawMD"; ValueType: string; ValueName: ""; ValueData: "Open with PawMD"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Directory\shell\PawMD"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\pawmd.exe,0"
Root: HKA; Subkey: "Software\Classes\Directory\shell\PawMD\command"; ValueType: string; ValueName: ""; ValueData: """{app}\pawmd.exe"" ""%1"""
; pawmd:// links (`paw open`): they only navigate, see crates/core/src/app_url.rs.
Root: HKA; Subkey: "Software\Classes\pawmd"; ValueType: string; ValueName: ""; ValueData: "URL:PawMD link"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\pawmd"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\pawmd\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\pawmd.exe,0"
Root: HKA; Subkey: "Software\Classes\pawmd\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\pawmd.exe"" ""%1"""

[Run]
Filename: "{app}\pawmd.exe"; Description: "Launch PawMD"; Flags: nowait postinstall skipifsilent
; The in-app updater installs silently with /UPDATE=1 and expects the app back afterwards.
Filename: "{app}\pawmd.exe"; Flags: nowait; Check: IsUpdate

[Code]
function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

// The install folder on the current user's PATH (HKCU\Environment), once however
// often it is installed; taken off again on uninstall, or when the task is unticked.
const EnvKey = 'Environment';

function PathPos(Paths, Dir: String): Integer;
begin
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Paths) + ';');
end;

procedure AddToPath(Dir: String);
var Paths: String;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Paths) then Paths := '';
  if PathPos(Paths, Dir) > 0 then exit;
  if (Paths <> '') and (Paths[Length(Paths)] <> ';') then Paths := Paths + ';';
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Paths + Dir);
end;

procedure RemoveFromPath(Dir: String);
var Paths: String; At: Integer;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Paths) then exit;
  At := PathPos(Paths, Dir);
  if At = 0 then exit;
  Paths := ';' + Paths + ';';
  Delete(Paths, At, Length(Dir) + 1);
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Copy(Paths, 2, Length(Paths) - 2));
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    if WizardIsTaskSelected('addtopath') then AddToPath(ExpandConstant('{app}')) else RemoveFromPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then RemoveFromPath(ExpandConstant('{app}'));
end;

procedure InitializeWizard;
begin
  WizardForm.Caption := 'PawMD';
end;
