 = New-ScheduledTaskAction -Execute 'c:\Users\user\Desktop\ai\백업시스템\.venv\Scripts\python.exe' -Argument 'run.py' -WorkingDirectory 'c:\Users\user\Desktop\ai\백업시스템'
 = New-ScheduledTaskPrincipal -UserId user -LogonType Interactive
Register-ScheduledTask -TaskName 'BackupSystem_WebServer' -Action  -Principal  -Force
Start-ScheduledTask -TaskName 'BackupSystem_WebServer'
Start-Sleep -Seconds 3
