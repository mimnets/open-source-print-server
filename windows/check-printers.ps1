<#
.SYNOPSIS
  Check whether this PC is set up for printsrv. Changes nothing. No administrator needed.
  Started by check-printers.bat (double-click). If something is missing it offers to run
  setup-printers.bat as administrator.
#>
param(
  [string]$Server   = "printsrv",
  [string]$ServerIP = "",                                    # "" = from site.ini or DNS
  [string[]]$Queues = @(),      # \\server\QUEUE (vendor driver); normally from printers.csv
  [string[]]$IppQueues = @(),   # IPP + Microsoft IPP Class Driver; normally from printers.csv
  [string]$Default  = "",
  [string]$ScanDrive = "S"
)

# Server name/IP from the dashboard download (site.ini next to this script). Without it:
# the name below, and its IP looked up now (or -Server / -ServerIP on the command line).
$siteIni = Join-Path $PSScriptRoot "site.ini"
if (Test-Path $siteIni) {
  foreach ($line in Get-Content $siteIni) {
    if ($line -match '^\s*server\s*=\s*([A-Za-z0-9.-]+)\s*$' -and -not $PSBoundParameters.ContainsKey('Server')) { $Server = $Matches[1] }
    if ($line -match '^\s*ip\s*=\s*([0-9.]+)\s*$' -and -not $PSBoundParameters.ContainsKey('ServerIP')) { $ServerIP = $Matches[1] }
  }
}
if (-not $ServerIP) {
  try { $ServerIP = ([System.Net.Dns]::GetHostAddresses($Server) | Where-Object { $_.AddressFamily -eq 'InterNetwork' } | Select-Object -First 1).IPAddressToString } catch { }
  if (-not $ServerIP) { $ServerIP = $Server }
}

# Printer list from the dashboard download (printers.csv next to this script), so printers
# added on the dashboard are set up too. Without it, -Queues / -IppQueues must be given.
$csvPath = Join-Path $PSScriptRoot "printers.csv"
if ((Test-Path $csvPath) -and -not $PSBoundParameters.ContainsKey('Queues') -and -not $PSBoundParameters.ContainsKey('IppQueues')) {
  $rows = @(Import-Csv $csvPath | Where-Object { $_.name -match '^[A-Za-z0-9][A-Za-z0-9_-]*$' })
  if ($rows) {
    $Queues    = @($rows | Where-Object { $_.windows_mode -eq 'smb' } | ForEach-Object { $_.name })
    $IppQueues = @($rows | Where-Object { $_.windows_mode -eq 'ipp' } | ForEach-Object { $_.name })
    $d = @($rows | Where-Object { $_.default -eq '1' -and $_.windows_mode -eq 'smb' } | ForEach-Object { $_.name })
    if ($d -and -not $PSBoundParameters.ContainsKey('Default')) { $Default = $d[0] }
  }
}
if (-not $Queues -and -not $IppQueues) {
  Write-Host "No printer list. Download the Windows setup from the dashboard (https://$Server`:8631/pc-setup)" -ForegroundColor Red
  Write-Host "and run check-printers.bat from the extracted folder." -ForegroundColor Red
  exit 1
}

$problems = New-Object System.Collections.Generic.List[string]
function Say-OK($msg)   { Write-Host "  OK       $msg" -ForegroundColor Green }
function Say-Info($msg) { Write-Host "  NOTE     $msg" -ForegroundColor Yellow }
function Say-Bad($msg)  { Write-Host "  PROBLEM  $msg" -ForegroundColor Red; $script:problems.Add($msg) }

function Test-Port($hostName, $port) {
  $c = New-Object System.Net.Sockets.TcpClient
  try { return ($c.ConnectAsync($hostName, $port).Wait(3000) -and $c.Connected) }
  catch { return $false } finally { $c.Close() }
}

Write-Host ""
Write-Host "Checking printsrv setup on $env:COMPUTERNAME for user $env:USERNAME ..." -ForegroundColor Cyan
Write-Host ""

# 1. Server
$byName = Test-Port $Server 445
$byIP   = Test-Port $ServerIP 445
if ($byName) { Say-OK "print server $Server answers" }
elseif ($byIP) { Say-Info "the name $Server does not work here, but $ServerIP does (setup uses the IP)" }
else { Say-Bad "print server not reachable ($Server / $ServerIP). Is the PC on the office network?" }

# 2. Printers (each must exist exactly once: by name OR by IP)
$names = @(Get-Printer -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
foreach ($q in $Queues) {
  $have = @($Server, $ServerIP) | Where-Object { $names -contains "\\$_\$q" }
  if ($have.Count -eq 1) { Say-OK "printer $q" }
  elseif ($have.Count -gt 1) { Say-Bad "printer $q is there twice (by name and by IP)" }
  else { Say-Bad "printer $q is missing" }
}
foreach ($q in $IppQueues) {
  if ($names -contains "$q (printsrv)") { Say-OK "printer $q" } else { Say-Bad "printer $q is missing" }
}

# Printers that were removed on the server (only known when printers.csv is here)
if ($rows) {
  foreach ($n in $names) {
    if ($n -match '^\\\\([^\\]+)\\(.+)$' -and @($Server, $ServerIP) -contains $Matches[1] -and $Queues -notcontains $Matches[2]) {
      Say-Bad "printer $n is no longer on printsrv"
    } elseif ($n -match '^(.+) \(printsrv\)$' -and $IppQueues -notcontains $Matches[1]) {
      Say-Bad "printer $n is no longer on printsrv"
    }
  }
}

# Printers in an error state (offline, driver problem)
Get-Printer -ErrorAction SilentlyContinue |
  Where-Object { $_.Name -match [regex]::Escape($Server) -or $_.Name -match [regex]::Escape($ServerIP) -or $_.Name -like '*(printsrv)' } |
  Where-Object { $_.PrinterStatus -in @('Error', 'Offline', 'NotAvailable') } |
  ForEach-Object { Say-Info "$($_.Name) reports: $($_.PrinterStatus)" }

# 3. Default printer
$def = Get-CimInstance Win32_Printer -Filter "Default=TRUE" -ErrorAction SilentlyContinue
if (-not $Default) { if ($def) { Say-OK "default printer is $($def.Name)" } }
elseif ($def -and $def.Name -like "*\$Default") { Say-OK "default printer is $Default" }
elseif ($def) { Say-Info "default printer is '$($def.Name)' (expected $Default) - fine if the user chose it" }
else { Say-Info "no default printer set" }

# 4. Login to printsrv works (no password prompt when printing)
$target = if ($byName) { $Server } else { $ServerIP }
if ($byName -or $byIP) {
  if (Test-Path "\\$target\scan") { Say-OK "login to $target works (scan folder opens)" }
  else { Say-Bad "cannot log in to $target. Run save-login.bat as this user, or check the user on the dashboard (Users)" }
}

# 5. Scan drive
if ($ScanDrive) {
  $map = Get-ItemProperty -Path "HKCU:\Network\$ScanDrive" -ErrorAction SilentlyContinue
  if ($map -and $map.RemotePath -match '\\scan$') {
    if (Test-Path "${ScanDrive}:\") { Say-OK "drive ${ScanDrive}: = $($map.RemotePath)" }
    else { Say-Info "drive ${ScanDrive}: is set up but not connected yet (sign out and in again)" }
  } elseif ($map) {
    Say-Info "drive ${ScanDrive}: is used for $($map.RemotePath); scans are at \\$Server\scan"
  } elseif (Test-Path "HKLM:\SOFTWARE\Microsoft\Active Setup\Installed Components\VCL-ScanDrive") {
    # Setup is done for this PC; connect it now instead of waiting for the next sign-in.
    $unc = "\\$target\scan"
    if (-not (Test-Path "${ScanDrive}:\")) { & net.exe use "${ScanDrive}:" $unc /persistent:yes 2>$null | Out-Null }
    if (Test-Path "${ScanDrive}:\") { Say-OK "drive ${ScanDrive}: = $unc (connected now)" }
    else { Say-Info "drive ${ScanDrive}: appears after the next sign-in" }
  } else {
    Say-Bad "scan drive ${ScanDrive}: not set up"
  }
}

# Result
Write-Host ""
if ($problems.Count -eq 0) {
  Write-Host "  ALL OK - this PC is set up for printsrv." -ForegroundColor Green
  exit 0
}
Write-Host "  $($problems.Count) PROBLEM(S) found." -ForegroundColor Red
$setup = Join-Path $PSScriptRoot "setup-printers.bat"
$needsLoginOnly = ($problems | Where-Object { $_ -notmatch 'cannot log in' }).Count -eq 0
if ($needsLoginOnly) {
  Write-Host "  Fix: double-click save-login.bat (as this user, not as administrator)." -ForegroundColor Yellow
} elseif (Test-Path $setup) {
  Write-Host ""
  $ans = Read-Host "  Fix it now? Runs setup-printers.bat as administrator (Y/N)"
  if ($ans -match '^[YyJj]') {
    Start-Process -FilePath $setup -Verb RunAs
    Write-Host "  Setup started in a new window. Run this check again when it says SUCCESS." -ForegroundColor Cyan
  }
} else {
  Write-Host "  Fix: run setup-printers.bat as administrator." -ForegroundColor Yellow
}
exit 1
