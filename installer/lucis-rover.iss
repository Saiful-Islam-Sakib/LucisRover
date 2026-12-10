; Inno Setup script for Lucis Rover. Build it with scripts\package.ps1, which stages the files
; and passes /DAppVersion and /DStage.
;
; Layout (per user, no administrator rights needed):
;   {app}\LucisRover.exe          launcher: starts the current version, falls back if it fails
;   {app}\app\<version>\         the app itself; updates add folders side by side
;   {app}\tools\rclone.exe       bundled for cloud drives
;   {app}\versions.json          which version starts

#ifndef AppVersion
  #error Pass /DAppVersion=x.y.z (scripts\package.ps1 does)
#endif
#ifndef Stage
  #define Stage "..\dist\stage"
#endif

[Setup]
AppId={{6F1C2B9E-3D4A-4C8E-9B7F-2A5D8E1C4B60}
AppName=Lucis Rover File Manager
AppVersion={#AppVersion}
AppVerName=Lucis Rover File Manager {#AppVersion}
AppPublisher=Lucis Rover
DefaultDirName={autopf}\LucisRover
DefaultGroupName=Lucis Rover File Manager
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=..\dist
OutputBaseFilename=LucisRover-{#AppVersion}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\LucisRover.exe
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked
Name: "winfsp"; Description: "WinFsp: mount cloud drives as drive letters"; GroupDescription: "Optional components (installed with winget; you can add them later in Settings › Components):"; Flags: unchecked
Name: "everything"; Description: "Everything: instant whole-PC search results"; GroupDescription: "Optional components (installed with winget; you can add them later in Settings › Components):"; Flags: unchecked
Name: "git"; Description: "Git: status badges in repositories"; GroupDescription: "Optional components (installed with winget; you can add them later in Settings › Components):"; Flags: unchecked
Name: "wsl"; Description: "Windows Subsystem for Linux: Linux folders and ext4 drives"; GroupDescription: "Optional components (installed with winget; you can add them later in Settings › Components):"; Flags: unchecked

Name: "longpaths"; Description: "Allow paths longer than 260 characters in every app (Windows setting; asks for administrator rights)"; GroupDescription: "Windows settings:"; Check: LongPathsOff

[Files]
Source: "{#Stage}\LucisRover.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\app\*"; DestDir: "{app}\app\{#AppVersion}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Stage}\tools\*"; DestDir: "{app}\tools"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist

[Icons]
Name: "{group}\Lucis Rover File Manager"; Filename: "{app}\LucisRover.exe"
Name: "{autodesktop}\Lucis Rover File Manager"; Filename: "{app}\LucisRover.exe"; Tasks: desktopicon

[Run]
Filename: "{localappdata}\Microsoft\WindowsApps\winget.exe"; Parameters: "install -e --id WinFsp.WinFsp --silent --accept-package-agreements --accept-source-agreements --disable-interactivity"; StatusMsg: "Installing WinFsp…"; Tasks: winfsp; Flags: runhidden waituntilterminated skipifdoesntexist
Filename: "{localappdata}\Microsoft\WindowsApps\winget.exe"; Parameters: "install -e --id voidtools.Everything --silent --accept-package-agreements --accept-source-agreements --disable-interactivity"; StatusMsg: "Installing Everything…"; Tasks: everything; Flags: runhidden waituntilterminated skipifdoesntexist
Filename: "{localappdata}\Microsoft\WindowsApps\winget.exe"; Parameters: "install -e --id Git.Git --silent --accept-package-agreements --accept-source-agreements --disable-interactivity"; StatusMsg: "Installing Git…"; Tasks: git; Flags: runhidden waituntilterminated skipifdoesntexist
Filename: "{sys}\wsl.exe"; Parameters: "--install --no-distribution"; StatusMsg: "Installing Windows Subsystem for Linux…"; Tasks: wsl; Verb: "runas"; Flags: shellexec waituntilterminated skipifdoesntexist
Filename: "{sys}\reg.exe"; Parameters: "add HKLM\SYSTEM\CurrentControlSet\Control\FileSystem /v LongPathsEnabled /t REG_DWORD /d 1 /f"; StatusMsg: "Allowing long paths…"; Tasks: longpaths; Verb: "runas"; Flags: shellexec runhidden waituntilterminated
Filename: "{app}\LucisRover.exe"; Description: "Open Lucis Rover File Manager"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\app"
Type: filesandordirs; Name: "{app}\tools"
Type: filesandordirs; Name: "{app}\downloads"
Type: files; Name: "{app}\versions.json"
Type: files; Name: "{app}\launcher.log"

[Code]
// Only offer the long-path switch when it isn't already on.
function LongPathsOff: Boolean;
var
  Value: Cardinal;
begin
  Result := not (RegQueryDWordValue(HKLM, 'SYSTEM\CurrentControlSet\Control\FileSystem', 'LongPathsEnabled', Value) and (Value = 1));
end;

// Points the launcher at the version just installed (and forgets it ever failing), keeping
// older versions that updates installed so they can still be rolled back to.
procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if CurStep = ssPostInstall then
  begin
    if not Exec(ExpandConstant('{app}\LucisRover.exe'),
      '--select-installed-version "{#AppVersion}"', '', SW_HIDE,
      ewWaitUntilTerminated, ResultCode) then
      RaiseException('Could not start the launcher to select this app version: ' +
        SysErrorMessage(ResultCode));
    if ResultCode <> 0 then
      RaiseException('Could not select this app version. Existing versions.json and ' +
        'recovery data were not reset. Repair the app version metadata before retrying.');
  end;
end;
