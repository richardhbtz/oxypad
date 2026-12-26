#ifndef Version
  #define Version "0.0.0"
#endif

[Setup]
AppId={{B0C7A1E2-6D0B-4B57-9A43-0F6E52C1D7A8}
AppName=Oxypad
AppVersion={#Version}
AppPublisher=richardhbtz
AppPublisherURL=https://github.com/richardhbtz/oxypad
DefaultDirName={localappdata}\Programs\Oxypad
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\oxypad-ui.exe
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=oxypad-{#Version}-setup
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
CloseApplications=yes

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\target\release\oxypad-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\oxypad.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\oxypad_apo.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\crates\ui\icons\LICENSE"; DestDir: "{app}"; DestName: "LICENSE-icons"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Oxypad"; Filename: "{app}\oxypad-ui.exe"
Name: "{autodesktop}\Oxypad"; Filename: "{app}\oxypad-ui.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Oxypad"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\oxypad-ui.exe"; Description: "{cm:LaunchProgram,Oxypad}"; Flags: nowait postinstall skipifsilent

[Code]
function InitializeUninstall(): Boolean;
var
  Code: Integer;
begin
  Result := True;
  if not RegKeyExists(HKLM64, 'SOFTWARE\Oxypad') then
    exit;
  if ShellExec('runas', ExpandConstant('{app}\oxypad-ui.exe'), '--uninstall-effect', '', SW_SHOWNORMAL, ewWaitUntilTerminated, Code) and (Code = 0) then
    exit;
  Result := SuppressibleMsgBox('Oxypad could not be removed from your microphone. Uninstall anyway?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES;
end;
