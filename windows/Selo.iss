[Setup]
AppId=io.github.fariszr.selo
AppName=Selo
AppVersion={#SeloVersion}
AppPublisher=FarisZR
AppPublisherURL=https://getselo.app/
AppSupportURL=https://github.com/FarisZR/selo/issues
AppUpdatesURL=https://github.com/FarisZR/selo/releases/latest
VersionInfoVersion={#SeloVersion}.0
PrivilegesRequired=lowest
MinVersion=10.0.19041
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultDirName={localappdata}\Programs\Selo
DisableDirPage=yes
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\Selo.exe
SetupIconFile=app\Selo.ico
OutputDir=..\dist
OutputBaseFilename=selo-windows-x86_64-setup
Compression=lzma2/fast
SolidCompression=yes
WizardStyle=modern
CloseApplications=no
RestartApplications=no

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\Selo"; Filename: "{app}\Selo.exe"

[Registry]
Root: HKCU; Subkey: "Software\Selo"; ValueType: string; ValueName: "InstalledExe"; ValueData: "{app}\Selo.exe"; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Selo"; Flags: uninsdeletevalue

[UninstallDelete]
Type: files; Name: "{usersendto}\Selo.lnk"
Type: files; Name: "{localappdata}\Selo\Updates\selo-windows-x86_64-setup.exe"

[Run]
Filename: "{app}\Selo.exe"; Description: "Open Selo"; Flags: nowait postinstall skipifsilent
Filename: "{app}\Selo.exe"; Flags: nowait; Check: WindowUpdate
Filename: "{app}\Selo.exe"; Parameters: "--tray"; Flags: nowait; Check: TrayUpdate

[Code]
function TrayUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE}') = 'tray';
end;

function WindowUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE}') = 'window';
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  I: Integer;
begin
  { Allow Selo to finish recording its queue and release the engine. }
  if TrayUpdate or WindowUpdate then
    for I := 1 to 150 do begin
      if not CheckForMutexes('Selo.Desktop.Running') then break;
      Sleep(100);
    end;
  if CheckForMutexes('Selo.Desktop.Running') then
    Result := 'Choose Quit Selo in the system tray, then try again.';
end;

function InitializeUninstall: Boolean;
begin
  Result := not CheckForMutexes('Selo.Desktop.Running');
  if not Result then
    SuppressibleMsgBox('Choose Quit Selo in the system tray, then try again.', mbError, MB_OK, IDOK);
end;
