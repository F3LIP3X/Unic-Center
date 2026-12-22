; Instalador de Unic Center. Compilar con Inno Setup 6:  ISCC.exe instalador\unic-center.iss
; /DPRUEBA genera una variante aislada (otra identidad, sin arranque ni aviso de app abierta).
#define Version "1.0.0"

[Setup]
#ifdef PRUEBA
AppId=UnicCenterPrueba
AppName=Unic Center (prueba)
OutputBaseFilename=prueba
#else
AppId={{6B0E4C1B-5D0A-4C0E-9D55-0F3C1E7B7A10}
AppName=Unic Center
OutputBaseFilename=Unic-Center-Setup-{#Version}
; Hay que salir desde la bandeja: así los ventiladores vuelven a automático antes de tocar nada.
AppMutex=Local\TecladoRGB.bg,Local\TecladoRGB.panel
#endif
AppVersion={#Version}
AppPublisher=F3LIP3X
AppPublisherURL=https://github.com/F3LIP3X/Unic-Center
VersionInfoVersion={#Version}
DefaultDirName={localappdata}\TecladoRGB
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
CloseApplications=no
OutputDir=salida
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\Unic Center.exe

[Languages]
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[Messages]
es.SetupAppRunningError=Unic Center está abierto.%n%nCierra el panel y elige «Salir» en su icono de la bandeja (junto al reloj). Después pulsa Aceptar.
es.UninstallAppRunningError=Unic Center está abierto.%n%nCierra el panel y elige «Salir» en su icono de la bandeja (junto al reloj). Después pulsa Aceptar.

[Files]
Source: "..\dist\Unic Center.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\vendor\*.dll"; DestDir: "{app}"; Flags: ignoreversion

#ifndef PRUEBA
[Tasks]
Name: "inicio"; Description: "Iniciar Unic Center con Windows"
Name: "clevo"; Description: "Quitar la app de teclas Fn de Clevo (FnKey), que se queda esas teclas"; Flags: unchecked; Check: HayClevo

[Icons]
Name: "{autoprograms}\Unic Center"; Filename: "{app}\Unic Center.exe"

[Registry]
; El nombre del valor es el mismo que usa el interruptor «Iniciar con Windows» del panel.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "TecladoRGB"; ValueData: """{app}\Unic Center.exe"" --bg"; Tasks: inicio
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "TecladoRGB"; Flags: uninsdeletevalue dontcreatekey

[Run]
Filename: "powershell.exe"; Parameters: "-NoProfile -Command ""Get-Process FnKey,CC40 -EA SilentlyContinue | Stop-Process -Force; Get-AppxPackage *FnhotkeysandOSD* | Remove-AppxPackage"""; Flags: runhidden; Tasks: clevo; StatusMsg: "Quitando la app de Clevo..."
Filename: "{app}\Unic Center.exe"; Description: "Abrir Unic Center"; Flags: postinstall nowait skipifsilent
#endif

[Code]
function HayClevo: Boolean;
var c: Integer;
begin
  Result := Exec('powershell.exe', '-NoProfile -Command "exit [int][bool](Get-AppxPackage *FnhotkeysandOSD*)"', '', SW_HIDE, ewWaitUntilTerminated, c) and (c = 1);
end;

function InitializeSetup: Boolean;
begin
  Result := True;
  if not RegKeyExists(HKLM, 'SYSTEM\CurrentControlSet\Services\CCDCHUService') then
    Result := SuppressibleMsgBox('No encuentro el driver de Clevo (servicio CCDCHUService).' + #13#10#13#10 +
      'Unic Center solo funciona en portátiles Clevo como el Gigabyte G5 KF, y sin ese driver no puede controlar el teclado ni los ventiladores.' + #13#10#13#10 +
      '¿Instalar de todas formas?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES;
end;
