; Instalador de J.A.R.V.I.S. (NSIS 3, por usuario, sin permisos de administrador).
; Crea accesos directos en el escritorio y en el menú Inicio, y registra el desinstalador.
;
; Compilar desde la raíz del repositorio:
;   scripts\build-installer.ps1
; o manualmente:
;   makensis installer\jarvis.nsi

Unicode true
!include "MUI2.nsh"

!ifndef VERSION
  !define VERSION "1.1.0"
!endif
!ifndef SRCDIR
  !define SRCDIR ".."
!endif
!ifndef OUTDIR
  !define OUTDIR "..\dist"
!endif

!define APP_NAME "J.A.R.V.I.S."
!define APP_ID "JARVIS"
!define APP_EXE "jarvis.exe"
!define APP_PUBLISHER "JARVIS contributors"
!define APP_URL "https://github.com/Pausiar/JARVIS"
!define APP_DESC "Asistente personal J.A.R.V.I.S. — Just A Rather Very Intelligent System"
!define ICON "${SRCDIR}\crates\jarvis-app\assets\jarvis.ico"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTDIR}\JARVIS-Setup-${VERSION}.exe"
InstallDir "$LOCALAPPDATA\Programs\${APP_ID}"
InstallDirRegKey HKCU "Software\${APP_ID}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "${APP_NAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "Instalador de ${APP_NAME}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_ABORTWARNING
!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_WELCOMEPAGE_TITLE "Instalador de ${APP_NAME}"
!define MUI_WELCOMEPAGE_TEXT "Esto instalará ${APP_NAME} ${VERSION} en este equipo.$\r$\n$\r$\nSe crearán accesos directos en el escritorio y en el menú Inicio.$\r$\n$\r$\nNo se necesitan permisos de administrador."
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Iniciar ${APP_NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "Spanish"

Section "J.A.R.V.I.S." SecMain
  SectionIn RO
  SetShellVarContext current
  SetOutPath "$INSTDIR"

  ; Cerrar una instancia anterior para poder actualizar los archivos.
  nsExec::ExecToLog 'taskkill /IM ${APP_EXE} /F'

  File "${SRCDIR}\target\release\${APP_EXE}"
  File "${SRCDIR}\README.md"
  File "${SRCDIR}\LICENSE"

  ; Accesos directos: escritorio y menú Inicio.
  CreateShortcut "$DESKTOP\${APP_ID}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0 SW_SHOWNORMAL "" "${APP_DESC}"
  CreateDirectory "$SMPROGRAMS\${APP_ID}"
  CreateShortcut "$SMPROGRAMS\${APP_ID}\${APP_ID}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0 SW_SHOWNORMAL "" "${APP_DESC}"
  CreateShortcut "$SMPROGRAMS\${APP_ID}\Desinstalar ${APP_ID}.lnk" "$INSTDIR\uninstall.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Registro: carpeta de instalación y entrada en "Aplicaciones instaladas".
  WriteRegStr HKCU "Software\${APP_ID}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "NoRepair" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" "EstimatedSize" 24576
SectionEnd

Section "Uninstall"
  SetShellVarContext current

  nsExec::ExecToLog 'taskkill /IM ${APP_EXE} /F'

  Delete "$DESKTOP\${APP_ID}.lnk"
  Delete "$SMPROGRAMS\${APP_ID}\${APP_ID}.lnk"
  Delete "$SMPROGRAMS\${APP_ID}\Desinstalar ${APP_ID}.lnk"
  RMDir "$SMPROGRAMS\${APP_ID}"

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
  DeleteRegKey HKCU "Software\${APP_ID}"

  ; Los datos del usuario (configuración, memoria, modelos) están en %LOCALAPPDATA%\JARVIS.
  IfSilent uninstall_done
  MessageBox MB_YESNO|MB_ICONQUESTION "¿Eliminar también la configuración, la memoria y los modelos descargados?$\r$\n$\r$\nSe encuentran en $LOCALAPPDATA\${APP_ID}" IDNO uninstall_done
  RMDir /r "$LOCALAPPDATA\${APP_ID}"
  MessageBox MB_OK|MB_ICONINFORMATION "J.A.R.V.I.S. se ha desinstalado."
  uninstall_done:
SectionEnd
