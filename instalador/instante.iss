; Instalador de Instante. Se compila con empaquetar.ps1, que pasa la versión.
#ifndef Version
  #define Version "0.1.0"
#endif

[Setup]
AppId={{7C2B0C0E-5B1D-4B39-9C7E-1B6A4E0D8F52}
AppName=Instante
AppVersion={#Version}
AppVerName=Instante {#Version}
VersionInfoVersion={#Version}
VersionInfoDescription=Instalador de Instante
; Solo para el usuario actual: no pide permisos de administrador.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Instante
DisableProgramGroupPage=yes
DisableDirPage=auto
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
SetupIconFile=instante.ico
UninstallDisplayIcon={app}\instante.exe
Compression=lzma2/max
SolidCompression=yes
CloseApplications=no
OutputDir=salida
; Nombre fijo: el enlace de descarga siempre lleva a la ultima version.
OutputBaseFilename=Instalar-Instante

[Languages]
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[Messages]
es.FinishedLabel=Instante ya está instalado.%n%nÁbrelo antes de jugar y pulsa F8 para guardar los últimos segundos. Graba toda la pantalla principal y el sonido del PC, y los clips se quedan en tu equipo.

[Tasks]
Name: "escritorio"; Description: "Crear un acceso directo en el escritorio"

[Files]
Source: "salida\instante.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LEEME.md"; DestDir: "{app}"; DestName: "LEEME.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Instante"; Filename: "{app}\instante.exe"
Name: "{autodesktop}\Instante"; Filename: "{app}\instante.exe"; Tasks: escritorio

[Registry]
; Lo crea la propia app con "Abrir con Windows"; aquí solo se limpia al desinstalar.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Instante"; Flags: uninsdeletevalue dontcreatekey

[Run]
Filename: "{app}\instante.exe"; Description: "Abrir Instante"; Flags: postinstall nowait skipifsilent

[UninstallRun]
Filename: "{app}\instante.exe"; Parameters: "--salir"; RunOnceId: "CerrarInstante"

[UninstallDelete]
; Los ajustes. Los clips guardados no se tocan.
Type: filesandordirs; Name: "{userappdata}\Instante"

[Code]
// Al actualizar, cierra la copia que esté grabando para poder reemplazarla.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Codigo: Integer;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\instante.exe')) then
    Exec(ExpandConstant('{app}\instante.exe'), '--salir', '', SW_HIDE, ewWaitUntilTerminated, Codigo);
end;
