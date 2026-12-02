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

function Test-CanWrite([string]$srv) {
  $probe = "\\$srv\print$\x64\upload-test-$PID.tmp"
  try { [IO.File]::WriteAllText($probe, "x"); Remove-Item $probe -ErrorAction SilentlyContinue; return $true }
  catch { return $false }
}

if (-not (Test-CanWrite $Server)) {
  Write-Host ""
  Write-Host "Log in to the print server with a PRINT-ADMIN account." -ForegroundColor Yellow
  Write-Host "  This is NOT the dashboard 'admin' login. It is the account made on the server with"
  Write-Host "  'add-user.sh --printadmin <name>'. Dashboard > Users shows it with a 'print admin' badge."
  for ($try = 1; $try -le 3; $try++) {
    Write-Host ""
    $u = (Read-Host "Print-admin username").Trim()
    if (-not $u) { continue }
    if ($u -eq "admin") { Write-Host "  'admin' is the dashboard login. Use the print-admin account." -ForegroundColor Red; continue }
    & net.exe use "\\$Server\print$" "/user:$Server\$u" /persistent:no   # net asks for the password
    if ($LASTEXITCODE -ne 0) {
      # Error 1219: this PC is already connected to the server as another user (its printers).
      # Windows allows one login per server name, so connect through the server's IP instead.
      $ip = $null
      try { $ip = ([Net.Dns]::GetHostAddresses($Server) | Where-Object { $_.AddressFamily -eq 'InterNetwork' } | Select-Object -First 1).IPAddressToString } catch {}
      if ($ip -and $ip -ne $Server) {
        Write-Host "  Trying again through the server's IP ($ip) ..." -ForegroundColor Yellow
        & net.exe use "\\$ip\print$" "/user:$Server\$u" /persistent:no
        if ($LASTEXITCODE -eq 0) { $Server = $ip }
      }
    }
    if (Test-CanWrite $Server) { break }
    if ($LASTEXITCODE -eq 0) {
      Write-Host "  Logged in, but '$u' may not upload drivers: it is not a print admin." -ForegroundColor Red
      Write-Host "  On the server: sudo /opt/printsrv/server/add-user.sh --printadmin $u" -ForegroundColor Red
      & net.exe use "\\$Server\print$" /delete /y 2>$null | Out-Null
    } else {
      Write-Host "  Login failed: wrong username or password." -ForegroundColor Red
    }
  }
  if (-not (Test-CanWrite $Server)) { Write-Host ""; Write-Host "Could not log in as a print admin. Nothing was uploaded." -ForegroundColor Red; exit 1 }
  Write-Host "  Logged in." -ForegroundColor Green
}
& (Join-Path $PSScriptRoot "export-drivers.ps1") -Server $Server -Names $name
if ($LASTEXITCODE -eq 0) {
  Write-Host ""
  Write-Host "Uploaded. Now in the dashboard: Printers > Add printer > 'Register uploaded drivers'." -ForegroundColor Green
}
