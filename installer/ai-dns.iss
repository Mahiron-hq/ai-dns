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
UninstallFilesDir={app}\uninstall
ShowLanguageDialog=auto
LanguageDetectionMethod=uilanguage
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
en.SystemGroup=Integration with Windows:
en.AddToPath=Add the ai-dns command to PATH, to run it from any console
en.Autostart=Start AI-DNS in the system tray when I sign in to Windows
en.AutostartFailed=AI-DNS could not turn on starting with Windows (code %1). You can turn it on later in the AI-DNS settings.
en.CloseRunning=AI-DNS is running and will be closed for the update. If it is turning on or off right now, wait until it finishes, then continue.
en.NewerInstalled=AI-DNS %1 is installed, which is newer than %2. Setup stops so the newer version stays.
en.RollbackFailed=AI-DNS could not restore your network settings (code %1). The removal was stopped so the computer is not left with changed DNS. Close AI-DNS, wait a minute and try again, or run "ai-dns disable" in an administrator console.
en.RollingBack=Restoring the network settings changed by AI-DNS...
en.KeepData=Keep the settings and logs of AI-DNS? They are used again if AI-DNS is installed later.
en.PathFailed=AI-DNS could not add its folder to PATH. You can add it by hand to run "ai-dns" from a console.
ru.StartMenuIcon=Добавить AI-DNS в меню «Пуск»
ru.SystemGroup=Интеграция с Windows:
ru.AddToPath=Добавить команду ai-dns в PATH, чтобы запускать её из любой консоли
ru.Autostart=Запускать AI-DNS в трее при входе в Windows
ru.AutostartFailed=AI-DNS не смог включить запуск вместе с Windows (код %1). Его можно включить позже в настройках AI-DNS.
ru.CloseRunning=AI-DNS запущен и будет закрыт для обновления. Если он сейчас включается или выключается, дождитесь окончания и продолжите.
ru.NewerInstalled=Установлена версия AI-DNS %1, она новее %2. Установка остановлена, чтобы осталась более новая версия.
ru.RollbackFailed=AI-DNS не смог вернуть настройки сети (код %1). Удаление остановлено, чтобы на компьютере не остался изменённый DNS. Закройте AI-DNS, подождите минуту и повторите или выполните «ai-dns disable» в консоли администратора.
ru.RollingBack=Возвращаю настройки сети, изменённые AI-DNS...
ru.KeepData=Сохранить настройки и журналы AI-DNS? Они пригодятся, если установить AI-DNS снова.
ru.PathFailed=AI-DNS не смог добавить свою папку в PATH. Её можно добавить вручную, чтобы запускать «ai-dns» из консоли.

[Tasks]
Name: "startmenuicon"; Description: "{cm:StartMenuIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addtopath"; Description: "{cm:AddToPath}"; GroupDescription: "{cm:SystemGroup}"
Name: "autostart"; Description: "{cm:Autostart}"; GroupDescription: "{cm:SystemGroup}"; Flags: unchecked

[InstallDelete]
Type: filesandordirs; Name: "{autoprograms}\AI-DNS"
Type: files; Name: "{app}\unins000.exe"
Type: files; Name: "{app}\unins000.dat"
Type: files; Name: "{app}\Удалить AI-DNS.lnk"

[Files]
Source: "{#SourceDir}\AI-DNS.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\ai-dns-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\ai-dns-cli.exe"; DestDir: "{app}\bin"; DestName: "ai-dns.exe"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\AI-DNS"; Filename: "{app}\AI-DNS.exe"; Tasks: startmenuicon
Name: "{autodesktop}\AI-DNS"; Filename: "{app}\AI-DNS.exe"; Tasks: desktopicon
Name: "{app}\Uninstall AI-DNS"; Filename: "{uninstallexe}"

[Registry]
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\Mahiron-hq.AI-DNS"; Flags: dontcreatekey uninsdeletekey

[Run]
Filename: "{app}\AI-DNS.exe"; Parameters: "--tray"; Flags: nowait runhidden; Check: AppWasRunning and not WizardIsTaskSelected('autostart')
Filename: "{app}\AI-DNS.exe"; Description: "{cm:LaunchProgram,AI-DNS}"; Flags: postinstall nowait skipifsilent shellexec

[UninstallRun]
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""AI-DNS\Autostart"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "Task"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""AI-DNS\Cleanup"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "Cleanup"

[Code]
const
  EnvKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';

var
  WasRunning: Boolean;
  DeleteData: Boolean;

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
    SuppressibleMsgBox(CustomMessage('PathFailed'), mbError, MB_OK, IDOK);
end;

procedure RemoveFromPath(Dir: String);
var
  Path, Rest, Part, ResultPath: String;
  Semi: Integer;
  Found: Boolean;
begin
  Found := False;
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
    if Uppercase(Part) = Uppercase(Dir) then
      Found := True
    else if Part <> '' then
    begin
      if ResultPath <> '' then
        ResultPath := ResultPath + ';';
      ResultPath := ResultPath + Part;
    end;
  end;
  if Found then
    RegWriteExpandStringValue(HKLM, EnvKey, 'Path', ResultPath);
end;

procedure TurnOnAutostart;
var
  Code: Integer;
begin
  if not Exec(ExpandConstant('{app}\ai-dns-cli.exe'), 'autostart on', '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := -1;
  if Code <> 0 then
    SuppressibleMsgBox(FmtMessage(CustomMessage('AutostartFailed'), [IntToStr(Code)]), mbError, MB_OK, IDOK)
  else
    Exec(ExpandConstant('{app}\AI-DNS.exe'), '--tray', '', SW_HIDE, ewNoWait, Code);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('addtopath') then
      AddToPath(ExpandConstant('{app}\bin'))
    else
      RemoveFromPath(ExpandConstant('{app}\bin'));
    if WizardIsTaskSelected('autostart') then
      TurnOnAutostart;
  end;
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

function InstalledVersion: String;
var
  Key: String;
begin
  Key := 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F0E9C4B-2B7D-4F0A-9C51-3A8E7D1B4C20}_is1';
  if not RegQueryStringValue(HKLM, Key, 'DisplayVersion', Result) then
    Result := '';
end;

function InitializeSetup: Boolean;
var
  Installed: String;
  Old, New: Int64;
begin
  Result := True;
  Installed := InstalledVersion;
  if (Installed <> '') and StrToVersion(Installed, Old) and StrToVersion('{#Version}', New)
    and (ComparePackedVersion(Old, New) > 0) then
  begin
    SuppressibleMsgBox(FmtMessage(CustomMessage('NewerInstalled'), [Installed, '{#Version}']), mbError, MB_OK, IDOK);
    Result := False;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  WasRunning := IsAppRunning;
  if WasRunning then
    StopRunningCopies;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpReady) and IsAppRunning then
    Result := SuppressibleMsgBox(CustomMessage('CloseRunning'), mbConfirmation, MB_OKCANCEL, IDOK) = IDOK;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  DeleteData := False;
end;

procedure InitializeUninstallProgressForm;
begin
  if not UninstallSilent then
    DeleteData := MsgBox(CustomMessage('KeepData'), mbConfirmation, MB_YESNO) = IDNO;
end;

procedure RollBack;
var
  Cli: String;
  Code: Integer;
begin
  Cli := ExpandConstant('{app}\ai-dns-cli.exe');
  if not FileExists(Cli) then
    Exit;
  if not UninstallSilent then
    UninstallProgressForm.StatusLabel.Caption := CustomMessage('RollingBack');
  if not Exec(Cli, 'disable --non-interactive', '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := -1;
  if Code <> 0 then
  begin
    SuppressibleMsgBox(FmtMessage(CustomMessage('RollbackFailed'), [IntToStr(Code)]), mbError, MB_OK, IDOK);
    Abort;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    StopRunningCopies;
    RollBack;
  end;
  if CurUninstallStep = usPostUninstall then
  begin
    RemoveFromPath(ExpandConstant('{app}\bin'));
    if DeleteData then
    begin
      DelTree(ExpandConstant('{commonappdata}\AI-DNS'), True, True, True);
      DelTree(ExpandConstant('{userappdata}\AI-DNS'), True, True, True);
    end;
  end;
end;
