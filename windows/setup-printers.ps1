<#
.SYNOPSIS
  Connect this Windows PC to the printsrv printers (run once per PC, as Administrator).

.DESCRIPTION
  1. Point and Print policy: drivers may install silently ONLY from printsrv.
  2. Adds RICOH-MP2014D and TOSHIBA-2829A for ALL users of this PC (printui /ga, vendor
     driver from \\printsrv\print$).
  3. Adds "EPSON-L805 (printsrv)" over IPP with Windows' built-in IPP Class Driver (Windows
     refuses the Epson vendor driver through Point and Print, error 0x4EC).
  4. Restarts the print spooler and makes RICOH-MP2014D the default printer.
  5. Scan folder: every user of this PC gets drive S: = \\printsrv\scan at their next login
     (unless they already have an S: mapping). -ScanDrive "" turns this off.
  Log: C:\ProgramData\VCL-Printers\setup-<date>.log

.PARAMETER User / Pass
  For people who log in to Windows with a Microsoft account (email): saves their printsrv
  username/password with cmdkey so Windows does not ask again. Run this part as that person.

.PARAMETER Reset
  Clean out an old or broken printsrv setup first, then set up fresh: removes printsrv
  printers and their ports (by name, by IP and "(printsrv)"), stuck print jobs, old saved
  printsrv logins and open connections. Done automatically when the last run did not finish.
  reset-printers.bat does the same.

.PARAMETER Remove
  Remove the printsrv printers again (rollback to PaperCut).

.EXAMPLE
  setup-printers.bat
  setup-printers.bat -User jdoe -Pass "Secret123"
  setup-printers.bat -Remove
#>
[CmdletBinding()]
param(
  [string]$Server   = "printsrv",
  [string]$ServerIP = "",                                    # "" = from site.ini or DNS
  [string[]]$Queues = @(),      # \\server\QUEUE (vendor driver); normally from printers.csv
  [string[]]$IppQueues = @(),   # IPP + Microsoft IPP Class Driver; normally from printers.csv
  [string]$Default  = "",
  [string]$ScanDrive = "S",                                    # "" = no scan drive
  [string]$User,
  [string]$Pass,
  [switch]$Remove,
  [switch]$Reset               # clean out the old setup first (automatic after an unfinished run)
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
  Write-Host "No printer list. Download the Windows setup from the dashboard (https://$Server`:8631/pc-setup)," -ForegroundColor Red
  Write-Host "extract the whole ZIP and run setup-printers.bat from that folder." -ForegroundColor Red
  exit 1
}

# A click into the window (QuickEdit) pauses the script until a key is pressed - it then
# looks "stuck". Switch QuickEdit off for this window only.
try {
  Add-Type -Namespace PrintSrv -Name Console -MemberDefinition @'
[DllImport("kernel32.dll")] public static extern IntPtr GetStdHandle(int h);
[DllImport("kernel32.dll")] public static extern bool GetConsoleMode(IntPtr h, out uint m);
[DllImport("kernel32.dll")] public static extern bool SetConsoleMode(IntPtr h, uint m);
'@
  $hIn = [PrintSrv.Console]::GetStdHandle(-10); $mode = 0
  if ([PrintSrv.Console]::GetConsoleMode($hIn, [ref]$mode)) {
    [void][PrintSrv.Console]::SetConsoleMode($hIn, ($mode -band (-bnot 0x40)) -bor 0x80)
  }
} catch { }

$ErrorActionPreference = "Stop"
$LogDir = "C:\ProgramData\VCL-Printers"
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
# Did the last setup on this PC stop half-way (window closed, stuck, error)? Then its leftovers
# are cleaned out below. Finished runs end with "SUCCESS" or "FINISHED WITH" in their log.
$flag = Join-Path $LogDir "setup-unfinished.flag"
$lastLog = Get-ChildItem -Path $LogDir -Filter "setup-*.log" -ErrorAction SilentlyContinue |
  Sort-Object LastWriteTime -Descending | Select-Object -First 1
$unfinished = (Test-Path $flag) -or
  ($lastLog -and -not (Select-String -Path $lastLog.FullName -Pattern 'SUCCESS - |FINISHED WITH' -Quiet))
$Log = Join-Path $LogDir ("setup-{0:yyyyMMdd-HHmmss}.log" -f (Get-Date))
Start-Transcript -Path $Log | Out-Null
$failures = 0

$script:stepNo = 0
function Say-Step($msg) { $script:stepNo++; Write-Host ""; Write-Host "==> Step $($script:stepNo): $msg" -ForegroundColor Cyan }
function Say-OK($msg)   { Write-Host "  OK    $msg" -ForegroundColor Green }
function Say-Warn($msg) { Write-Host "  WARN  $msg" -ForegroundColor Yellow }
function Say-Fail($msg) { Write-Host "  FAIL  $msg" -ForegroundColor Red; $script:failures++ }

function Test-Port($hostName, $port) {
  $c = New-Object System.Net.Sockets.TcpClient
  try { return ($c.ConnectAsync($hostName, $port).Wait(3000) -and $c.Connected) }
  catch { return $false } finally { $c.Close() }
}

# --- Administrator check --------------------------------------------------
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
  [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
  Write-Host "Please run as Administrator (right-click setup-printers.bat > Run as administrator)." -ForegroundColor Red
  Stop-Transcript | Out-Null; exit 1
}

if (-not $Remove) {
  Set-Content -Path $flag -Value (Get-Date) -ErrorAction SilentlyContinue
  Write-Host ""
  Write-Host "=================================================================" -ForegroundColor Cyan
  Write-Host "  printsrv printer setup for this PC" -ForegroundColor Cyan
  Write-Host "=================================================================" -ForegroundColor Cyan
  Write-Host "  What happens (1-3 minutes):"
  Write-Host "    - an old or unfinished printsrv setup is cleaned out (if any)"
  Write-Host "    - the print server is found and your print login is checked"
  Write-Host "    - the printers are added for every user of this PC"
  Write-Host "    - the default printer and the scan drive (${ScanDrive}:) are set"
  Write-Host "  What you do:"
  Write-Host "    - if asked, type the printsrv USERNAME and PASSWORD from the dashboard (Users page)"
  Write-Host "    - do not close this window; do not click into it while it works"
  Write-Host "  Printers: $((@($Queues) + @($IppQueues)) -join ', ')"
  Write-Host "=================================================================" -ForegroundColor Cyan
}

# --- Clean out an old / unfinished setup ---------------------------------------
function Test-IsPrintsrv([string]$text) {
  if (-not $text) { return $false }
  foreach ($h in @($Server, "$Server.local", $ServerIP) | Where-Object { $_ } | Select-Object -Unique) {
    if ($text -match ('(^|[\\/,@])' + [regex]::Escape($h) + '([\\/,:]|$)')) { return $true }
  }
  return ($text -like '*(printsrv)')
}
if (($Reset -or $unfinished) -and -not $Remove) {
  if ($Reset) { Say-Step "Reset: removing the old printsrv setup on this PC" }
  else        { Say-Step "The last setup on this PC did not finish - cleaning up its leftovers first" }

  # Stuck print jobs (they also make removing a printer hang)
  Stop-Service -Name Spooler -Force -ErrorAction SilentlyContinue
  Get-ChildItem "$env:SystemRoot\System32\spool\PRINTERS" -File -ErrorAction SilentlyContinue |
    Remove-Item -Force -ErrorAction SilentlyContinue
  Start-Service -Name Spooler
  Start-Sleep -Seconds 2
  Say-OK "print spooler emptied (stuck jobs removed)"

  # Printer connections for all users (printui /ga) - also the half-added ones
  $connKey = "HKLM:\SYSTEM\CurrentControlSet\Control\Print\Connections"
  foreach ($k in @(Get-ChildItem $connKey -ErrorAction SilentlyContinue)) {
    $parts = $k.PSChildName -split ','        # ",,server,QUEUE"
    if ($parts.Count -ge 4 -and (Test-IsPrintsrv "\\$($parts[2])\")) {
      $unc = "\\$($parts[2])\$($parts[3])"
      & rundll32.exe printui.dll,PrintUIEntry /gd /n"$unc" /q
      Say-OK "removed connection for all users: $unc"
    }
  }
  # Printers of this user and local IPP printers that point to printsrv
  foreach ($pr in @(Get-Printer -ErrorAction SilentlyContinue)) {
    if ((Test-IsPrintsrv $pr.Name) -or (Test-IsPrintsrv $pr.PortName) -or (Test-IsPrintsrv $pr.ComputerName)) {
      try { Remove-Printer -Name $pr.Name -ErrorAction Stop; Say-OK "removed printer: $($pr.Name)" }
      catch { Say-Warn "could not remove $($pr.Name): $($_.Exception.Message)" }
    }
  }
  # Their ports
  foreach ($pt in @(Get-PrinterPort -ErrorAction SilentlyContinue | Where-Object { Test-IsPrintsrv $_.Name })) {
    try { Remove-PrinterPort -Name $pt.Name -ErrorAction Stop; Say-OK "removed port: $($pt.Name)" } catch { }
  }
  # Old saved logins (a wrong saved password makes every printer ask or fail) - asked again below
  foreach ($h in @($Server, "$Server.local", $ServerIP) | Where-Object { $_ } | Select-Object -Unique) {
    & cmd.exe /c "cmdkey /delete:$h >nul 2>&1"
    if ($LASTEXITCODE -eq 0) { Say-OK "removed old saved login for $h" }
  }
  # Open connections with old credentials (Windows error 1219)
  foreach ($m in @(Get-SmbMapping -ErrorAction SilentlyContinue | Where-Object { Test-IsPrintsrv $_.RemotePath })) {
    try { Remove-SmbMapping -RemotePath $m.RemotePath -Force -ErrorAction Stop } catch { }
  }
  Say-OK "old printsrv setup removed - setting up fresh"
}

# --- Find the server --------------------------------------------------------
Say-Step "Finding the print server"
$target = $null
try {
  $addr = [System.Net.Dns]::GetHostAddresses($Server) | Where-Object { $_.AddressFamily -eq 'InterNetwork' } | Select-Object -First 1
  if ($addr -and (Test-Port $Server 445)) { $target = $Server; Say-OK "$Server = $addr" }
} catch { }
if (-not $target) {
  Say-Warn "Name '$Server' does not resolve or does not answer. Trying the IP $ServerIP ..."
  if (Test-Port $ServerIP 445) { $target = $ServerIP; Say-OK "using $ServerIP" }
  else { Say-Fail "Print server not reachable on $Server or $ServerIP (port 445)."; Stop-Transcript | Out-Null; exit 1 }
}

# --- Remove mode ------------------------------------------------------------
if ($Remove) {
  Say-Step "Removing printsrv printers"
  foreach ($q in $Queues) {
    foreach ($h in @($Server, $ServerIP)) {
      & rundll32.exe printui.dll,PrintUIEntry /gd /n"\\$h\$q" /q
      Remove-Printer -Name "\\$h\$q" -ErrorAction SilentlyContinue
    }
    Say-OK "removed \\...\$q (if it was there)"
  }
  foreach ($q in $IppQueues) {
    Remove-Printer -Name "$q (printsrv)" -ErrorAction SilentlyContinue
    Say-OK "removed $q (printsrv) (if it was there)"
  }
  Remove-Item -Path "HKLM:\SOFTWARE\Microsoft\Active Setup\Installed Components\VCL-ScanDrive" -Recurse -ErrorAction SilentlyContinue
  if ($ScanDrive) {
    $map = Get-ItemProperty -Path "HKCU:\Network\$ScanDrive" -ErrorAction SilentlyContinue
    if ($map -and $map.RemotePath -match '\\scan$') {
      & cmd.exe /c "net use ${ScanDrive}: /delete /y >nul 2>&1"
      Remove-Item -Path "HKCU:\Network\$ScanDrive" -Recurse -ErrorAction SilentlyContinue
      Say-OK "removed drive ${ScanDrive}: for this user"
    }
  }
  Say-OK "new logins no longer get the scan drive (other users who have it: net use ${ScanDrive}: /delete)"
  Restart-Service -Name Spooler -Force
  Say-OK "spooler restarted"
  Stop-Transcript | Out-Null; exit 0
}

# --- Existing setup: report it and remove duplicates ---------------------------
# Running setup again is safe. A printer added once by name and once by IP would show twice,
# so the other form is always removed and only \\$target\... is kept.
Say-Step "Checking what is already set up"
$other = if ($target -eq $Server) { $ServerIP } else { $Server }
$existing = @(Get-Printer -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
$found = 0
foreach ($q in $Queues) {
  if ($existing -contains "\\$target\$q") { Say-OK "already set up: \\$target\$q"; $found++ }
  & rundll32.exe printui.dll,PrintUIEntry /gd /n"\\$other\$q" /q
  if ($existing -contains "\\$other\$q") {
    Remove-Printer -Name "\\$other\$q" -ErrorAction SilentlyContinue
    Say-Warn "removed duplicate \\$other\$q (keeping \\$target\$q)"
  }
}
foreach ($q in $IppQueues) {
  if ($existing -contains "$q (printsrv)") { Say-OK "already set up: $q (printsrv)"; $found++ }
}
# Printers removed on the dashboard: only when the list came from the server (printers.csv)
if ($rows) {
  foreach ($n in $existing) {
    $q = $null
    if ($n -match '^\\\\([^\\]+)\\(.+)$' -and @($Server, $ServerIP) -contains $Matches[1]) { $q = $Matches[2]; $keep = $Queues -contains $q }
    elseif ($n -match '^(.+) \(printsrv\)$') { $q = $Matches[1]; $keep = $IppQueues -contains $q }
    if ($q -and -not $keep) {
      & rundll32.exe printui.dll,PrintUIEntry /gd /n"$n" /q
      Remove-Printer -Name $n -ErrorAction SilentlyContinue
      Say-Warn "removed $n (no longer on printsrv)"
    }
  }
}
if ($found -eq 0) { Say-OK "nothing set up yet - new installation" }
else { Say-OK "existing printers are kept and checked again (no duplicates are added)" }

# --- Saved password (Microsoft-account users) --------------------------------
if ($User) {
  Say-Step "Saving printsrv login for $User"
  if (-not $Pass) { $sec = Read-Host "Password for $User on printsrv" -AsSecureString
    $Pass = [Runtime.InteropServices.Marshal]::PtrToStringAuto([Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec)) }
  foreach ($h in @($Server, $ServerIP)) {
    & cmdkey.exe /add:$h /user:"$Server\$User" /pass:$Pass | Out-Null
    if ($LASTEXITCODE -eq 0) { Say-OK "saved login for $h" } else { Say-Fail "cmdkey failed for $h" }
  }
  $Pass = $null
}

# --- Login to the server ------------------------------------------------------
# Printing works without a password prompt only if this Windows user can log in to printsrv:
# same username + password as on printsrv, or a saved login (Microsoft account / PIN users).
# Test it now and, if needed, ask once and save it - instead of failing at "Checking each printer".
# "net use" runs hidden, with no keyboard and a time limit: when the login is refused it
# would otherwise ask "Enter the user name for ..." invisibly and the setup looks stuck.
function Invoke-NetUse([string]$NetArgs, [int]$Seconds = 20) {
  $psi = New-Object System.Diagnostics.ProcessStartInfo "net.exe", $NetArgs
  $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
  $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true
  $proc = [System.Diagnostics.Process]::Start($psi)
  $proc.StandardInput.Close()
  if (-not $proc.WaitForExit($Seconds * 1000)) { try { $proc.Kill() } catch { }; return 999 }
  return $proc.ExitCode
}
function Test-ServerLogin {
  [void](Invoke-NetUse "use \\$target\IPC$ /delete /y")
  $okLogin = ((Invoke-NetUse "use \\$target\IPC$ /persistent:no") -eq 0)
  [void](Invoke-NetUse "use \\$target\IPC$ /delete /y")
  return $okLogin
}
Say-Step "Login to $Server for Windows user $env:USERNAME"
Write-Host "  ...   testing the login (max. 20 seconds)"
if (Test-ServerLogin) {
  Say-OK "this Windows user can log in to $Server"
} else {
  Write-Host "  This Windows user has no login on $Server yet." -ForegroundColor Yellow
  Write-Host "  Type the username and password made on the dashboard (Users page) for this person." -ForegroundColor Yellow
  for ($try = 1; $try -le 3; $try++) {
    $u = (Read-Host "  printsrv username").Trim()
    if (-not $u) { continue }
    $sec = Read-Host "  password (not shown)" -AsSecureString
    $p = [Runtime.InteropServices.Marshal]::PtrToStringAuto([Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec))
    foreach ($h in @($Server, $ServerIP) | Select-Object -Unique) {
      & cmdkey.exe /add:$h /user:"$Server\$u" /pass:$p | Out-Null
    }
    $p = $null
    if (Test-ServerLogin) { Say-OK "login saved for $u - Windows will not ask again"; break }
    Write-Host "  Wrong username or password, try again." -ForegroundColor Red
    foreach ($h in @($Server, $ServerIP) | Select-Object -Unique) { & cmdkey.exe /delete:$h | Out-Null }
  }
  if (-not (Test-ServerLogin)) {
    Say-Fail "no working login for $Server. Add this person on the dashboard (Users), then run setup again."
    Stop-Transcript | Out-Null; exit 1
  }
}

# --- Point and Print policy -----------------------------------------------
Say-Step "Point and Print policy (drivers only from $Server)"
$pp = "HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Printers\PointAndPrint"
New-Item -Path $pp -Force | Out-Null
$serverList = "$Server;$Server.local;$ServerIP"
$values = @{
  Restricted                                  = 1
  TrustedServers                              = 1
  InForest                                    = 0
  NoWarningNoElevationOnInstall               = 1
  UpdatePromptSettings                        = 2
  RestrictDriverInstallationToAdministrators = 0
}
foreach ($k in $values.Keys) { New-ItemProperty -Path $pp -Name $k -Value $values[$k] -PropertyType DWord -Force | Out-Null }
New-ItemProperty -Path $pp -Name ServerList -Value $serverList -PropertyType String -Force | Out-Null
Say-OK "TrustedServers=1, ServerList=$serverList, RestrictDriverInstallationToAdministrators=0"

# Samba cannot render jobs for the client ("render on server" gives error 0x000006d1).
New-ItemProperty -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Printers" -Name ForceCSREMFDespooling -Value 0 -PropertyType DWord -Force | Out-Null
Say-OK "ForceCSREMFDespooling=0 (avoids error 0x000006d1 with Samba)"

# Windows 11 22H2+ uses RPC over TCP for printing; Samba needs named pipes.
$rpc = "HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Printers\RPC"
New-Item -Path $rpc -Force | Out-Null
New-ItemProperty -Path $rpc -Name RpcUseNamedPipeProtocol -Value 1 -PropertyType DWord -Force | Out-Null
Say-OK "RpcUseNamedPipeProtocol=1 (needed for Samba on Windows 11)"

# --- Spooler: starts with Windows, restarts itself if it stops -----------------
# ("Manual" = every printer shows "Not connected" after a restart)
Set-Service -Name Spooler -StartupType Automatic
& sc.exe failure spooler reset= 86400 actions= restart/5000/restart/10000/restart/30000 | Out-Null
Say-OK "print spooler starts automatically"

# --- Spooler restart so the policy is active ---------------------------------
Restart-Service -Name Spooler -Force
Start-Sleep -Seconds 2

# --- Add printers for all users ---------------------------------------------
Say-Step "Adding printers for all users of this PC"
foreach ($q in $Queues) {
  $unc = "\\$target\$q"
  & rundll32.exe printui.dll,PrintUIEntry /ga /n"$unc" /q
  Start-Sleep -Seconds 1
  Say-OK "requested $unc"
}

Say-Step "Restarting the print spooler"
Restart-Service -Name Spooler -Force
Start-Sleep -Seconds 5
Say-OK "spooler restarted"

# Also connect for the current user now (downloads the driver immediately, shows errors).
Say-Step "Checking each printer"
foreach ($q in $Queues) {
  $unc = "\\$target\$q"
  try {
    if (-not (Get-Printer -Name $unc -ErrorAction SilentlyContinue)) { Add-Printer -ConnectionName $unc }
    $p = Get-Printer -Name $unc
    Say-OK "$unc  (driver: $($p.DriverName))"
  } catch {
    Say-Fail "$unc : $($_.Exception.Message)"
  }
}

# IPP printers: a local printer for all users, Windows' own driver, no download needed.
foreach ($q in $IppQueues) {
  $name = "$q (printsrv)"
  $url  = "http://$target`:631/printers/$q"
  Write-Host "  ...   adding $name (Windows driver, can take up to a minute)"
  try {
    if (-not (Get-Printer -Name $name -ErrorAction SilentlyContinue)) {
      try { Add-Printer -Name $name -IppURL $url }
      catch {
        # "already exists": an earlier run was still adding it, or Windows added it under another
        # name (same IPP address). Wait for it / give it our name instead of failing.
        Start-Sleep -Seconds 5
        if (-not (Get-Printer -Name $name -ErrorAction SilentlyContinue)) {
          $same = Get-Printer -ErrorAction SilentlyContinue |
            Where-Object { $_.PortName -eq $url -or $_.PortName -like "*/printers/$q" } | Select-Object -First 1
          if ($same) { Rename-Printer -Name $same.Name -NewName $name; Say-Warn "renamed '$($same.Name)' to '$name'" }
          else { throw }
        }
      }
    }
    $p = Get-Printer -Name $name
    Say-OK "$name  ($url, driver: $($p.DriverName))"
  } catch {
    Say-Fail "$name : $($_.Exception.Message)"
  }
}

# --- Default printer --------------------------------------------------------
if ($Default) {
Say-Step "Default printer = $Default"
$defUnc = "\\$target\$Default"
# Stop Windows from changing the default automatically (current user)
New-ItemProperty -Path "HKCU:\Software\Microsoft\Windows NT\CurrentVersion\Windows" -Name LegacyDefaultPrinterMode -Value 1 -PropertyType DWord -Force | Out-Null
try {
  $wp = Get-CimInstance Win32_Printer | Where-Object { $_.Name -eq $defUnc }
  if ($wp) { Invoke-CimMethod -InputObject $wp -MethodName SetDefaultPrinter | Out-Null; Say-OK "default for current user" }
  else { Say-Warn "$defUnc not found yet; it becomes default at next login" }
} catch { Say-Warn "could not set default now: $($_.Exception.Message)" }

# Every other user: Active Setup runs once at their next login
$as = "HKLM:\SOFTWARE\Microsoft\Active Setup\Installed Components\VCL-DefaultPrinter"
New-Item -Path $as -Force | Out-Null
$stub = "cmd /c reg add `"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Windows`" /v LegacyDefaultPrinterMode /t REG_DWORD /d 1 /f & rundll32 printui.dll,PrintUIEntry /y /n `"$defUnc`" /q"
Set-ItemProperty -Path $as -Name "(default)" -Value "VCL default printer"
Set-ItemProperty -Path $as -Name StubPath -Value $stub
Set-ItemProperty -Path $as -Name Version -Value ("{0:yyyy,MMdd,HHmm,0}" -f (Get-Date))
Say-OK "other users get $Default as default at their next login"
}

# --- Scan drive -------------------------------------------------------------
if ($ScanDrive) {
  $unc = "\\$target\scan"
  Say-Step "Scan folder: drive ${ScanDrive}: = $unc"
  # Active Setup runs once per user at login. It only writes a remembered network drive
  # (HKCU\Network\<letter>), no "net use", so a missing password can never block the login.
  # Windows connects it with the user's Windows password or the login saved by save-login.bat.
  $nk  = "HKCU\Network\$ScanDrive"
  $stub = "cmd /c reg query $nk >nul 2>&1 || (" +
          "reg add $nk /v RemotePath /d `"$unc`" /f & " +
          "reg add $nk /v UserName /d `"`" /f & " +
          "reg add $nk /v ProviderName /d `"Microsoft Windows Network`" /f & " +
          "reg add $nk /v ProviderType /t REG_DWORD /d 0x20000 /f & " +
          "reg add $nk /v ConnectionType /t REG_DWORD /d 1 /f & " +
          "reg add $nk /v DeferFlags /t REG_DWORD /d 4 /f)"
  $as = "HKLM:\SOFTWARE\Microsoft\Active Setup\Installed Components\VCL-ScanDrive"
  New-Item -Path $as -Force | Out-Null
  Set-ItemProperty -Path $as -Name "(default)" -Value "VCL scan drive"
  Set-ItemProperty -Path $as -Name StubPath -Value $stub
  Set-ItemProperty -Path $as -Name Version -Value ("{0:yyyy,MMdd,HHmm,0}" -f (Get-Date))
  Say-OK "every user gets ${ScanDrive}: = $unc after signing out and in again"
}

# --- Print problem reports + hourly self-repair (docs/print-reports.md) -------------
$agent = Join-Path $PSScriptRoot "printsrv-agent.ps1"
if (Test-Path $agent) {
  Say-Step "Print problem reports and self-repair (background check)"
  & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $agent -Install | ForEach-Object { Write-Host "  $_" }
}

# --- Result -----------------------------------------------------------------
Write-Host ""
Remove-Item -Path $flag -ErrorAction SilentlyContinue
if ($failures -eq 0) {
  Write-Host "SUCCESS - all printers are set up." -ForegroundColor Green
  Write-Host ""
  Write-Host "Next:" -ForegroundColor Cyan
  Write-Host "  1. Print a test page: Settings > Bluetooth & devices > Printers > (printer) > Print test page."
  Write-Host "  2. Sign out of Windows and in again: drive ${ScanDrive}: shows the scan folder."
  Write-Host "  3. Any time later: double-click check-printers.bat - it shows ALL OK or what is wrong."
} else {
  Write-Host "FINISHED WITH $failures PROBLEM(S). See the log: $Log" -ForegroundColor Red
  Write-Host "Fix: run setup-printers.bat again (it cleans up and retries). Still failing?" -ForegroundColor Yellow
  Write-Host "     Double-click reset-printers.bat, or send a photo of this window to the IT person." -ForegroundColor Yellow
  Write-Host "Tip: if Windows asks for a password, the user's Windows password must match the one on printsrv," -ForegroundColor Yellow
  Write-Host "     or run: setup-printers.bat -User <name> -Pass <password>" -ForegroundColor Yellow
}
Write-Host "Log file: $Log"
Stop-Transcript | Out-Null
exit $failures
