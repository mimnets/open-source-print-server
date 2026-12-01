<#
.SYNOPSIS
  Upload a printer driver that is installed on THIS PC to printsrv, so the dashboard can use it
  for a new printer ("Vendor driver"). Started by upload-driver.bat. No administrator needed,
  but your printsrv account must be a print admin.
#>
param([string]$Server = "printsrv")

Write-Host ""
Write-Host "Printer drivers on this PC that printsrv can use (Type 3, 64-bit):" -ForegroundColor Cyan
$drivers = @(Get-PrinterDriver -ErrorAction SilentlyContinue |
  Where-Object { $_.MajorVersion -eq 3 -and $_.PrinterEnvironment -eq "Windows x64" -and $_.Name -notmatch '^Microsoft|^Remote Desktop' } |
  Sort-Object Name)
if (-not $drivers) {
  Write-Host "  none. Install the printer's driver on this PC first (the vendor's 'PCL' or 'PS' driver, not a 'V4' one)." -ForegroundColor Red
  exit 1
}
for ($i = 0; $i -lt $drivers.Count; $i++) { Write-Host ("  {0,2}. {1}" -f ($i + 1), $drivers[$i].Name) }
Write-Host ""
$pick = Read-Host "Number of the driver to upload"
$n = 0
if (-not [int]::TryParse($pick, [ref]$n) -or $n -lt 1 -or $n -gt $drivers.Count) { Write-Host "No valid number." -ForegroundColor Red; exit 1 }
$name = $drivers[$n - 1].Name

if (-not (Test-Path "\\$Server\print$\x64")) {
  Write-Host ""
  Write-Host "Log in to \\$Server\print$ with your print-admin account:" -ForegroundColor Yellow
  & net.exe use "\\$Server\print$" /persistent:no
}
& (Join-Path $PSScriptRoot "export-drivers.ps1") -Server $Server -Names $name
if ($LASTEXITCODE -eq 0) {
  Write-Host ""
  Write-Host "Uploaded. Now in the dashboard: Printers > Add printer > 'Register uploaded drivers'." -ForegroundColor Green
}
