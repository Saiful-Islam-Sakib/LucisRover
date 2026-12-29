; Inno Setup script for Lucis Rover. Build it with scripts\package.ps1, which stages the files
; and passes /DAppVersion and /DStage.
;
; Layout (per user, no administrator rights needed):
;   {app}\LucisRover.exe          launcher: starts the current version, falls back if it fails
;   {app}\app\<version>\         the app itself; updates add folders side by side
;   {app}\tools\rclone.exe       optional, verified rclone payload for cloud drives
;   {app}\tools\rclone-LICENSE.txt
;   {app}\versions.json          which version starts

#ifndef AppVersion
  #error Pass /DAppVersion=x.y.z (scripts\package.ps1 does)
#endif
#ifndef Stage
  #define Stage "..\dist\stage"
#endif

[Setup]
AppId={{6F1C2B9E-3D4A-4C8E-9B7F-2A5D8E1C4B60}
AppName=Lucis Rover
AppVersion={#AppVersion}
AppVerName=Lucis Rover {#AppVersion}
AppPublisher=Saiful Islam Sakib
AppPublisherURL=https://github.com/Saiful-Islam-Sakib/LucisRover
AppSupportURL=https://github.com/Saiful-Islam-Sakib/LucisRover/issues
AppUpdatesURL=https://github.com/Saiful-Islam-Sakib/LucisRover/releases
LicenseFile={#Stage}\app\LICENSE
DefaultDirName={autopf}\LucisRover
DefaultGroupName=Lucis Rover
DisableProgramGroupPage=yes
; Earlier versions used the longer name; their group gives way to the new one.
UsePreviousGroup=no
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
SetupIconFile=..\assets\brand\lucis-rover.ico
UninstallDisplayIcon={app}\LucisRover.exe
; Replaced by ConfirmExistingDir, which stays quiet for files an earlier uninstall left behind.
DirExistsWarning=no
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked
Name: "everything"; Description: "Everything: instant whole-PC search"; GroupDescription: "Optional components (selected items may download software; some installers request UAC; this setup will not restart Windows):"; Flags: unchecked
Name: "git"; Description: "Git: repository status badges"; GroupDescription: "Optional components (selected items may download software; some installers request UAC; this setup will not restart Windows):"; Flags: unchecked
Name: "cloud"; Description: "Cloud drives: rclone and WinFsp"; GroupDescription: "Optional components (selected items may download software; some installers request UAC; this setup will not restart Windows):"; Flags: unchecked

Name: "longpaths"; Description: "Enable long paths for compatible apps (Windows setting; asks for administrator rights)"; GroupDescription: "Windows settings:"; Flags: unchecked; Check: LongPathsOff

[Files]
Source: "{#Stage}\LucisRover.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\app\*"; DestDir: "{app}\app\{#AppVersion}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Stage}\tools\rclone.exe"; DestDir: "{app}\tools"; Tasks: cloud; Check: ShouldInstallBundledRclone; Flags: ignoreversion onlyifdoesntexist uninsneveruninstall
Source: "{#Stage}\tools\rclone-LICENSE.txt"; DestDir: "{app}\tools"; Tasks: cloud; Check: ShouldInstallRcloneNotice; Flags: onlyifdoesntexist uninsneveruninstall

[Icons]
Name: "{group}\Lucis Rover"; Filename: "{app}\LucisRover.exe"
Name: "{autodesktop}\Lucis Rover"; Filename: "{app}\LucisRover.exe"; Tasks: desktopicon

[Run]
Filename: "{sys}\reg.exe"; Parameters: "add HKLM\SYSTEM\CurrentControlSet\Control\FileSystem /v LongPathsEnabled /t REG_DWORD /d 1 /f"; StatusMsg: "Allowing long paths…"; Tasks: longpaths; Verb: "runas"; Flags: shellexec runhidden waituntilterminated
Filename: "{app}\LucisRover.exe"; Description: "Open Lucis Rover"; Flags: nowait postinstall skipifsilent

[InstallDelete]
; Shortcuts from versions named "Lucis Rover File Manager".
Type: files; Name: "{autoprograms}\Lucis Rover File Manager.lnk"
Type: files; Name: "{autoprograms}\Lucis Rover File Manager\Lucis Rover File Manager.lnk"
Type: dirifempty; Name: "{autoprograms}\Lucis Rover File Manager"
Type: files; Name: "{autodesktop}\Lucis Rover File Manager.lnk"

[UninstallDelete]
Type: files; Name: "{app}\versions.json"
Type: files; Name: "{app}\versions.json.recovery.json"
; Left by versions before the shared logs folder (%LOCALAPPDATA%\LucisRover\logs)
Type: files; Name: "{app}\launcher.log"
Type: files; Name: "{app}\optional-installs.ini"
Type: files; Name: "{app}\trust.json"
Type: files; Name: "{app}\update-artifacts.json"
; Versions added by in-app updates, their start markers and the settings snapshots they keep
; for rolling back to them. Live settings in %APPDATA%\LucisRover are never touched.
Type: filesandordirs; Name: "{app}\app"

[Code]
// Only offer the long-path switch when it isn't already on.
function LongPathsOff: Boolean;
var
  Value: Cardinal;
begin
  Result := RegQueryDWordValue(HKLM, 'SYSTEM\CurrentControlSet\Control\FileSystem',
    'LongPathsEnabled', Value) and (Value <> 1);
end;

type
  TOptionalComponentState = (csUnknown, csMissing, csInstalled, csFailed);

var
  OptionalChoicesInitialized: Boolean;
  PreviousEverythingState: TOptionalComponentState;
  PreviousGitState: TOptionalComponentState;
  PreviousRcloneState: TOptionalComponentState;
  PreviousWinFspState: TOptionalComponentState;
  OptionalDiagnostics: String;
  RclonePayloadDecisionMade: Boolean;
  RclonePayloadDecision: Boolean;

const
  EverythingTaskCaption = 'Everything: instant whole-PC search';
  GitTaskCaption = 'Git: repository status badges';
  CloudTaskCaption = 'Cloud drives: rclone and WinFsp';
  // Which WinGet packages this setup installed, so uninstall can offer to remove only those.
  InstalledBySetupSection = 'Installed by setup';
  NL = #13#10;

function PreviousInstallDir: String;
var
  Value: String;
  UninstallKey: String;
begin
  Result := '';
  UninstallKey := 'Software\Microsoft\Windows\CurrentVersion\Uninstall\' +
    '{6F1C2B9E-3D4A-4C8E-9B7F-2A5D8E1C4B60}_is1';
  if RegQueryStringValue(HKCU, UninstallKey, 'InstallLocation', Value) and
    (Value <> '') then
    Result := Value
  else if RegQueryStringValue(HKLM, UninstallKey, 'InstallLocation', Value) then
    Result := Value;
end;

function DetectRclone: TOptionalComponentState;
var
  OverridePath, LocalData, PreviousDir, PackagesDir, PackagePath, VersionPath: String;
  PackageRec, VersionRec: TFindRec;
  Found: Boolean;
begin
  OverridePath := GetEnv('LUCIS_ROVER_RCLONE');
  if OverridePath <> '' then begin
    if FileExists(OverridePath) then
      Result := csInstalled
    else
      Result := csFailed;
    Exit;
  end;
  if FileExists(ExpandConstant('{app}\tools\rclone.exe')) then begin
    Result := csInstalled;
    Exit;
  end;
  PreviousDir := PreviousInstallDir;
  if (PreviousDir <> '') and FileExists(AddBackslash(PreviousDir) + 'tools\rclone.exe') then begin
    Result := csInstalled;
    Exit;
  end;
  if (GetEnv('PATH') <> '') and (FileSearch('rclone.exe', GetEnv('PATH')) <> '') then begin
    Result := csInstalled;
    Exit;
  end;
  LocalData := ExpandConstant('{localappdata}');
  if FileExists(AddBackslash(LocalData) + 'Microsoft\WinGet\Links\rclone.exe') or
    FileExists(AddBackslash(GetEnv('USERPROFILE')) + 'scoop\shims\rclone.exe') or
    FileExists('C:\ProgramData\chocolatey\bin\rclone.exe') or
    FileExists(AddBackslash(ExpandConstant('{autopf}')) + 'rclone\rclone.exe') then begin
    Result := csInstalled;
    Exit;
  end;

  PackagesDir := AddBackslash(LocalData) + 'Microsoft\WinGet\Packages';
  Found := False;
  if FindFirst(AddBackslash(PackagesDir) + '*', PackageRec) then begin
    try
      repeat
        if ((PackageRec.Attributes and $10) <> 0) and
          (CompareText(Copy(PackageRec.Name, 1, 13), 'Rclone.Rclone') = 0) then begin
          PackagePath := AddBackslash(PackagesDir) + PackageRec.Name;
          if FileExists(AddBackslash(PackagePath) + 'rclone.exe') then
            Found := True
          else if FindFirst(AddBackslash(PackagePath) + '*', VersionRec) then begin
            try
              repeat
                if ((VersionRec.Attributes and $10) <> 0) and
                  (VersionRec.Name <> '.') and (VersionRec.Name <> '..') then begin
                  VersionPath := AddBackslash(PackagePath) + VersionRec.Name;
                  if FileExists(AddBackslash(VersionPath) + 'rclone.exe') then
                    Found := True;
                end;
              until Found or not FindNext(VersionRec);
            finally
              FindClose(VersionRec);
            end;
          end;
        end;
      until Found or not FindNext(PackageRec);
    finally
      FindClose(PackageRec);
    end;
  end;
  if Found then
    Result := csInstalled
  else
    Result := csMissing;
end;

function DetectWinFsp: TOptionalComponentState;
var
  InstallDir: String;
begin
  if RegQueryStringValue(HKLM, 'SOFTWARE\WOW6432Node\WinFsp', 'InstallDir', InstallDir) then begin
    if FileExists(AddBackslash(InstallDir) + 'bin\winfsp-x64.dll') then
      Result := csInstalled
    else
      Result := csFailed;
    Exit;
  end;
  if FileExists(AddBackslash(ExpandConstant('{autopf32}')) +
    'WinFsp\bin\winfsp-x64.dll') or
    FileExists(AddBackslash(ExpandConstant('{autopf}')) +
    'WinFsp\bin\winfsp-x64.dll') then
    Result := csInstalled
  else
    Result := csMissing;
end;

function DetectRegisteredComponent(const UninstallKey, Executable: String):
  TOptionalComponentState;
var
  RootKey: Integer;
  ViewIndex: Integer;
  InstallDir: String;
  KeyPath, RegistryPath: String;
  RootIndex: Integer;
begin
  Result := csMissing;
  for RootIndex := 0 to 1 do begin
    if RootIndex = 0 then
      RootKey := HKCU
    else
      RootKey := HKLM;
    for ViewIndex := 0 to 1 do begin
      if ViewIndex = 0 then
        RegistryPath := 'Software\Microsoft\Windows\CurrentVersion\Uninstall\'
      else
        RegistryPath := 'Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\';
      KeyPath := RegistryPath + UninstallKey;
      if RegKeyExists(RootKey, KeyPath) then begin
        if RegQueryStringValue(RootKey, KeyPath, 'InstallLocation', InstallDir) and
          (InstallDir <> '') and FileExists(AddBackslash(InstallDir) + Executable) then
          Result := csInstalled
        else
          Result := csFailed;
        Exit;
      end;
    end;
  end;
end;

function DetectEverything: TOptionalComponentState;
var
  LocalData: String;
begin
  LocalData := ExpandConstant('{localappdata}');
  if FileExists('C:\Program Files\Everything\Everything.exe') or
    FileExists('C:\Program Files (x86)\Everything\Everything.exe') or
    FileExists(AddBackslash(LocalData) + 'Programs\Everything\Everything.exe') then begin
    Result := csInstalled
    Exit;
  end;
  Result := DetectRegisteredComponent('Everything_is1', 'Everything.exe');
end;

function DetectGit: TOptionalComponentState;
var
  LocalData: String;
begin
  LocalData := ExpandConstant('{localappdata}');
  if ((GetEnv('PATH') <> '') and (FileSearch('git.exe', GetEnv('PATH')) <> '')) or
    FileExists(AddBackslash(ExpandConstant('{autopf}')) + 'Git\cmd\git.exe') or
    FileExists(AddBackslash(ExpandConstant('{autopf32}')) + 'Git\cmd\git.exe') or
    FileExists(AddBackslash(LocalData) + 'Programs\Git\cmd\git.exe') then begin
    Result := csInstalled
    Exit;
  end;
  Result := DetectRegisteredComponent('Git_is1', 'cmd\git.exe');
end;

function DetectComponent(const ComponentName: String): TOptionalComponentState;
begin
  if ComponentName = 'Everything' then
    Result := DetectEverything
  else if ComponentName = 'Git' then
    Result := DetectGit
  else if ComponentName = 'rclone' then
    Result := DetectRclone
  else if ComponentName = 'WinFsp' then
    Result := DetectWinFsp
  else
    Result := csUnknown;
end;

function ComponentStateText(const State: TOptionalComponentState): String;
begin
  case State of
    csUnknown: Result := 'Detection has not completed; setup will not install it.';
    csMissing: Result := 'Not detected.';
    csInstalled: Result := 'Already detected; setup will leave it unchanged.';
    csFailed: Result := 'Could not verify an existing install; setup will not replace it.';
  end;
end;

// Short enough to keep the Cloud row's caption and checkbox in view on the tasks page.
function ShortStateText(const State: TOptionalComponentState): String;
begin
  case State of
    csUnknown: Result := 'not checked';
    csMissing: Result := 'missing';
    csInstalled: Result := 'detected';
    csFailed: Result := 'unverified';
  end;
end;

function FindTaskIndex(const Caption: String): Integer;
var
  I: Integer;
begin
  Result := -1;
  for I := 0 to WizardForm.TasksList.Items.Count - 1 do
    if WizardForm.TasksList.ItemCaption[I] = Caption then begin
      Result := I;
      Exit;
    end;
end;

function TaskEnabledByCaption(const Caption: String): Boolean;
var
  I: Integer;
begin
  I := FindTaskIndex(Caption);
  Result := (I >= 0) and WizardForm.TasksList.ItemEnabled[I];
end;

procedure UpdateTask(const Caption: String; const State: TOptionalComponentState;
  const FirstVisit, WasUnavailable: Boolean);
var
  I: Integer;
begin
  I := FindTaskIndex(Caption);
  if I < 0 then begin
    Log('Optional component task was not found: ' + Caption);
    Exit;
  end;
  WizardForm.TasksList.ItemSubItem[I] := ComponentStateText(State);
  case State of
    csInstalled, csUnknown, csFailed:
      begin
        WizardForm.TasksList.Checked[I] := False;
        WizardForm.TasksList.ItemEnabled[I] := False;
      end;
    csMissing:
      begin
        WizardForm.TasksList.ItemEnabled[I] := True;
        if FirstVisit or WasUnavailable then
          WizardForm.TasksList.Checked[I] := True;
      end;
  end;
end;

procedure UpdateCloudTask(const FirstVisit, WasUnavailable: Boolean);
var
  I: Integer;
  CanInstall, WasChecked: Boolean;
  StatusText: String;
begin
  I := FindTaskIndex(CloudTaskCaption);
  if I < 0 then begin
    Log('Optional component task was not found: ' + CloudTaskCaption);
    Exit;
  end;
  WasChecked := WizardForm.TasksList.Checked[I];
  CanInstall := (PreviousRcloneState = csMissing) or (PreviousWinFspState = csMissing);
  WizardForm.TasksList.ItemEnabled[I] := CanInstall;
  if FirstVisit or WasUnavailable then
    WizardForm.TasksList.Checked[I] := CanInstall
  else if not CanInstall then
    WizardForm.TasksList.Checked[I] := False
  else
    WizardForm.TasksList.Checked[I] := WasChecked;

  StatusText := 'rclone ' + ShortStateText(PreviousRcloneState) +
    ', WinFsp ' + ShortStateText(PreviousWinFspState);
  if CanInstall then
    StatusText := StatusText + '; installs only what is missing';
  WizardForm.TasksList.ItemSubItem[I] := StatusText;
end;

procedure RefreshOptionalTasks(const FirstVisit: Boolean);
var
  WasEverythingUnavailable, WasGitUnavailable, WasCloudUnavailable: Boolean;
begin
  WasEverythingUnavailable := OptionalChoicesInitialized and
    not TaskEnabledByCaption(EverythingTaskCaption);
  WasGitUnavailable := OptionalChoicesInitialized and
    not TaskEnabledByCaption(GitTaskCaption);
  WasCloudUnavailable := OptionalChoicesInitialized and
    not TaskEnabledByCaption(CloudTaskCaption);

  PreviousEverythingState := DetectComponent('Everything');
  PreviousGitState := DetectComponent('Git');
  PreviousRcloneState := DetectComponent('rclone');
  PreviousWinFspState := DetectComponent('WinFsp');
  UpdateTask(EverythingTaskCaption, PreviousEverythingState,
    FirstVisit, WasEverythingUnavailable);
  UpdateTask(GitTaskCaption, PreviousGitState, FirstVisit, WasGitUnavailable);
  UpdateCloudTask(FirstVisit, WasCloudUnavailable);
  OptionalChoicesInitialized := True;
end;

function ShouldInstallBundledRclone: Boolean;
begin
  if not RclonePayloadDecisionMade then begin
    RclonePayloadDecisionMade := True;
    RclonePayloadDecision := not WizardSilent and
      WizardIsTaskSelected('cloud') and (DetectRclone = csMissing);
  end;
  Result := RclonePayloadDecision;
end;

function ShouldInstallRcloneNotice: Boolean;
begin
  Result := not WizardSilent and WizardIsTaskSelected('cloud') and
    RclonePayloadDecisionMade and RclonePayloadDecision and
    FileExists(ExpandConstant('{app}\tools\rclone.exe'));
end;

function FindWinget: String;
var
  Candidate: String;
begin
  Candidate := AddBackslash(ExpandConstant('{localappdata}')) +
    'Microsoft\WindowsApps\winget.exe';
  if FileExists(Candidate) then
    Result := Candidate
  else
    Result := '';
end;

procedure AddOptionalDiagnostic(const Message: String);
begin
  Log('Optional component: ' + Message);
  if OptionalDiagnostics <> '' then
    OptionalDiagnostics := OptionalDiagnostics + #13#10;
  OptionalDiagnostics := OptionalDiagnostics + '- ' + Message;
end;

// WinGet's own descriptions (`winget error <code>`) of the failures seen without a connection.
function WingetFailureText(const Code: Integer): String;
begin
  Result := Format('Windows Package Manager returned exit code 0x%.8x', [Code]);
  // WinGet: 0x8A15000F source data missing, 0x8A150045 source open failed, 0x8A150008 download
  // failed. 0x80072EE0-0x80072F8F: WinINet errors such as name not resolved or no connection.
  if (Code = -1978335217) or (Code = -1978335163) or (Code = -1978335224) or
    ((Code >= -2147012896) and (Code <= -2147012721)) then
    Result := Result + ' (it could not reach its package source or download the installer; ' +
      'check the internet connection)';
  Result := Result + '.';
end;

function OptionalRecordPath: String;
begin
  Result := ExpandConstant('{app}\optional-installs.ini');
end;

procedure InstallFromWinget(const ComponentName, PackageId: String);
var
  State: TOptionalComponentState;
  WingetPath: String;
  ResultCode: Integer;
begin
  State := DetectComponent(ComponentName);
  if State = csInstalled then begin
    Log(ComponentName + ' is already present; setup did not run an installer.');
    Exit;
  end;
  if State <> csMissing then begin
    AddOptionalDiagnostic(ComponentName + ': ' + ComponentStateText(State));
    Exit;
  end;

  WingetPath := FindWinget;
  if WingetPath = '' then begin
    AddOptionalDiagnostic(ComponentName +
      ': Windows Package Manager was not found. The component was not installed.');
    Exit;
  end;
  Log('Starting the selected package installation: ' + PackageId);
  if not Exec(WingetPath, 'install --exact --id ' + PackageId + ' --source winget',
    '', SW_SHOWNORMAL, ewWaitUntilTerminated, ResultCode) then begin
    AddOptionalDiagnostic(ComponentName + ': Windows Package Manager could not start (' +
      SysErrorMessage(ResultCode) + '). No automatic retry was made.');
    Exit;
  end;

  State := DetectComponent(ComponentName);
  if ResultCode <> 0 then
    AddOptionalDiagnostic(ComponentName + ': ' + WingetFailureText(ResultCode) +
      ' Presence after the attempt: ' +
      ComponentStateText(State) + ' No automatic retry was made.')
  else if State <> csInstalled then
    AddOptionalDiagnostic(ComponentName +
      ': Windows Package Manager returned success, but the component could not be confirmed. No automatic retry was made.')
  else begin
    Log(ComponentName + ' installation was re-detected successfully.');
    if not SetIniString(InstalledBySetupSection, ComponentName, PackageId, OptionalRecordPath) then
      Log('Could not record that setup installed ' + ComponentName + '.');
  end;
end;

procedure InstallSelectedComponents;
begin
  OptionalDiagnostics := '';
  if WizardSilent then begin
    Log('Silent setup does not install optional software without visible user choices.');
    Exit;
  end;
  if WizardIsTaskSelected('everything') then
    InstallFromWinget('Everything', 'voidtools.Everything');
  if WizardIsTaskSelected('git') then
    InstallFromWinget('Git', 'Git.Git');
  if WizardIsTaskSelected('cloud') then begin
    if DetectRclone <> csInstalled then
      AddOptionalDiagnostic('rclone: ' + ComponentStateText(DetectRclone));
    InstallFromWinget('WinFsp', 'WinFsp.WinFsp');
    if (DetectRclone <> csInstalled) or (DetectWinFsp <> csInstalled) then
      AddOptionalDiagnostic('Cloud drive support is partial. Review the component status in Settings; restart Windows manually if WinFsp requests it.');
  end;
  if OptionalDiagnostics <> '' then
    MsgBox('Lucis Rover was installed, but some optional components were not confirmed. Setup did not retry them.' +
      Chr(13) + Chr(10) + Chr(13) + Chr(10) + OptionalDiagnostics +
      Chr(13) + Chr(10) + Chr(13) + Chr(10) +
      'You can review component status and try again later in Settings.',
      mbInformation, MB_OK);
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpSelectTasks) and not WizardSilent then
    RefreshOptionalTasks(not OptionalChoicesInitialized);
end;

// Files an earlier install or uninstall of Lucis Rover leaves in its folder.
function UsedByLucisRover(const Dir: String): Boolean;
begin
  Result := FileExists(AddBackslash(Dir) + 'trust.json') or
    FileExists(AddBackslash(Dir) + 'update-artifacts.json') or
    FileExists(AddBackslash(Dir) + 'versions.json') or
    FileExists(AddBackslash(Dir) + 'tools\rclone.exe') or
    FileExists(AddBackslash(Dir) + 'LucisRover.exe') or
    FileExists(AddBackslash(Dir) + 'optional-installs.ini');
end;

// Inno's "Folder exists" warning, except for a folder Lucis Rover already used.
function ConfirmExistingDir(const Dir: String): Boolean;
begin
  Result := True;
  if DirExists(Dir) and not UsedByLucisRover(Dir) then
    Result := MsgBox('The folder:' + #13#10#13#10 + Dir + #13#10#13#10 +
      'already exists. Would you like to install to that folder anyway?',
      mbConfirmation, MB_YESNO) = IDYES;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  WasEverythingSelected, WasGitSelected, WasCloudSelected: Boolean;
begin
  Result := True;
  if (CurPageID = wpSelectDir) and not WizardSilent then begin
    Result := ConfirmExistingDir(WizardDirValue);
    Exit;
  end;
  if (CurPageID = wpSelectTasks) and not WizardSilent then begin
    WasEverythingSelected := WizardIsTaskSelected('everything');
    WasGitSelected := WizardIsTaskSelected('git');
    WasCloudSelected := WizardIsTaskSelected('cloud');
    RefreshOptionalTasks(False);
    if WasEverythingSelected and not WizardIsTaskSelected('everything') then
      MsgBox('Everything was detected or could not be verified while setup was open. Setup will leave it unchanged.',
        mbInformation, MB_OK);
    if WasGitSelected and not WizardIsTaskSelected('git') then
      MsgBox('Git was detected or could not be verified while setup was open. Setup will leave it unchanged.',
        mbInformation, MB_OK);
    if WasCloudSelected and not WizardIsTaskSelected('cloud') then
      MsgBox('Cloud prerequisites changed or could not be verified while setup was open. Setup will not replace them.',
        mbInformation, MB_OK);
  end;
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
    InstallSelectedComponents;
  end;
end;

// Uninstall asks about each optional package that came with Lucis Rover: the bundled rclone
// (kept by default for a reinstall, see uninsneveruninstall) and the WinGet packages this setup
// installed. Packages that were already on the PC are never offered. A silent uninstall keeps them.
function AskToRemove(const Question: String; const DefaultYes: Boolean): Boolean;
var
  Flags: Integer;
begin
  Flags := MB_YESNO;
  if not DefaultYes then
    Flags := Flags or MB_DEFBUTTON2;
  Result := MsgBox(Question, mbConfirmation, Flags) = IDYES;
end;

procedure AddUninstallNote(var Notes: String; const Message: String);
begin
  Log('Optional package removal: ' + Message);
  Notes := Notes + NL + '- ' + Message;
end;

procedure RemoveBundledRclone(var Notes: String);
var
  Tools: String;
begin
  Tools := ExpandConstant('{app}\tools');
  if not FileExists(Tools + '\rclone.exe') then
    Exit;
  if not AskToRemove('Setup placed its own copy of rclone, used for cloud drives, in:' + NL +
    Tools + NL + NL + 'Remove it too? Keep it if you plan to reinstall Lucis Rover.', True) then begin
    Log('The bundled rclone was kept.');
    Exit;
  end;
  if not DeleteFile(Tools + '\rclone.exe') then begin
    AddUninstallNote(Notes, 'rclone: ' + Tools + '\rclone.exe could not be deleted; a cloud ' +
      'drive may still be using it. Delete the folder after unmounting it.');
    Exit;
  end;
  DeleteFile(Tools + '\rclone-LICENSE.txt');
  RemoveDir(Tools);
  Log('The bundled rclone was removed.');
end;

procedure RemoveWingetPackage(const ComponentName: String; var Notes: String);
var
  PackageId, WingetPath: String;
  ResultCode: Integer;
begin
  PackageId := GetIniString(InstalledBySetupSection, ComponentName, '', OptionalRecordPath);
  if PackageId = '' then
    Exit;
  if DetectComponent(ComponentName) <> csInstalled then begin
    Log(ComponentName + ' was installed by setup but is no longer present.');
    Exit;
  end;
  if not AskToRemove(ComponentName + ' was installed together with Lucis Rover.' + NL + NL +
    'Remove ' + ComponentName + ' too? Keep it if you use it with other programs.', False) then begin
    Log(ComponentName + ' was kept.');
    Exit;
  end;
  WingetPath := FindWinget;
  if WingetPath = '' then begin
    AddUninstallNote(Notes, ComponentName + ': Windows Package Manager was not found. Remove it ' +
      'from Settings > Apps.');
    Exit;
  end;
  if not Exec(WingetPath, 'uninstall --exact --id ' + PackageId + ' --source winget',
    '', SW_SHOWNORMAL, ewWaitUntilTerminated, ResultCode) then
    AddUninstallNote(Notes, ComponentName + ': Windows Package Manager could not start (' +
      SysErrorMessage(ResultCode) + ').')
  else if ResultCode <> 0 then
    AddUninstallNote(Notes, ComponentName + ': ' + WingetFailureText(ResultCode) +
      ' Remove it from Settings > Apps.')
  else
    Log(ComponentName + ' was removed.');
end;

// Cloud drives can keep running after the app closes (Settings: keep connected). Stop them
// before files go; uploads get a minute, then anything unsent stays in the cache.
procedure StopCloudDrives(var Notes: String);
var
  ResultCode: Integer;
begin
  if not FileExists(ExpandConstant('{app}\LucisRover.exe')) then
    Exit;
  if not Exec(ExpandConstant('{app}\LucisRover.exe'), '--disconnect-cloud-drives', '',
    SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    AddUninstallNote(Notes, 'Cloud drives: could not stop drives left running (' +
      SysErrorMessage(ResultCode) + '). Restart Windows to end them.')
  else if ResultCode <> 0 then
    AddUninstallNote(Notes, 'Cloud drives: some drives left running could not be stopped. ' +
      'Restart Windows to end them.');
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Notes: String;
begin
  if CurUninstallStep <> usUninstall then
    Exit;
  Notes := '';
  StopCloudDrives(Notes);
  if UninstallSilent then begin
    Log('Silent uninstall keeps the optional packages.');
    if Notes <> '' then
      Log(Notes);
    Exit;
  end;
  RemoveBundledRclone(Notes);
  RemoveWingetPackage('Everything', Notes);
  RemoveWingetPackage('Git', Notes);
  RemoveWingetPackage('WinFsp', Notes);
  if Notes <> '' then
    MsgBox('Lucis Rover was removed, but some optional packages were not:' + NL + Notes,
      mbInformation, MB_OK);
end;
