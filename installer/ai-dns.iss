#ifndef Version
  #error Pass /DVersion=x.y.z
#endif
#ifndef Arch
  #error Pass /DArch=x64 or /DArch=arm64
#endif
#ifndef SourceDir
  #error Pass /DSourceDir=<folder with AI-DNS.exe>
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

[Setup]
AppId={{6F0E9C4B-2B7D-4F0A-9C51-3A8E7D1B4C20}
AppName=AI-DNS
AppVersion={#Version}
AppVerName=AI-DNS {#Version}
AppPublisher=Lev Burmistrov (Mahiron-hq)
AppPublisherURL=https://github.com/Mahiron-hq/ai-dns
AppSupportURL=https://github.com/Mahiron-hq/ai-dns/issues
AppUpdatesURL=https://github.com/Mahiron-hq/ai-dns/releases
AppCopyright=Copyright (c) 2026 Lev Burmistrov (Mahiron-hq)
VersionInfoVersion={#Version}
VersionInfoProductName=AI-DNS
VersionInfoCompany=Lev Burmistrov (Mahiron-hq)
DefaultDirName={autopf}\AI-DNS
DisableDirPage=no
DisableProgramGroupPage=yes
PrivilegesRequired=admin
LicenseFile={#SourceDir}\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename=ai-dns-{#Version}-windows-{#Arch}-setup
SetupIconFile=..\crates\app\assets\icon.ico
UninstallDisplayIcon={app}\AI-DNS.exe
UninstallDisplayName=AI-DNS
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
MinVersion=10.0.17763
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible and not arm64
ArchitecturesInstallIn64BitMode=x64compatible
#endif
CloseApplications=yes
ChangesEnvironment=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[CustomMessages]
en.StartMenuIcon=Add AI-DNS to the Start menu
en.UninstallLink=Uninstall AI-DNS
en.RollbackFailed=AI-DNS could not restore your network settings (code %1). The removal was stopped so the computer is not left with changed DNS. Close AI-DNS, wait a minute and try again, or run "ai-dns disable" in an administrator console.
en.DeleteData=Also delete the settings and logs of AI-DNS?
en.PathFailed=AI-DNS could not add its folder to PATH. You can add it by hand to run "ai-dns" from a console.
ru.StartMenuIcon=Добавить AI-DNS в меню «Пуск»
ru.UninstallLink=Удалить AI-DNS
ru.RollbackFailed=AI-DNS не смог вернуть настройки сети (код %1). Удаление остановлено, чтобы на компьютере не остался изменённый DNS. Закройте AI-DNS, подождите минуту и повторите или выполните «ai-dns disable» в консоли администратора.
ru.DeleteData=Удалить также настройки и журналы AI-DNS?
ru.PathFailed=AI-DNS не смог добавить свою папку в PATH. Её можно добавить вручную, чтобы запускать «ai-dns» из консоли.

[Tasks]
Name: "startmenuicon"; Description: "{cm:StartMenuIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
Type: filesandordirs; Name: "{autoprograms}\AI-DNS"

[Files]
Source: "{#SourceDir}\AI-DNS.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\ai-dns-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\ai-dns-cli.exe"; DestDir: "{app}\bin"; DestName: "ai-dns.exe"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\AI-DNS"; Filename: "{app}\AI-DNS.exe"; Tasks: startmenuicon
Name: "{app}\{cm:UninstallLink}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\AI-DNS"; Filename: "{app}\AI-DNS.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\Mahiron-hq.AI-DNS"; Flags: dontcreatekey uninsdeletekey

[Run]
Filename: "{app}\AI-DNS.exe"; Parameters: "--tray"; Flags: nowait runhidden; Check: AppWasRunning
Filename: "{app}\AI-DNS.exe"; Description: "{cm:LaunchProgram,AI-DNS}"; Flags: postinstall nowait skipifsilent shellexec

[UninstallRun]
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""AI-DNS\Autostart"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "Task"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""AI-DNS\Cleanup"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "Cleanup"

[Code]
const
  EnvKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';

var
  WasRunning: Boolean;

procedure AddToPath(Dir: String);
var
  Path: String;
begin
  if not RegQueryStringValue(HKLM, EnvKey, 'Path', Path) then
    Path := '';
  if Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') > 0 then
    Exit;
  if (Path <> '') and (Copy(Path, Length(Path), 1) <> ';') then
    Path := Path + ';';
  if not RegWriteExpandStringValue(HKLM, EnvKey, 'Path', Path + Dir) then
    MsgBox(CustomMessage('PathFailed'), mbError, MB_OK);
end;

procedure RemoveFromPath(Dir: String);
var
  Path, Rest, Part, ResultPath: String;
  Semi: Integer;
begin
  if not RegQueryStringValue(HKLM, EnvKey, 'Path', Path) then
    Exit;
  ResultPath := '';
  Rest := Path;
  while Rest <> '' do
  begin
    Semi := Pos(';', Rest);
    if Semi = 0 then
    begin
      Part := Rest;
      Rest := '';
    end
    else
    begin
      Part := Copy(Rest, 1, Semi - 1);
      Rest := Copy(Rest, Semi + 1, Length(Rest));
    end;
    if (Part <> '') and (Uppercase(Part) <> Uppercase(Dir)) then
    begin
      if ResultPath <> '' then
        ResultPath := ResultPath + ';';
      ResultPath := ResultPath + Part;
    end;
  end;
  RegWriteExpandStringValue(HKLM, EnvKey, 'Path', ResultPath);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    AddToPath(ExpandConstant('{app}\bin'));
end;

procedure StopRunningCopies;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM AI-DNS.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function IsAppRunning: Boolean;
var
  Code: Integer;
begin
  Result := Exec(ExpandConstant('{sys}\cmd.exe'), '/C tasklist /FI "IMAGENAME eq AI-DNS.exe" /NH | find /I "AI-DNS.exe"', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
end;

function AppWasRunning: Boolean;
begin
  Result := WasRunning;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  WasRunning := IsAppRunning;
  StopRunningCopies;
  Result := '';
end;

function InitializeUninstall: Boolean;
var
  Cli: String;
  Code: Integer;
begin
  Result := True;
  StopRunningCopies;
  Cli := ExpandConstant('{app}\ai-dns-cli.exe');
  if not FileExists(Cli) then
    Exit;
  if not Exec(Cli, 'disable --non-interactive', '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := -1;
  if Code <> 0 then
  begin
    SuppressibleMsgBox(FmtMessage(CustomMessage('RollbackFailed'), [IntToStr(Code)]), mbError, MB_OK, IDOK);
    Result := False;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RemoveFromPath(ExpandConstant('{app}\bin'));
    if SuppressibleMsgBox(CustomMessage('DeleteData'), mbConfirmation, MB_YESNO, IDYES) = IDYES then
    begin
      DelTree(ExpandConstant('{commonappdata}\AI-DNS'), True, True, True);
      DelTree(ExpandConstant('{userappdata}\AI-DNS'), True, True, True);
    end;
  end;
end;
