; Per-user installer: no administrator rights, no system-wide changes. Build the folder first with build.py.
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{7E1D9A52-5C0B-4B57-9C55-0F3C6E6B1A47}
AppName=Chorastra
AppVersion={#AppVersion}
AppPublisher=Tralser
AppPublisherURL=https://github.com/Tralser/chorastra
DefaultDirName={autopf}\Chorastra
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesEnvironment=yes
CloseApplications=yes
CloseApplicationsFilter=*.exe
RestartApplications=no
LicenseFile=..\..\LICENSE
SetupIconFile=..\..\dist\Chorastra\chorastra.ico
UninstallDisplayIcon={app}\chorastra.ico
OutputDir=..\..\dist
OutputBaseFilename=Chorastra-{#AppVersion}-windows-x64
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
en.AddPath=Use the "chorastra" command in any terminal
es.AddPath=Usar el comando "chorastra" en cualquier terminal

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"
Name: "path"; Description: "{cm:AddPath}"

[InstallDelete]
Type: filesandordirs; Name: "{app}\runtime"
Type: files; Name: "{app}\bin\chorastra.cmd"

[Files]
Source: "..\..\dist\Chorastra\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[Icons]
Name: "{autoprograms}\Chorastra"; Filename: "{app}\chorastra-app.exe"; WorkingDir: "{app}"; IconFilename: "{app}\chorastra.ico"
Name: "{autodesktop}\Chorastra"; Filename: "{app}\chorastra-app.exe"; WorkingDir: "{app}"; IconFilename: "{app}\chorastra.ico"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}\bin"; Tasks: path; Check: PathMissing

[Run]
Filename: "{app}\chorastra-app.exe"; WorkingDir: "{app}"; Description: "{cm:LaunchProgram,Chorastra}"; Flags: nowait postinstall skipifsilent

[Code]
function PathMissing: Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    Path := '';
  Result := Pos(';' + Uppercase(ExpandConstant('{app}\bin')) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Path, Entry, UpperPath, UpperEntry: string;
  At: Integer;
begin
  if Step <> usPostUninstall then
    exit;
  Entry := ExpandConstant('{app}\bin');
  if RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
  begin
    UpperPath := Uppercase(Path);
    UpperEntry := Uppercase(Entry);
    At := Pos(';' + UpperEntry + ';', UpperPath + ';');
    if At > 0 then
    begin
      Delete(Path, At, Length(Entry) + 1);
      RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path);
    end
    else if UpperPath = UpperEntry then
    begin
      RegWriteExpandStringValue(HKCU, 'Environment', 'Path', '');
    end
    else if Pos(UpperEntry + ';', UpperPath) = 1 then
    begin
      Delete(Path, 1, Length(Entry) + 1);
      RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path);
    end;
  end;
end;
