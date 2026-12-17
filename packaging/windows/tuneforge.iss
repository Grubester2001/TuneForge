; Windows installer for TuneForge (Inno Setup 6).
;
; Build after `cargo build --release`, from the repository root:
;   iscc /DAppVersion=1.2.0 packaging\windows\tuneforge.iss
; The installer is written to dist\.
;
; It installs for the current user only (no administrator prompt) into
; %LOCALAPPDATA%\Programs\tuneforge, with a Start menu entry and an uninstaller.
; Start at login and the youtubemusic:// link handler are TuneForge's own options
; (Options menu / settings window), which TuneForge applies itself; uninstalling
; removes both, but only where they point at this TuneForge. Settings and browser
; data (%APPDATA%\tuneforge, %LOCALAPPDATA%\tuneforge) are kept.

#ifndef AppVersion
  #error Pass the version: iscc /DAppVersion=x.y.z packaging\windows\tuneforge.iss
#endif

[Setup]
; Identifies the app for upgrades and uninstall; never change it.
AppId={{992878F7-3A84-4596-B818-E2BB11147D0D}
AppName=TuneForge
AppVersion={#AppVersion}
AppVerName=TuneForge {#AppVersion}
AppPublisher=Brandon Graeber
AppPublisherURL=https://github.com/Grubester2001/TuneForge
AppSupportURL=https://github.com/Grubester2001/TuneForge/issues
DefaultDirName={localappdata}\Programs\tuneforge
; An upgrade from perry (the name before 1.2) installs here too, not into
; perry's folder, which [InstallDelete] removes.
UsePreviousAppDir=no
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=tuneforge-{#AppVersion}-setup-windows-x86_64
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\tuneforge.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; Close a running TuneForge before replacing it.
CloseApplications=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\target\release\tuneforge.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\TuneForge"; Filename: "{app}\tuneforge.exe"
Name: "{userdesktop}\TuneForge"; Filename: "{app}\tuneforge.exe"; Tasks: desktopicon

[InstallDelete]
; The program and shortcuts of perry, the name before 1.2 (same AppId).
Type: filesandordirs; Name: "{localappdata}\Programs\perry"
Type: files; Name: "{userprograms}\perry.lnk"
Type: files; Name: "{userdesktop}\perry.lnk"

[UninstallDelete]
; TuneForge's own yt-dlp and ffmpeg (fetched by TuneForge; see src/tools.rs).
Type: filesandordirs; Name: "{localappdata}\tuneforge\yt-dlp"
Type: filesandordirs; Name: "{localappdata}\tuneforge\ffmpeg"
; The notifications' icon (see src/notifications.rs).
Type: files; Name: "{localappdata}\tuneforge\notification-icon.png"

[Registry]
; TuneForge writes its notification name and icon here when the
; notifications plugin is on; only removed on uninstall.
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\TuneForge.Player"; Flags: uninsdeletekey dontcreatekey

[Run]
Filename: "{app}\tuneforge.exe"; Description: "{cm:LaunchProgram,TuneForge}"; Flags: nowait postinstall skipifsilent
; An update started from TuneForge runs silently: start the new TuneForge afterwards.
Filename: "{app}\tuneforge.exe"; Flags: nowait; Check: WizardSilent

[Code]
const
  LinkKey = 'Software\Classes\youtubemusic';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

{ True if Text mentions this installation's tuneforge.exe. }
function PointsHere(Text: String): Boolean;
begin
  Result := Pos(Lowercase(ExpandConstant('{app}\tuneforge.exe')), Lowercase(Text)) > 0;
end;

{ After an upgrade from perry: drop its login item, which pointed at the
  removed perry.exe. TuneForge writes its own on start when the option is on. }
procedure CurStepChanged(CurStep: TSetupStep);
var
  Value: String;
begin
  if (CurStep = ssPostInstall)
    and RegQueryStringValue(HKCU, RunKey, 'perry', Value)
    and (Pos(Lowercase(ExpandConstant('{localappdata}\Programs\perry\perry.exe')), Lowercase(Value)) > 0) then
    RegDeleteValue(HKCU, RunKey, 'perry');
end;

{ Remove the link handler and the login item TuneForge may have written, but
  only if they are this TuneForge's (the original app's are left alone). }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Value: String;
begin
  if CurUninstallStep <> usUninstall then
    Exit;
  if RegQueryStringValue(HKCU, LinkKey + '\shell\open\command', '', Value) and PointsHere(Value) then
    RegDeleteKeyIncludingSubkeys(HKCU, LinkKey);
  if RegQueryStringValue(HKCU, RunKey, 'TuneForge', Value) and PointsHere(Value) then
    RegDeleteValue(HKCU, RunKey, 'TuneForge');
end;
