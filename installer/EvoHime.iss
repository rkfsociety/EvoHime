#define AppName "EvoHime"
#ifndef AppVersion
  #define AppVersion "0.0.000000"
#endif
#ifndef SourceDir
  #define SourceDir "installer-source"
#endif
#ifndef UpdateRepository
  #define UpdateRepository "https://github.com/rkfsociety/EvoHime.git"
#endif
#ifndef UpdateBranch
  #define UpdateBranch "main"
#endif

[Setup]
AppId={{B4EA9A84-7F33-4D1A-9C74-1C1B6D8A8A4B}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=EvoHime
DefaultDirName={localappdata}\Programs\EvoHime
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=installer-output
OutputBaseFilename=EvoHime-Setup
Compression=lzma2
SolidCompression=yes
PrivilegesRequired=lowest
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\updater\resources\evohime-agent.ico
SetupIconFile=..\desktop\evohime-electron\resources\evohime-agent.ico
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
CloseApplicationsFilter=EvoHime.exe,EvoHimeUpdater.exe,evohime-updater.exe,evohime-*.exe

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "cleanup-runtime.ps1"; Flags: dontcopy
Source: "cleanup-runtime.ps1"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autodesktop}\EvoHime"; Filename: "{app}\updater\EvoHimeUpdater.exe"; Parameters: "--evohime-updater --install-dir ""{app}"""; WorkingDir: "{app}"; IconFilename: "{app}\updater\resources\evohime-agent.ico"
Name: "{group}\EvoHime"; Filename: "{app}\updater\EvoHimeUpdater.exe"; Parameters: "--evohime-updater --install-dir ""{app}"""; WorkingDir: "{app}"; IconFilename: "{app}\updater\resources\evohime-agent.ico"

[Run]
Filename: "{app}\updater\EvoHimeUpdater.exe"; Parameters: "--evohime-updater --install-dir ""{app}"""; Description: "Запустить установку EvoHime"; Flags: nowait postinstall skipifsilent

[Code]
function CleanupRuntime(Mode: String; RemoveData: Boolean; ScriptPath: String): String;
var
  Args: String;
  ResultCode: Integer;
  LogPath: String;
begin
  Result := '';
  LogPath := ExpandConstant('{tmp}\cleanup-runtime.log');
  Args := '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' +
    ScriptPath + '" -InstallDirectory "' + ExpandConstant('{app}') +
    '" -Mode ' + Mode + ' -LogPath "' + LogPath + '"';
  if RemoveData then
    Args := Args + ' -RemoveUserData';
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    Args, '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    Result := 'EvoHime cleanup could not start.'
  else if ResultCode <> 0 then
    Result := 'EvoHime cleanup could not finish safely.';
  if Result <> '' then
  begin
    Result := Result + #13#10 + 'Close EvoHime, or restart Windows and retry. Details: ' + LogPath;
    Log(Result);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  ExtractTemporaryFile('cleanup-runtime.ps1');
  Result := CleanupRuntime('Repair', False, ExpandConstant('{tmp}\cleanup-runtime.ps1'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  RemoveData: Boolean;
  ErrorText: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    RemoveData := False;
    if not UninstallSilent then
      RemoveData := MsgBox('Remove LOCAL EvoHime user data as well? This permanently removes chats, settings, memory and API keys in the standard EvoHime data directory. Select No to preserve them.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES;
    ErrorText := CleanupRuntime('Uninstall', RemoveData, ExpandConstant('{app}\cleanup-runtime.ps1'));
    if ErrorText <> '' then
      RaiseException(ErrorText);
  end;
end;

procedure WriteUpdateConfig();
var
  Directory: String;
  Lines: TArrayOfString;
begin
  Directory := ExpandConstant('{localappdata}\EvoHime');
  if not ForceDirectories(Directory) then
    exit;
  SetArrayLength(Lines, 9);
  Lines[0] := '{';
  Lines[1] := '  "version": 2,';
  Lines[2] := '  "enabled": true,';
  Lines[3] := '  "repositoryUrl": "{#UpdateRepository}",';
  Lines[4] := '  "branch": "{#UpdateBranch}",';
  Lines[5] := '  "launchPolicy": "installer",';
  Lines[6] := '  "checkIntervalMinutes": 5,';
  Lines[7] := '  "moduleManifest": "evohime.components.json"';
  Lines[8] := '}';
  SaveStringsToUTF8FileWithoutBOM(Directory + '\update.json', Lines, False);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    WriteUpdateConfig();
end;
