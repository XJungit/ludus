; Inno Setup installer for Ludus (Rust + Slint native build)
#define MyAppName "Ludus"
#define MyAppVersion "0.7.5"
#define MyAppPublisher "Ludus"
#define MyAppExeName "Ludus.exe"
#define MyAppDir "..\target\release"

[Setup]
AppId={{7E6B0D2A-9D3F-4A3E-9C2B-8F4B6C1A7E50}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL=https://github.com/XJungit/ludus
AppSupportURL=https://github.com/XJungit/ludus/issues
AppUpdatesURL=https://github.com/XJungit/ludus/releases
DefaultDirName={autopf}\Ludus
DefaultGroupName={#MyAppName}
DisableDirPage=no
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\dist\installer
OutputBaseFilename=Ludus-Setup-{#MyAppVersion}
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
DisableWelcomePage=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
AppMutex=Local\Ludus.App
CloseApplications=yes
RestartApplications=no
VersionInfoVersion={#MyAppVersion}.0
VersionInfoDescription={#MyAppName} Setup
VersionInfoProductName={#MyAppName}
VersionInfoCompany={#MyAppPublisher}
VersionInfoCopyright=Copyright (C) 2026 XJungit and Ludus contributors
SetupLogging=yes
LicenseFile=..\LICENSE

[Languages]
Name: "chinesesimplified"; MessagesFile: "ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#MyAppDir}\Ludus.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MyAppDir}\ludus-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; DestName: "THIRD_PARTY_NOTICES.md"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"
Name: "{autoprograms}\{#MyAppName}\卸载 {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  DataDir: String;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    DataDir := ExpandConstant('{localappdata}\Ludus');
    if DirExists(DataDir) then
    begin
      if SuppressibleMsgBox('是否同时删除 Ludus 的应用数据？' + #13#10 + #13#10 +
        '将删除：' + DataDir + #13#10 +
        '（配置、Token、扫描缓存、日志、本地仓库副本和已下载的更新）' + #13#10 + #13#10 +
        '不会删除：你的游戏存档，以及已经推送到远端的 Git 仓库。' + #13#10 + '卸载程序也不会触碰 Ludus 仓库中的任何内容。' + #13#10 + #13#10 +
        '如果以后还要继续使用 Ludus，建议保留这些数据。',
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      begin
        DelTree(DataDir, True, True, True);
      end;
    end;
  end;
end;