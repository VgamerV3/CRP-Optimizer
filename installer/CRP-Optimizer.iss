; CRP-Optimizer Inno Setup 6 Installer Script
; Copyright (c) 2026 Cartier RP / VgamerV3

#ifndef MyAppVersion
  #define MyAppVersion "1.0.18"
#endif

[Setup]
AppId={{B8F4E29A-7D31-4C8F-9A42-1E6C8B5D90A1}}
AppName=CRP-Optimizer
AppVersion={#MyAppVersion}
AppVerName=CRP-Optimizer {#MyAppVersion}
AppPublisher=Cartier RP
AppPublisherURL=https://web.cartier-rp.com/optimizer
AppSupportURL=https://github.com/VgamerV3/CRP-Optimizer
AppUpdatesURL=https://github.com/VgamerV3/CRP-Optimizer/releases/latest
DefaultDirName={autopf}\Cartier RP\CRP-Optimizer
DefaultGroupName=Cartier RP
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
SetupIconFile=..\assets\crp-optimizer.ico
WizardImageFile=..\assets\wizard-banner.bmp
WizardSmallImageFile=..\assets\wizard-small.bmp
UninstallDisplayIcon={app}\crp-optimizer.exe
UninstallDisplayName=CRP-Optimizer (Cartier RP)
WizardStyle=modern
CloseApplications=force
RestartApplications=yes
AppMutex=Global\CartierRP_Optimizer_Mutex
OutputDir=..\dist
OutputBaseFilename=CRP-Optimizer-Setup-windows-x64
Compression=lzma2/max
SolidCompression=yes
LicenseFile=INSTALLER_TERMS.txt

[Languages]
#ifdef HasRomanianIsl
Name: "romanian"; MessagesFile: "compiler:Languages\Romanian.isl"
#endif
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\target\x86_64-pc-windows-msvc\release\crp-optimizer.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "INSTALLER_TERMS.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\fonts\OFL-tektur.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\assets\fonts\OFL-onest.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{group}\CRP-Optimizer"; Filename: "{app}\crp-optimizer.exe"
Name: "{group}\{cm:UninstallProgram,CRP-Optimizer}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\CRP-Optimizer"; Filename: "{app}\crp-optimizer.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\crp-optimizer.exe"; Description: "{cm:LaunchProgram,CRP-Optimizer}"; Flags: nowait postinstall skipifsilent runascurrentuser
