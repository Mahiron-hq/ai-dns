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
DefaultGroupName=AI-DNS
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

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\AI-DNS.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\ai-dns-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\AI-DNS"; Filename: "{app}\AI-DNS.exe"
Name: "{group}\{cm:UninstallProgram,AI-DNS}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\AI-DNS"; Filename: "{app}\AI-DNS.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\AI-DNS.exe"; Description: "{cm:LaunchProgram,AI-DNS}"; Flags: postinstall nowait skipifsilent shellexec

[UninstallRun]
Filename: "{app}\ai-dns-cli.exe"; Parameters: "disable --non-interactive"; Flags: runhidden waituntilterminated; RunOnceId: "Disable"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""AI-DNS\Autostart"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "Task"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""AI-DNS\Cleanup"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "Cleanup"

[Code]
procedure StopRunningCopies;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM AI-DNS.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningCopies;
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usAppMutexCheck then
    StopRunningCopies;
end;
