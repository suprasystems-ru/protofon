param(
    [string]$Root = 'D:\AI\PROTOFON',
    [int]$TimeoutSec = 45
)
$ErrorActionPreference = 'Stop'
& (Join-Path $PSScriptRoot 'stop_protofon.ps1') | Out-Null
$outDir = Join-Path $Root 'tmp'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$out = Join-Path $outDir 'uat_server_out.txt'
$err = Join-Path $outDir 'uat_server_err.txt'
Remove-Item $out, $err -Force -ErrorAction SilentlyContinue
$exe = Join-Path $Root 'protofon.exe'
if (-not (Test-Path $exe)) { Write-Error "Не найден $exe"; exit 2 }
$p = Start-Process -FilePath $exe -ArgumentList '--server-only' -WorkingDirectory $Root -RedirectStandardOutput $out -RedirectStandardError $err -PassThru -WindowStyle Hidden
$deadline = (Get-Date).AddSeconds($TimeoutSec)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    if (Test-Path $out) {
        $m = Select-String -Path $out -Pattern 'PROTOFON_UI=(http://[^\s]+)' -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($m) {
            Write-Output $m.Matches[0].Groups[1].Value
            Write-Output "PID=$($p.Id)"
            exit 0
        }
    }
    if ($p.HasExited) {
        $e = if (Test-Path $err) { Get-Content $err -Raw } else { '' }
        Write-Error "protofon завершился до старта UI. stderr: $e"
        exit 1
    }
}
Write-Error "Таймаут ожидания PROTOFON_UI ($TimeoutSec с)"
exit 1
