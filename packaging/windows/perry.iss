; Windows installer for perry (Inno Setup 6).
;
; Build after `cargo build --release`, from the repository root:
;   iscc /DAppVersion=1.1.0 packaging\windows\perry.iss
; The installer is written to dist\.
;
; It installs for the current user only (no administrator prompt) into
; %LOCALAPPDATA%\Programs\perry, with a Start menu entry and an uninstaller.
; Start at login and the youtubemusic:// link handler are perry's own options
; (Options menu / settings window), which perry applies itself; uninstalling
; removes both, but only where they point at this perry. Settings and browser
; data (%APPDATA%\perry, %LOCALAPPDATA%\perry) are kept.

#ifndef AppVersion
  #error Pass the version: iscc /DAppVersion=x.y.z packaging\windows\perry.iss
#endif

[Setup]
; Identifies the app for upgrades and uninstall; never change it.
AppId={{992878F7-3A84-4596-B818-E2BB11147D0D}
AppName=perry
AppVersion={#AppVersion}
AppVerName=perry {#AppVersion}
AppPublisher=Brandon Graeber
AppPublisherURL=https://github.com/BrandonG2001/perry-desktop
AppSupportURL=https://github.com/BrandonG2001/perry-desktop/issues
DefaultDirName={localappdata}\Programs\perry
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=perry-{#AppVersion}-setup-windows-x86_64
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\perry.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; Close a running perry before replacing it.
CloseApplications=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\target\release\perry.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\perry"; Filename: "{app}\perry.exe"
Name: "{userdesktop}\perry"; Filename: "{app}\perry.exe"; Tasks: desktopicon

[UninstallDelete]
; perry's own yt-dlp and ffmpeg (fetched by perry; see src/tools.rs).
Type: filesandordirs; Name: "{localappdata}\perry\yt-dlp"
Type: filesandordirs; Name: "{localappdata}\perry\ffmpeg"

[Run]
Filename: "{app}\perry.exe"; Description: "{cm:LaunchProgram,perry}"; Flags: nowait postinstall skipifsilent
; An update started from perry runs silently: start the new perry afterwards.
Filename: "{app}\perry.exe"; Flags: nowait; Check: WizardSilent

[Code]
const
  LinkKey = 'Software\Classes\youtubemusic';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

{ True if Text mentions this installation's perry.exe. }
function PointsHere(Text: String): Boolean;
begin
  Result := Pos(Lowercase(ExpandConstant('{app}\perry.exe')), Lowercase(Text)) > 0;
end;

{ Remove the link handler and the login item perry may have written, but
  only if they are this perry's (the original app's are left alone). }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Value: String;
begin
  if CurUninstallStep <> usUninstall then
    Exit;
  if RegQueryStringValue(HKCU, LinkKey + '\shell\open\command', '', Value) and PointsHere(Value) then
    RegDeleteKeyIncludingSubkeys(HKCU, LinkKey);
  if RegQueryStringValue(HKCU, RunKey, 'perry', Value) and PointsHere(Value) then
    RegDeleteValue(HKCU, RunKey, 'perry');
end;
