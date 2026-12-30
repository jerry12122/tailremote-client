; 安裝版把主機引擎放在同一個資料夾。「允許被控」預設關閉，由使用者在「這台電腦」開啟。

!macro NSIS_HOOK_PREINSTALL
  ; 升級時引擎還開著，檔案會被占用
  nsExec::Exec 'sc.exe stop TailRemote'
  Pop $0
  nsExec::Exec 'taskkill.exe /F /IM TailRemote.exe'
  Pop $0
  nsExec::Exec 'taskkill.exe /F /IM TailRemoteClient.exe'
  Pop $0
  Sleep 1500
  Delete "$INSTDIR\TailRemote.exe"
  Delete "$INSTDIR\tailremote.com"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "TailRemoteClient" '"$INSTDIR\TailRemoteClient.exe" --hidden'
  ; 之前就開著被控的，裝完照舊（重新指向這裡並啟動）
  nsExec::Exec 'sc.exe query TailRemote'
  Pop $0
  ${If} $0 == 0
    ExecWait '"$INSTDIR\TailRemoteClient.exe" --enable'
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ExecWait '"$INSTDIR\TailRemoteClient.exe" --disable'
    DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "TailRemoteClient"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "TailRemote"
  ${Else}
    nsExec::Exec 'sc.exe stop TailRemote'
    Pop $0
  ${EndIf}
  nsExec::Exec 'taskkill.exe /F /IM TailRemoteClient.exe'
  Pop $0
!macroend
