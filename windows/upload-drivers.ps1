<#
.SYNOPSIS
  Upload Windows Type 3 (v3) x64 printer drivers to \\printsrv\print$ (run on the admin PC).

.DESCRIPTION
  Reads windows\drivers.csv (driver_name,inf_path). For each row it installs the driver on
  the SERVER with: printui /ia /c\\printsrv /m "<name>" /h x64 /v 3 /f "<inf>"
  Then run on printsrv:  sudo /opt/vcl-printer/server/bind-drivers.sh <your-admin-user>

  Your printsrv account must be a print admin:  sudo server/add-user.sh --printadmin <you>
  See docs/windows-drivers.md for the full guide.
#>
param(
  [string]$Server = "printsrv",
  [string]$Csv = (Join-Path $PSScriptRoot "drivers.csv")
)
$ErrorActionPreference = "Stop"
$rows = Import-Csv $Csv | Where-Object { $_.driver_name -and -not $_.driver_name.StartsWith("#") }
if (-not $rows) { Write-Host "No drivers listed in $Csv" -ForegroundColor Red; exit 1 }

Write-Host "Connecting to \\$Server\print$ (enter your print-admin login if asked) ..."
& net.exe use "\\$Server\print$" /persistent:no | Out-Null

$fail = 0
foreach ($r in $rows) {
  if (-not (Test-Path $r.inf_path)) { Write-Host "  FAIL  INF not found: $($r.inf_path)" -ForegroundColor Red; $fail++; continue }
  Write-Host "  ...   $($r.driver_name)"
  $p = Start-Process rundll32.exe -Wait -PassThru -ArgumentList @(
    'printui.dll,PrintUIEntry', '/ia', "/c\\$Server", '/m', "`"$($r.driver_name)`"",
    '/h', 'x64', '/v', '"Type 3 - User Mode"', '/f', "`"$($r.inf_path)`"")
  if ($p.ExitCode -eq 0) { Write-Host "  OK    $($r.driver_name)" -ForegroundColor Green }
  else { Write-Host "  FAIL  $($r.driver_name) (exit $($p.ExitCode))" -ForegroundColor Red; $fail++ }
}

Write-Host ""
Write-Host "Drivers now on the server:"
Get-PrinterDriver -ComputerName $Server -ErrorAction SilentlyContinue | Format-Table Name, MajorVersion, PrinterEnvironment
Write-Host "Next, on printsrv:  sudo /opt/vcl-printer/server/bind-drivers.sh <your-admin-user>"
exit $fail
