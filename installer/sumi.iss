; Sumi 的 Windows 安装包脚本（Inno Setup 6）。
; 由 scripts/package-installer.ps1 调用：SourceDir / AppVersion / Chinese 语言开关通过 /D 传入。
; 手动编译：iscc /DSourceDir="D:\AI\AudioPlayer\target\release" installer\sumi.iss

#define AppName "Sumi"
#define AppPublisher "Sumi contributors"
#define AppExeName "Sumi.exe"
#define RepoRoot ".."
#define SourceBinary "sumi-desktop-gpui.exe"

#ifndef SourceDir
  #define SourceDir "..\target\release"
#endif

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

#ifndef AppVersionQuad
  #define AppVersionQuad "0.1.0.0"
#endif

[Setup]
; AppId 固定不变：升级安装据此识别旧版本，改动会导致新旧版本并存。
AppId={{B7E4C2A1-8D3F-4A6E-9C15-2F7B0D8E4A93}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
AllowNoIcons=yes
PrivilegesRequired=lowest
MinVersion=10.0.17763
OutputDir={#RepoRoot}\output\installer
OutputBaseFilename=Sumi-{#AppVersion}-x64-setup
SetupIconFile={#RepoRoot}\apps\desktop-gpui\assets\tray\sumi-app.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
LicenseFile={#RepoRoot}\LICENSE
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; 播放器常驻托盘，升级时必须先关掉占用文件的进程。
CloseApplications=yes
RestartApplications=no
UsePreviousAppDir=yes
ArchitecturesAllowed=x64compatible
VersionInfoVersion={#AppVersionQuad}
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersionQuad}
VersionInfoDescription={#AppName} Setup
VersionInfoCompany={#AppPublisher}
VersionInfoCopyright=Copyright (C) 2026 Sumi contributors. AGPL-3.0
SetupLogging=yes

[Languages]
; 中文语言文件随仓库携带（installer/languages），不依赖目标机器上的 Inno Setup 语言包。
Name: "chinesesimplified"; MessagesFile: "languages\ChineseSimplified.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\{#SourceBinary}"; DestDir: "{app}"; DestName: "{#AppExeName}"; Flags: ignoreversion
Source: "{#RepoRoot}\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "{#RepoRoot}\apps\desktop-gpui\assets\licenses\*.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#RepoRoot}\apps\desktop-gpui\assets\README.md"; DestDir: "{app}\licenses"; DestName: "Asset-provenance.md"; Flags: ignoreversion
Source: "{#RepoRoot}\crates\sumi-application\SIGNATURE-LICENSE-MIT.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent
; 应用内更新以 /SILENT /RELAUNCH=1 运行安装包，装完后重新打开 Sumi。
Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Flags: nowait; Check: IsUpdateRelaunch

[Code]
function IsChineseLanguage: Boolean;
begin
  Result := ActiveLanguage = 'chinesesimplified';
end;

function IsUpdateRelaunch: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:RELAUNCH|0}') = '1');
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  DataDir: String;
  Prompt: String;
begin
  if CurUninstallStep <> usPostUninstall then
    Exit;

  DataDir := ExpandConstant('{localappdata}\Sumi');
  if not DirExists(DataDir) then
    Exit;

  // 静默卸载没有交互界面，一律保留用户数据。
  if UninstallSilent then
    Exit;

  if IsChineseLanguage then
    Prompt := '是否同时删除配置、缓存与曲库索引？' + #13#10 + DataDir + #13#10 + #13#10 +
              '选择「是」会删除上述目录，不会删除你自己的音乐文件。' + #13#10 +
              '选择「否」会保留它们，以后重新安装可继续使用。'
  else
    Prompt := 'Delete settings, cache and library index as well?' + #13#10 + DataDir + #13#10 + #13#10 +
              'Yes removes the directory above. Your own music files are never touched.' + #13#10 +
              'No keeps it for a later reinstall.';

  if MsgBox(Prompt, mbConfirmation, MB_YESNO) = IDYES then
    DelTree(DataDir, True, True, True);
end;
