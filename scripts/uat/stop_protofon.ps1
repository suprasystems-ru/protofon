param()
$ErrorActionPreference = 'SilentlyContinue'
Get-Process protofon -ErrorAction SilentlyContinue | ForEach-Object { Stop-Process -Id $_.Id -Force }
Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" | Where-Object { $_.CommandLine -like '*PROTOFON\cache\webview*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Start-Sleep -Milliseconds 400
$count = @(Get-Process protofon -ErrorAction SilentlyContinue).Count
Write-Output "protofon_processes=$count"
