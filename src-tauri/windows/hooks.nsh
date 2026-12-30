; Boss Detector NSIS installer hooks
;
; A tray-resident boss-detector.exe keeps the files in the per-user install directory
; (e.g. %LOCALAPPDATA%\Boss Detector) locked, so overwriting them during install fails.
; Terminate any running instance before copying files (PREINSTALL) and before removing
; files (PREUNINSTALL). nsExec::ExecToLog leaves the taskkill exit code on the stack
; (0 = killed, 1 = access denied / error, 128 = no matching process); it is popped and
; ignored so a clean install/uninstall never fails because nothing was running.
;
; Fallback: if taskkill returned 1 (some restricted contexts deny taskkill access while the
; process still exits on TerminateProcess), stop the process tree through Windows PowerShell.

!macro NSIS_HOOK_PREINSTALL
  DetailPrint "正在关闭正在运行的 Boss Detector..."
  nsExec::ExecToLog 'taskkill /F /T /IM boss-detector.exe'
  Pop $0
  Sleep 800
  ${If} $0 = 1
    nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "Get-Process -Name boss-detector -ErrorAction SilentlyContinue | Stop-Process -Force"'
    Pop $0
    Sleep 600
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DetailPrint "正在关闭正在运行的 Boss Detector..."
  nsExec::ExecToLog 'taskkill /F /T /IM boss-detector.exe'
  Pop $0
  Sleep 400
  ${If} $0 = 1
    nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "Get-Process -Name boss-detector -ErrorAction SilentlyContinue | Stop-Process -Force"'
    Pop $0
    Sleep 400
  ${EndIf}
!macroend
