<#
.SYNOPSIS
  printsrv helper on each Windows PC: print problem reports for IT, self-repair of the print
  settings, and a notice when a new scan arrives. Installed by printsrv-setup.exe (or
  setup-printers.bat) into C:\ProgramData\VCL-Printers\agent, next to site.ini.

  -Report      Start menu "Printing problem - send report to IT": collects, uploads, shows it.
  -Auto        task, signed-in user (at sign-in, hourly, after a print error): uploads a report
               only when it finds a problem, at most once an hour.
  -Repair      task, SYSTEM (at startup, hourly, after a print error): puts the printsrv print
               settings back if something removed them (e.g. an Intune policy), starts the
               spooler; sends a report when it had to fix something.
  -WatchScans  task, signed-in user (at sign-in): notice when a new scan lands in
               \\server\scan\users\<printsrv user>.
  -App         Start menu / desktop "Printers and scans": sign in, install printers, S:, my scans.
  -Backup      task, SYSTEM (keeps running): while the server is down, adds the backup printer
               that prints straight to the copier; removes it and sends its pages afterwards.
               Also asks the server every hour for a new version of this script.
  -ApplyUpdate task, SYSTEM, started by -Backup: installs the new version, goes back if it does not run.
  -Install     administrator: registers the tasks and the Start menu / desktop shortcuts.
  Docs: docs/print-reports.md, docs/scanning.md, docs/backup-printer.md and docs/pc-updates.md in the project.
#>
param([switch]$Report, [switch]$Auto, [switch]$Repair, [switch]$WatchScans, [switch]$App, [switch]$Backup, [switch]$ApplyUpdate, [switch]$Install)

$ErrorActionPreference = 'Continue'
$Dir = $PSScriptRoot
$Server = 'printsrv'; $ServerIP = ''; $Port = 8631; $Cert = ''
$ini = Join-Path $Dir 'site.ini'
if (Test-Path $ini) {
  foreach ($line in Get-Content $ini) {
    if ($line -match '^\s*server\s*=\s*([A-Za-z0-9.-]+)\s*$') { $Server = $Matches[1] }
    if ($line -match '^\s*ip\s*=\s*([0-9.]+)\s*$') { $ServerIP = $Matches[1] }
    if ($line -match '^\s*dashboard_port\s*=\s*(\d+)\s*$') { $Port = [int]$Matches[1] }
    if ($line -match '^\s*cert_sha256\s*=\s*([0-9A-Fa-f]{64})\s*$') { $Cert = $Matches[1].ToUpper() }
  }
}
$Hosts = @($Server, "$Server.local") + @($ServerIP | Where-Object { $_ })
$RepairLog = Join-Path $Dir 'repair.log'

function Test-Port($h, $p) {
  $c = New-Object System.Net.Sockets.TcpClient
  try { return ($c.ConnectAsync($h, $p).Wait(3000) -and $c.Connected) } catch { return $false } finally { $c.Close() }
}
function Clip([string]$s, [int]$n = 300) { $s = ($s -replace '\s+', ' ').Trim(); if ($s.Length -gt $n) { $s.Substring(0, $n) + '...' } else { $s } }

# ---------------------------------------------------------------- print settings printsrv needs
# Same values as printsrv-setup.exe (set_policy) and setup-printers.ps1.
function Get-WantedPolicy {
  $pp = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Printers\PointAndPrint'
  @(
    @($pp, 'Restricted', 1), @($pp, 'TrustedServers', 1), @($pp, 'InForest', 0),
    @($pp, 'NoWarningNoElevationOnInstall', 1), @($pp, 'UpdatePromptSettings', 2),
    @($pp, 'RestrictDriverInstallationToAdministrators', 0),
    @($pp, 'ServerList', "$Server;$Server.local;$(if ($ServerIP) { $ServerIP } else { $Server })"),
    @('HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Printers', 'ForceCSREMFDespooling', 0),
    @('HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Printers\RPC', 'RpcUseNamedPipeProtocol', 1)
  )
}
function Get-PolicyDiff {
  foreach ($w in Get-WantedPolicy) {
    $have = (Get-ItemProperty -Path $w[0] -Name $w[1] -ErrorAction SilentlyContinue).($w[1])
    if ("$have" -ne "$($w[2])") { [pscustomobject]@{ Path = $w[0]; Name = $w[1]; Want = $w[2]; Have = $(if ($null -eq $have) { '(missing)' } else { "$have" }) } }
  }
}

# ---------------------------------------------------------------- report
function New-PcReport([string]$Mode) {
  $sb = New-Object System.Text.StringBuilder
  $problems = New-Object System.Collections.Generic.List[string]
  function Add([string]$t) { [void]$sb.AppendLine($t) }
  function Section([string]$t) { [void]$sb.AppendLine(''); [void]$sb.AppendLine("== $t") }
  $system = ([Security.Principal.WindowsIdentity]::GetCurrent().IsSystem)

  $os = Get-CimInstance Win32_OperatingSystem -ErrorAction SilentlyContinue
  $ubr = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction SilentlyContinue).UBR
  $console = (Get-CimInstance Win32_ComputerSystem -ErrorAction SilentlyContinue).UserName
  $upn = if ($system) { '' } else { (& whoami.exe /upn 2>$null) -join '' }
  $ds = (& dsregcmd.exe /status 2>$null) -join "`n"
  $join = @()
  foreach ($k in 'AzureAdJoined', 'DomainJoined', 'WorkplaceJoined', 'EnterpriseJoined') {
    if ($ds -match "$k\s*:\s*YES") { $join += $k }
  }
  $joinText = if ($join) { $join -join ', ' } else { 'not joined (local accounts)' }
  $tenant = if ($ds -match 'TenantName\s*:\s*(.+)') { $Matches[1].Trim() } else { '' }
  $prt = if ($ds -match 'AzureAdPrt\s*:\s*(\w+)') { $Matches[1] } else { '' }
  $mdm = @(Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Enrollments' -ErrorAction SilentlyContinue |
           ForEach-Object { Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue } |
           Where-Object { $_.ProviderID -eq 'MS DM Server' -and $_.EnrollmentState -eq 1 }).Count -gt 0

  Add "printsrv PC report ($Mode) - $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
  Add "PC:          $env:COMPUTERNAME"
  Add "Run as:      $(if ($system) { 'SYSTEM (background check)' } else { "$env:USERDOMAIN\$env:USERNAME" })"
  Add "Signed in:   $console"
  if ($upn) { Add "UPN:         $upn" }
  Add "Windows:     $($os.Caption) $($os.Version).$ubr"
  Add "Joined:      $joinText$(if ($tenant) { " (tenant $tenant)" })$(if ($prt) { ", Entra sign-in token (PRT): $prt" })"
  Add "Intune/MDM:  $(if ($mdm) { 'yes - Intune policies can change the print settings below' } else { 'no' })"

  Section 'Server'
  $nameOk = Test-Port $Server 445
  $ipOk = if ($ServerIP) { Test-Port $ServerIP 445 } else { $false }
  $resolved = try { ([System.Net.Dns]::GetHostAddresses($Server) | ForEach-Object { $_.IPAddressToString }) -join ', ' } catch { 'NOT FOUND' }
  Add "name $Server -> $resolved"
  Add "file/print port 445: by name $(if ($nameOk) { 'OK' } else { 'NO' }), by IP $ServerIP $(if ($ipOk) { 'OK' } else { 'NO' })"
  $p631 = Test-Port $(if ($ipOk) { $ServerIP } else { $Server }) 631
  Add "IPP port 631: $(if ($p631) { 'OK' } else { 'NO' })"
  if (-not $nameOk -and -not $ipOk) { $problems.Add('server not reachable (PC not in the office network?)') }
  elseif (-not $nameOk) { $problems.Add("the name $Server does not work on this PC (IP works) - name lookup (LLMNR/NetBIOS off?)") }
  $target = if ($nameOk) { $Server } else { $ServerIP }

  if (-not $system) {
    Section 'printsrv login of this Windows user'
    foreach ($h in $Hosts) {
      $u = ((& cmdkey.exe "/list:$h" 2>$null) | Where-Object { $_ -match '^\s*User:' }) -join ' '
      Add "saved login for ${h}: $(if ($u) { ($u -replace '^\s*User:\s*', '') } else { '(none)' })"
    }
    if ($nameOk -or $ipOk) {
      $loginOk = Test-Path "\\$target\scan" -ErrorAction SilentlyContinue
      Add "login test (\\$target\scan): $(if ($loginOk) { 'OK' } else { 'FAILED' })"
      if (-not $loginOk) { $problems.Add("this Windows user cannot log in to $target (no or wrong saved printsrv login)") }
    }
    try {
      Get-SmbConnection -ErrorAction Stop | Where-Object { $Hosts -contains $_.ServerName } |
        ForEach-Object { Add "SMB session: \\$($_.ServerName)\$($_.ShareName) as $($_.UserName), dialect $($_.Dialect)" }
    } catch { }
  }

  Section 'Printers'
  $printers = @(Get-Printer -ErrorAction SilentlyContinue | Where-Object {
      $n = $_.Name; $pn = $_.PortName
      @($Hosts | Where-Object { $n -like "\\$_\*" -or $pn -like "*//$_`:*" -or $pn -like "*//$_/*" }).Count -gt 0 -or $n -like '*(printsrv)' })
  if (-not $printers) { Add '(no printsrv printers on this PC)'; $problems.Add('no printsrv printers on this PC') }
  $now = Get-Date
  foreach ($p in $printers) {
    Add "$($p.Name)  [$($p.PrinterStatus)]  driver: $($p.DriverName)  port: $($p.PortName)"
    foreach ($j in @(Get-PrintJob -PrinterObject $p -ErrorAction SilentlyContinue)) {
      $age = [int]($now - $j.SubmittedTime).TotalMinutes
      Add "   job $($j.Id): '$(Clip $j.DocumentName 60)' by $($j.UserName), $($j.JobStatus), $age min old, $($j.Size) bytes"
      if ($age -ge 3) { $problems.Add("job stuck for $age min on $($p.Name) ($($j.JobStatus))") }
    }
  }
  $spool = Join-Path $env:SystemRoot 'System32\spool\PRINTERS'
  $files = @(Get-ChildItem $spool -Filter *.SPL -ErrorAction SilentlyContinue)
  if ($files) {
    Add "local spool folder: $($files.Count) job file(s), oldest $([int]($now - ($files | Sort-Object LastWriteTime | Select-Object -First 1).LastWriteTime).TotalMinutes) min"
    if (@($files | Where-Object { ($now - $_.LastWriteTime).TotalMinutes -ge 5 }).Count) { $problems.Add('job files stuck in the local spool folder') }
  } elseif ($system) { Add 'local spool folder: empty' }
  $sp = Get-Service Spooler -ErrorAction SilentlyContinue
  Add "spooler: $($sp.Status), start $($sp.StartType)"
  if ($sp.Status -ne 'Running') { $problems.Add('print spooler not running') }

  Section 'Print settings printsrv needs (registry policies)'
  $diff = @(Get-PolicyDiff)
  if ($diff) {
    foreach ($d in $diff) { Add "WRONG $($d.Name) = $($d.Have) (needs $($d.Want))  [$($d.Path -replace 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\', '')]" }
    $problems.Add("print settings changed or removed: $(($diff | ForEach-Object { $_.Name }) -join ', ')")
  } else { Add 'all OK' }
  $rpcKey = Get-ItemProperty 'HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Printers\RPC' -ErrorAction SilentlyContinue
  if ($rpcKey) { Add "RPC key: $(($rpcKey.PSObject.Properties | Where-Object { $_.Name -notlike 'PS*' } | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ', ')" }
  $pm = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\PolicyManager\current\device\Printers' -ErrorAction SilentlyContinue
  if ($pm) { Add "Intune printer policies: $(Clip (($pm.PSObject.Properties | Where-Object { $_.Name -notlike 'PS*' } | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ', ') 600)" }
  if (Test-Path $RepairLog) {
    $rl = @(Get-Content $RepairLog -Tail 8 -ErrorAction SilentlyContinue)
    if ($rl) { Add 'last repairs by the background check:'; $rl | ForEach-Object { Add "   $_" } }
  }

  Section 'Network and security settings'
  $llmnr = (Get-ItemProperty 'HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\DNSClient' -Name EnableMulticast -ErrorAction SilentlyContinue).EnableMulticast
  Add "LLMNR (name lookup without DNS): $(if ($llmnr -eq 0) { 'OFF by policy' } else { 'on' })"
  $nb = @(Get-CimInstance Win32_NetworkAdapterConfiguration -Filter 'IPEnabled=TRUE' -ErrorAction SilentlyContinue |
          ForEach-Object { "$($_.Description): $(switch ($_.TcpipNetbiosOptions) { 0 {'default'} 1 {'on'} 2 {'OFF'} default {'?'} })" })
  Add "NetBIOS: $($nb -join '; ')"
  $ws = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\LanmanWorkstation\Parameters' -ErrorAction SilentlyContinue
  Add "SMB client: RequireSecuritySignature=$($ws.RequireSecuritySignature), AllowInsecureGuestAuth=$($ws.AllowInsecureGuestAuth)"
  $lm = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Lsa' -ErrorAction SilentlyContinue).LmCompatibilityLevel
  Add "LmCompatibilityLevel: $(if ($null -eq $lm) { '(default)' } else { $lm })"
  $dg = Get-CimInstance -Namespace root\Microsoft\Windows\DeviceGuard -ClassName Win32_DeviceGuard -ErrorAction SilentlyContinue
  Add "Credential Guard: $(if ($dg -and $dg.SecurityServicesRunning -contains 1) { 'running' } else { 'off' })"

  Section 'Windows events (last 48 hours)'
  $since = (Get-Date).AddHours(-48)
  $hostRe = ($Hosts | ForEach-Object { [regex]::Escape($_) }) -join '|'
  foreach ($log in 'Microsoft-Windows-PrintService/Admin', 'Microsoft-Windows-PrintService/Operational',
                   'Microsoft-Windows-SMBClient/Security', 'Microsoft-Windows-SMBClient/Connectivity') {
    $ev = @(Get-WinEvent -FilterHashtable @{ LogName = $log; Level = 1, 2, 3; StartTime = $since } -MaxEvents 200 -ErrorAction SilentlyContinue)
    if ($log -like '*SMBClient*') { $ev = @($ev | Where-Object { $_.Message -match $hostRe }) }
    Add "$log : $($ev.Count) warning(s)/error(s)"
    $ev | Select-Object -First 15 | ForEach-Object { Add "   $($_.TimeCreated.ToString('MM-dd HH:mm')) id $($_.Id): $(Clip $_.Message 260)" }
  }

  $summary = if ($problems.Count) { ($problems | Select-Object -Unique) } else { @() }
  [pscustomobject]@{
    Text = "PROBLEMS: $(if ($summary) { $summary -join ' | ' } else { 'none found' })`r`n`r`n" + $sb.ToString()
    Problems = @($summary); Target = $target; Joined = $joinText; Upn = $upn; Mdm = $mdm
    Reachable = ($nameOk -or $ipOk)
  }
}

# ---------------------------------------------------------------- upload to the dashboard
# POST ($Json given) or GET a dashboard API path; the certificate must match site.ini.
function Invoke-Dashboard([string]$Target, [string]$Path, [string]$Json) {
  $url = "https://${Target}:$Port$Path"
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
  $pinned = $false
  if ($Cert) {
    try {
      if (-not ('PrintsrvPin' -as [type])) {
        Add-Type -TypeDefinition @'
using System.Net; using System.Security.Cryptography;
public static class PrintsrvPin {
  public static string Hash;
  public static void Use() {
    ServicePointManager.ServerCertificateValidationCallback = (s, c, ch, e) => {
      using (var sha = SHA256.Create()) {
        return System.BitConverter.ToString(sha.ComputeHash(c.GetRawCertData())).Replace("-", "") == Hash;
      }
    };
  }
}
'@
      }
      [PrintsrvPin]::Hash = $Cert; [PrintsrvPin]::Use(); $pinned = $true
    } catch { }
  }
  $headers = @{ 'X-Printsrv-Client' = '1' }
  if ($pinned) {
    if (-not $Json) { return Invoke-RestMethod -Uri $url -Headers $headers -TimeoutSec 30 -UseBasicParsing }
    return Invoke-RestMethod -Uri $url -Method Post -Body ([Text.Encoding]::UTF8.GetBytes($Json)) -ContentType 'application/json; charset=utf-8' -Headers $headers -TimeoutSec 30 -UseBasicParsing
  }
  # No certificate pin possible here (old site.ini, or PowerShell limited by policy): curl.
  if (-not $Json) { return (& curl.exe -sk --max-time 30 -H 'X-Printsrv-Client: 1' $url) | ConvertFrom-Json }
  $tmp = [IO.Path]::GetTempFileName(); [IO.File]::WriteAllText($tmp, $Json, (New-Object Text.UTF8Encoding $false))
  $out = & curl.exe -sk --max-time 30 -H 'X-Printsrv-Client: 1' -H 'Content-Type: application/json' --data-binary "@$tmp" $url
  Remove-Item $tmp -Force -ErrorAction SilentlyContinue
  $out | ConvertFrom-Json
}

function Send-PcReport($r, [string]$Mode) {
  if (-not $r.Reachable) { return 'not sent: server not reachable' }
  $body = @{ pc = $env:COMPUTERNAME; user = $(if ([Security.Principal.WindowsIdentity]::GetCurrent().IsSystem) { 'SYSTEM' } else { "$env:USERDOMAIN\$env:USERNAME" })
             upn = $r.Upn; joined = $r.Joined; mdm = [bool]$r.Mdm; mode = $Mode; problems = $r.Problems; text = $r.Text } | ConvertTo-Json -Depth 3
  try {
    $res = Invoke-Dashboard $r.Target '/api/pc-report' $body
    if ($res.ok) { return "sent to the dashboard (report $($res.id))" } else { return "not sent: $($res.error)" }
  } catch { return "not sent: $($_.Exception.Message)" }
}

function Save-Local($r) {
  $dir = if ([Security.Principal.WindowsIdentity]::GetCurrent().IsSystem) { Join-Path $Dir 'reports' } else { Join-Path $env:LOCALAPPDATA 'printsrv-agent' }
  New-Item -ItemType Directory -Path $dir -Force | Out-Null
  Get-ChildItem $dir -Filter 'report-*.txt' | Sort-Object LastWriteTime -Descending | Select-Object -Skip 20 | Remove-Item -Force
  $f = Join-Path $dir "report-$(Get-Date -Format 'yyyyMMdd-HHmmss').txt"
  Set-Content -Path $f -Value $r.Text -Encoding UTF8
  $f
}

# ---------------------------------------------------------------- repair (SYSTEM)
function Invoke-Repair {
  $fixed = @()
  foreach ($d in @(Get-PolicyDiff)) {
    # Only when missing: -Force on an existing key deletes its values and subkeys
    if (-not (Test-Path $d.Path)) { New-Item -Path $d.Path -Force -ErrorAction SilentlyContinue | Out-Null }
    $type = if ($d.Want -is [int]) { 'DWord' } else { 'String' }
    New-ItemProperty -Path $d.Path -Name $d.Name -Value $d.Want -PropertyType $type -Force | Out-Null
    $fixed += "$($d.Name): $($d.Have) -> $($d.Want)"
  }
  $sp = Get-Service Spooler -ErrorAction SilentlyContinue
  if ($sp.StartType -ne 'Automatic') { Set-Service Spooler -StartupType Automatic; $fixed += "spooler start: $($sp.StartType) -> Automatic" }
  if ($fixed) {
    Restart-Service Spooler -Force -ErrorAction SilentlyContinue   # new settings apply to new connections
  } elseif ($sp.Status -ne 'Running') {
    Start-Service Spooler -ErrorAction SilentlyContinue; $fixed += 'spooler was stopped -> started'
  }
  foreach ($f in $fixed) { Add-Content -Path $RepairLog -Value "$(Get-Date -Format 'yyyy-MM-dd HH:mm') $f" -Encoding UTF8 }
  if ((Test-Path $RepairLog) -and (Get-Item $RepairLog).Length -gt 200KB) {
    $keep = Get-Content $RepairLog -Tail 300; Set-Content $RepairLog $keep -Encoding UTF8
  }
  $fixed
}

# ---------------------------------------------------------------- backup printer (SYSTEM)
# While the server is down: "NAME (backup)" prints straight to the copier. Which printers: the
# dashboard (Printers > Edit), kept in backup.json because the server cannot be asked then.
$BackupPort = 'printsrv-backup-'
$BackupConfig = Join-Path $Dir 'backup.json'
$BackupPending = Join-Path $Dir 'backup-since.txt'   # exists = pages still have to be sent
$PrintLog = 'Microsoft-Windows-PrintService/Operational'

# From the registry: Get-Printer can hang on the \\server printers while the server is down.
function Get-BackupPrinter {
  @(Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Print\Printers\*' -ErrorAction SilentlyContinue |
    Where-Object { $_.Port -like "$BackupPort*" })
}

function Update-BackupConfig($Target) {
  try {
    $res = Invoke-Dashboard $Target '/api/pc-setup'
    if (-not $res.ok) { return $false }
    $list = @($res.printers | Where-Object { $_.backup -and $_.device_host -match '^[A-Za-z0-9.-]+$' } |
              ForEach-Object { @{ name = $_.name; driver = $_.windows_driver; host = $_.device_host; port = [int]$_.device_port } })
    Set-Content $BackupConfig (ConvertTo-Json @{ printers = $list }) -Encoding UTF8
    return $true
  } catch { return $false }
}

function Add-BackupPrinter {
  if (-not (Test-Path $BackupConfig)) { return }
  $have = @(Get-BackupPrinter | ForEach-Object { $_.Name })
  foreach ($p in (Get-Content $BackupConfig -Raw | ConvertFrom-Json).printers) {
    $name = "$($p.name) (backup)"; $portName = "$BackupPort$($p.host)"
    if ($have -contains $name) {
      # A copier in deep sleep refuses the print port; SNMP wakes it (like server/cups/acct)
      if (@(Get-PrintJob -PrinterName $name -ErrorAction SilentlyContinue).Count -and -not (Test-Port $p.host $p.port)) {
        $udp = New-Object System.Net.Sockets.UdpClient
        $get = [byte[]](0x30,0x26,2,1,0,4,6,0x70,0x75,0x62,0x6c,0x69,0x63,0xa0,0x19,2,1,1,2,1,0,2,1,0,0x30,0x0e,0x30,0x0c,6,8,0x2b,6,1,2,1,1,3,0,5,0)
        try { [void]$udp.Send($get, $get.Length, $p.host, 161) } catch { } finally { $udp.Close() }
      }
      continue
    }
    # The copier answers = this PC is in the office and the copier has power
    if (-not (Test-Port $p.host $p.port) -and -not (Test-Connection $p.host -Count 1 -Quiet -ErrorAction SilentlyContinue)) { continue }
    try {
      & wevtutil.exe sl $PrintLog /e:true                 # Windows counts the pages there
      if (-not (Test-Path $BackupPending)) { Set-Content $BackupPending (Get-Date).ToString('o') }
      if (-not (Get-PrinterPort -Name $portName -ErrorAction SilentlyContinue)) { Add-PrinterPort -Name $portName -PrinterHostAddress $p.host -PortNumber $p.port -ErrorAction Stop }
      Add-Printer -Name $name -DriverName $p.driver -PortName $portName -ErrorAction Stop
      Set-PrintConfiguration -PrinterName $name -PaperSize A4 -ErrorAction SilentlyContinue
      Add-Content $RepairLog "$(Get-Date -Format 'yyyy-MM-dd HH:mm') server down: added $name" -Encoding UTF8
    } catch { Add-Content $RepairLog "$(Get-Date -Format 'yyyy-MM-dd HH:mm') server down, could not add ${name}: $($_.Exception.Message)" -Encoding UTF8 }
  }
}

# Server is back. False while something is still printing.
function Remove-BackupPrinter {
  foreach ($p in Get-BackupPrinter) {
    if (@(Get-PrintJob -PrinterName $p.Name -ErrorAction SilentlyContinue).Count) { return $false }
    try {
      Remove-Printer -Name $p.Name -ErrorAction Stop
      Add-Content $RepairLog "$(Get-Date -Format 'yyyy-MM-dd HH:mm') server is back: removed $($p.Name)" -Encoding UTF8
    } catch { return $false }
    Start-Sleep -Seconds 3      # the spooler lets go of the port a moment later
    Remove-PrinterPort -Name $p.Port -ErrorAction SilentlyContinue
  }
  $true
}

# Event 307 = document printed: job, document, user, PC, printer, port, bytes, pages (one copy).
# Event 805 of the same job has the number of copies.
function Send-BackupJobs($Target) {
  $since = [datetime](Get-Content $BackupPending -Raw).Trim()
  $ev = @(Get-WinEvent -FilterHashtable @{ LogName = $PrintLog; Id = 307, 805; StartTime = $since } -Oldest -ErrorAction SilentlyContinue)
  $copies = @{}; $jobs = @()
  foreach ($e in $ev) {
    $v = @($e.Properties | ForEach-Object { $_.Value })
    if ($e.Id -eq 805) { $copies["$($v[0])"] = [Math]::Max(1, [int]$v[7]); continue }
    if ("$($v[5])" -notlike "$BackupPort*") { continue }
    $c = $(if ($copies["$($v[0])"]) { $copies["$($v[0])"] } else { 1 })
    # printsrv user of that Windows user, saved by Watch-Scans
    $u = if ($e.UserId) { (Get-ItemProperty "Registry::HKEY_USERS\$($e.UserId.Value)\Software\printsrv" -ErrorAction SilentlyContinue).PrintUser }
    $jobs += @{ id = "$env:COMPUTERNAME-$($e.TimeCreated.Ticks)-$($v[0])"; time = $e.TimeCreated.ToString('yyyy-MM-ddTHH:mm:sszzz')
                job_id = [int]$v[0]; printer = ("$($v[4])" -replace ' \(backup\)$', ''); user = $(if ($u) { $u } else { "$($v[2])" })
                pages = [int]$v[7] * $c; title = "$($v[1])" }
  }
  if ($jobs) {
    try { $res = Invoke-Dashboard $Target '/api/backup-jobs' (ConvertTo-Json @{ jobs = $jobs } -Depth 3) } catch { return }
    if (-not $res.ok) { return }
  }
  Remove-Item $BackupPending -Force
}

# ---------------------------------------------------------------- update from the server (SYSTEM)
# The certificate of the server is checked (site.ini) and the SHA-256 of the file.
$AgentFile = Join-Path $Dir 'printsrv-agent.ps1'
$NewFile = Join-Path $Dir 'update.ps1'
$PrevFile = Join-Path $Dir 'printsrv-agent.prev.ps1'
$RunsFile = Join-Path $Dir 'update-runs.txt'       # version that last reached the server
$FailedFile = Join-Path $Dir 'update-failed.txt'   # version that did not run here: not tried again
$UpdateTask = 'printsrv-update'

function Read-Line1([string]$Path) { "$(Get-Content $Path -TotalCount 1 -ErrorAction SilentlyContinue)".Trim() }
function Test-Server { $h = $(if ($ServerIP) { $ServerIP } else { $Server }); (Test-Port $h 445) -and (Test-Port $h 631) }

# Same as agent_version() on the server: line endings do not count
function Get-AgentHash([string]$Path) {
  $sha = [Security.Cryptography.SHA256]::Create()
  [BitConverter]::ToString($sha.ComputeHash([byte[]]@([IO.File]::ReadAllBytes($Path) -ne 13))).Replace('-', '').ToLower()
}

# False = the server could not be asked
function Update-Agent([string]$Target, [string]$Mine) {
  try {
    $failed = Read-Line1 $FailedFile
    $res = Invoke-Dashboard $Target '/api/agent-checkin' (ConvertTo-Json @{ pc = $env:COMPUTERNAME; sha = $Mine; failed = $failed })
    if (-not $res.ok) { return $false }
    Set-Content $RunsFile $Mine
    $want = "$($res.update)"
    if ($want -notmatch '^[0-9a-f]{64}$' -or $want -eq $failed -or (Test-Path $BackupPending)) { return $true }
    [IO.File]::WriteAllText($NewFile, (Invoke-Dashboard $Target "/api/agent-file/$want").text, (New-Object Text.UTF8Encoding $false))
    if ((Get-AgentHash $NewFile) -ne $want) { return $false }
    # A task of its own: installing stops this one
    Copy-Item $AgentFile $PrevFile -Force
    $a = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -Argument "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$PrevFile`" -ApplyUpdate"
    $s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    Register-ScheduledTask -TaskPath '\printsrv\' -TaskName $UpdateTask -Action $a -Settings $s -User 'S-1-5-18' -RunLevel Highest -Force -ErrorAction Stop | Out-Null
    Start-ScheduledTask -TaskPath '\printsrv\' -TaskName $UpdateTask -ErrorAction Stop
    return $true
  } catch { return $false }
}

# Runs from the copy of the old version
function Complete-Update {
  $new = Get-AgentHash $NewFile
  $install = { & "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $AgentFile -Install | Out-Null }
  Remove-Item $RunsFile -Force -ErrorAction SilentlyContinue
  Copy-Item $NewFile $AgentFile -Force
  & $install
  # It must reach the server within about 3 minutes; time while the server is down does not count
  for ($i = 0; $i -lt 18 -and (Read-Line1 $RunsFile) -ne $new; ) { Start-Sleep -Seconds 10; if (Test-Server) { $i++ } }
  if ((Read-Line1 $RunsFile) -eq $new) {
    Remove-Item $FailedFile -Force -ErrorAction SilentlyContinue
    $msg = "updated to version $($new.Substring(0, 8))"
  } else {
    Set-Content $FailedFile $new
    Copy-Item $PrevFile $AgentFile -Force
    & $install
    $msg = "version $($new.Substring(0, 8)) did not run, went back to the old one"
  }
  Add-Content $RepairLog "$(Get-Date -Format 'yyyy-MM-dd HH:mm') $msg" -Encoding UTF8
}

function Watch-Server {
  $h = if ($ServerIP) { $ServerIP } else { $Server }
  $mine = Get-AgentHash $PSCommandPath
  $down = 0; $up = 0; $refresh = Get-Date
  while ($true) {
    if (Test-Server) {
      $down = 0; $up++
      if ((Get-Date) -ge $refresh) {
        $asked = (Update-BackupConfig $h) -and (Update-Agent $h $mine)
        $refresh = (Get-Date).AddMinutes($(if ($asked) { 60 } else { 5 }))
      }
      if ($up -ge 2 -and (Test-Path $BackupPending) -and (Remove-BackupPrinter)) { Send-BackupJobs $h }
    } else {
      $up = 0; $down++
      if ($down -ge 3) { Add-BackupPrinter }     # about a minute: not for a short restart of the server
    }
    Start-Sleep -Seconds 20
  }
}

# ---------------------------------------------------------------- new-scan notice
function Show-Toast([string]$Title, [string]$Text, [string]$Open) {
  try {
    [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
    [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
    $esc = { param($s) [Security.SecurityElement]::Escape($s) }
    $xml = New-Object Windows.Data.Xml.Dom.XmlDocument
    $xml.LoadXml("<toast activationType='protocol' launch='$(& $esc $Open)'><visual><binding template='ToastGeneric'><text>$(& $esc $Title)</text><text>$(& $esc $Text)</text></binding></visual></toast>")
    $app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
    [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show([Windows.UI.Notifications.ToastNotification]::new($xml))
  } catch { }
}

# printsrv user of this Windows user: the saved login, else the Windows name
function Get-PrintUser {
  foreach ($h in $Hosts) {
    $u = ((& cmdkey.exe "/list:$h" 2>$null) | Where-Object { $_ -match '^\s*User:\s*(.+)$' } | Select-Object -First 1)
    if ($u -match 'User:\s*(?:.*\\)?([^\\\s]+)\s*$') { return $Matches[1].ToLower() }
  }
  $env:USERNAME.ToLower()
}

function Watch-Scans {
  $seen = @{}; $first = $true; $told = $false
  while ($true) {
    $bk = @(Get-BackupPrinter)
    if ($bk -and -not $told) { Show-Toast 'The print server is down' "To print now, choose the printer: $($bk[0].Name)" 'ms-settings:printers' }
    $told = [bool]$bk
    $target = if (Test-Port $Server 445) { $Server } elseif ($ServerIP -and (Test-Port $ServerIP 445)) { $ServerIP } else { '' }
    $user = Get-PrintUser
    # For the page count of the backup printer (Send-BackupJobs)
    if (-not (Test-Path 'HKCU:\Software\printsrv')) { New-Item 'HKCU:\Software\printsrv' | Out-Null }
    Set-ItemProperty 'HKCU:\Software\printsrv' PrintUser $user -ErrorAction SilentlyContinue
    $folder = "\\$target\scan\users\$user"
    if ($target -and (Test-Path $folder -ErrorAction SilentlyContinue)) {
      $new = @()
      foreach ($f in @(Get-ChildItem $folder -File -ErrorAction SilentlyContinue)) {
        $key = "$($f.Name)|$($f.Length)"
        if (-not $seen.ContainsKey($key)) { $seen[$key] = 1; if (-not $first) { $new += $f } }
      }
      $first = $false
      if ($new.Count -eq 1) { Show-Toast 'New scan' $new[0].Name "file:$($new[0].FullName -replace '\\', '/')" }
      elseif ($new.Count -gt 1) { Show-Toast 'New scans' "$($new.Count) new files in your scan folder" "file:$($folder -replace '\\', '/')" }
      Start-Sleep -Seconds 20
    } else {
      Start-Sleep -Seconds 30
    }
  }
}

# ---------------------------------------------------------------- window "Printers and scans" (signed-in user)
# No administrator needed: the Point and Print policy of the setup lets users add printers of this server.
function Show-App {
  Add-Type -Namespace Printsrv -Name Dpi -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
  [void][Printsrv.Dpi]::SetProcessDPIAware()
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  [Windows.Forms.Application]::EnableVisualStyles()
  $app = @{ Target = ''; Printers = @() }

  $f = New-Object Windows.Forms.Form
  $f.SuspendLayout()
  $f.AutoScaleDimensions = New-Object Drawing.SizeF 96, 96; $f.AutoScaleMode = 'Dpi'
  $f.Text = 'Printers and scans (printsrv)'; $f.ClientSize = New-Object Drawing.Size 520, 500
  $f.FormBorderStyle = 'FixedSingle'; $f.MaximizeBox = $false; $f.StartPosition = 'CenterScreen'
  $f.Font = New-Object Drawing.Font 'Segoe UI', 9.5; $f.BackColor = 'White'
  $add = { param($type, $text, $x, $y, $w, $h)
    $c = New-Object "Windows.Forms.$type"; $c.Text = $text; $c.SetBounds($x, $y, $w, $h); $f.Controls.Add($c); $c }
  $title = { param($text, $y) $c = & $add Label $text 16 $y 488 24; $c.Font = New-Object Drawing.Font 'Segoe UI Semibold', 11.5 }

  $state = & $add Label 'Looking for the print server ...' 16 14 380 24
  $state.Font = New-Object Drawing.Font 'Segoe UI Semibold', 11.5
  $bCheck = & $add Button 'Check again' 404 12 100 28

  & $title 'Your printsrv login' 52
  $login = & $add Label '' 16 78 488 22
  [void](& $add Label 'Username' 16 108 70 22);  $tUser = & $add TextBox '' 88 105 120 26
  [void](& $add Label 'Password' 218 108 66 22); $tPass = & $add TextBox '' 286 105 120 26; $tPass.UseSystemPasswordChar = $true
  $bLogin = & $add Button 'Sign in' 414 104 90 28

  & $title 'Printers' 148
  $list = & $add ListView '' 16 176 488 118
  $list.View = 'Details'; $list.FullRowSelect = $true; $list.HideSelection = $false; $list.MultiSelect = $false
  $bInstall = & $add Button 'Install all missing printers' 16 302 220 30

  & $title 'Scans' 346
  $drive = & $add Label '' 16 372 488 22
  $bDrive = & $add Button 'Connect drive S:' 16 398 150 30
  $bMine = & $add Button 'My scans' 176 398 150 30
  $bScan = & $add Button 'Scan now' 336 398 168 30

  $msg = & $add Label '' 16 440 350 48
  $bReport = & $add Button 'Send report to IT' 374 450 130 28
  $f.ResumeLayout($false); $f.PerformLayout()
  [void]$list.Columns.Add('Printer', [int]($list.ClientSize.Width * 0.6)); [void]$list.Columns.Add('On this PC', [int]($list.ClientSize.Width * 0.36))
  $buttons = $bCheck, $bLogin, $bInstall, $bDrive, $bMine, $bScan

  $say = { param($text, $color = 'Black') $msg.ForeColor = $color; $msg.Text = $text; $msg.Refresh() }
  # Runs network work beside the window, so that the window does not freeze
  $work = { param([string]$code, [object[]]$with)
    $on = @($buttons | Where-Object { $_.Enabled }); foreach ($b in $buttons) { $b.Enabled = $false }
    $ps = [PowerShell]::Create(); [void]$ps.AddScript("function Test-Port {${function:Test-Port}}`n& { $code } @args"); foreach ($a in $with) { [void]$ps.AddArgument($a) }
    $h = $ps.BeginInvoke()
    while (-not $h.IsCompleted) { [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 50 }
    try { $ps.EndInvoke($h) } catch { }
    $ps.Dispose()
    foreach ($b in $on) { $b.Enabled = $true } }

  $refresh = {
    $state.ForeColor = 'Black'; $state.Text = 'Looking for the print server ...'; $bLogin.Enabled = $true; $bScan.Enabled = $true
    $app.Target = "$(& $work 'param($a, $b) foreach ($h in $a, $b) { if ($h -and (Test-Port $h 445)) { $h; break } }' $Server, $ServerIP)"
    $list.Items.Clear()
    if (-not $app.Target) {
      $state.ForeColor = 'Firebrick'; $state.Text = "$Server was not found"
      $login.Text = ''; $drive.Text = ''
      $bk = @(Get-BackupPrinter)
      & $say $(if ($bk) { "The print server is down. To print now, choose the printer $($bk[0].Name)." } else { 'Is this PC on the office network? If yes, the print server is down.' }) 'Firebrick'
      foreach ($b in $bLogin, $bInstall, $bDrive, $bMine, $bScan) { $b.Enabled = $false }
      return
    }
    $state.ForeColor = 'DarkGreen'; $state.Text = "$Server found on this network"
    $ok = & $work 'param($t) [IO.Directory]::Exists("\\$t\scan")' $app.Target
    $app.User = Get-PrintUser
    if ($ok -eq $true) { $login.ForeColor = 'DarkGreen'; $login.Text = "Signed in as $($app.User)" }
    else { $login.ForeColor = 'Firebrick'; $login.Text = 'Not signed in: type the username and password you got from IT.' }
    $app.SignedIn = $ok -eq $true
    try { $app.Printers = @((Invoke-Dashboard $(if ($ServerIP) { $ServerIP } else { $app.Target }) '/api/pc-setup').printers) } catch { $app.Printers = @(); & $say 'The printer list could not be read from the server.' 'Firebrick' }
    $have = @(Get-Printer -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
    $app.Missing = @()
    foreach ($p in $app.Printers) {
      $there = @($Hosts | Where-Object { $have -contains "\\$_\$($p.name)" }).Count -or $have -contains "$($p.name) (printsrv)"
      $i = $list.Items.Add([string]$p.name); [void]$i.SubItems.Add($(if ($there) { 'installed' } elseif ($p.windows_mode -eq 'smb') { 'not installed' } else { 'ask IT' }))
      if (-not $there -and $p.windows_mode -eq 'smb') { $app.Missing += $p.name }
    }
    $bInstall.Enabled = $app.SignedIn -and $app.Missing.Count -gt 0
    $s = (Get-ItemProperty 'HKCU:\Network\S' -ErrorAction SilentlyContinue).RemotePath
    $app.DriveOk = $s -match '\\scan$' -and (Test-Path 'S:\')
    $drive.Text = $(if ($app.DriveOk) { "Drive S: is connected ($s)" } elseif ($s -and $s -notmatch '\\scan$') { "Drive S: is used for something else: $s" } else { 'Drive S: is not connected' })
    $bDrive.Enabled = $app.SignedIn -and -not $app.DriveOk -and -not ($s -and $s -notmatch '\\scan$')
    $bMine.Enabled = $app.SignedIn
  }

  $bCheck.Add_Click({ & $say ''; & $refresh })
  $bLogin.Add_Click({
    $u = $tUser.Text.Trim().ToLower() -replace '^.*\\', ''
    if (-not $u -or -not $tPass.Text) { & $say 'Type your printsrv username and password first.' 'Firebrick'; return }
    & $say 'Signing in ...'
    # 1219 = Windows already has a connection to this name with another login: test under another name
    $res = "$(& $work 'param($hosts, $user, $pass) foreach ($h in $hosts) {
        try { New-SmbMapping -RemotePath "\\$h\IPC$" -UserName $user -Password $pass -ErrorAction Stop | Out-Null; Remove-SmbMapping -RemotePath "\\$h\IPC$" -Force -ErrorAction SilentlyContinue; "ok"; break }
        catch { if ("$($_.FullyQualifiedErrorId)" -notmatch "1219|53|67") { "refused"; break } } }' $Hosts, "$Server\$u", $tPass.Text)"
    if ($res -ne 'ok') { & $say $(if ($res -eq 'refused') { 'Wrong username or password. Ask IT if you do not know it.' } else { 'Sign out of Windows and in again, then try once more.' }) 'Firebrick'; return }
    foreach ($h in $Hosts) { & cmdkey.exe "/add:$h" "/user:$Server\$u" "/pass:$($tPass.Text)" | Out-Null }
    $tPass.Text = ''; $tUser.Text = ''
    $other = $app.SignedIn -and $app.User -ne $u
    & $refresh
    & $say $(if ($other) { 'Login saved. Sign out of Windows and in again to use the new user.' } else { 'Login saved. Windows will not ask again.' }) 'DarkGreen'
  })
  $bInstall.Add_Click({
    $bad = @()
    foreach ($n in $app.Missing) {
      & $say "Installing $n ... this can take a minute."
      $res = "$(& $work 'param($c) try { Add-Printer -ConnectionName $c -ErrorAction Stop; "ok" } catch { $_.Exception.Message }' "\\$($app.Target)\$n")"
      if ($res -ne 'ok') { $bad += "${n}: $res" }
    }
    & $refresh
    if ($bad) { & $say "Not installed: $($bad -join ' ')" 'Firebrick' } else { & $say 'All printers are installed.' 'DarkGreen' }
  })
  $bDrive.Add_Click({
    & $say 'Connecting drive S: ...'
    $res = "$(& $work 'param($c) Remove-SmbMapping -LocalPath S: -Force -UpdateProfile -ErrorAction SilentlyContinue
      try { New-SmbMapping -LocalPath S: -RemotePath $c -Persistent $true -ErrorAction Stop | Out-Null; "ok" } catch { $_.Exception.Message }' "\\$($app.Target)\scan")"
    & $refresh
    if ($res -eq 'ok') { & $say 'Drive S: is connected.' 'DarkGreen' } else { & $say "Drive S: could not be connected: $res" 'Firebrick' }
  })
  $bMine.Add_Click({
    $p = "\\$($app.Target)\scan\users\$($app.User)"
    if (Test-Path $p) { & $say ''; Start-Process explorer.exe $p } else { & $say 'You have no scans yet. Click "Scan now" to make one.' }
  })
  $bScan.Add_Click({ & $say ''; Start-Process "https://$(if ($ServerIP) { $ServerIP } else { $Server }):$Port/scan" })
  $bReport.Add_Click({ Start-Process powershell.exe "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Report" })
  $f.Add_Shown({ $f.Activate(); & $refresh })
  [void]$f.ShowDialog()
}

# ---------------------------------------------------------------- install (administrator)
function Install-Agent {
  $dest = Join-Path $env:ProgramData 'VCL-Printers\agent'
  New-Item -ItemType Directory -Path $dest -Force | Out-Null
  if ($Dir -ne $dest) {
    # Files of the first version have no permissions: delete them, they cannot be overwritten
    Remove-Item (Join-Path $dest 'printsrv-agent.ps1'), (Join-Path $dest 'site.ini') -Force -ErrorAction SilentlyContinue
    Copy-Item $PSCommandPath (Join-Path $dest 'printsrv-agent.ps1') -Force
    if (Test-Path $ini) { Copy-Item $ini (Join-Path $dest 'site.ini') -Force }
  }
  # SYSTEM runs the script from here: only administrators may change it, users may read it.
  # The folder gets the rights; the files inside inherit them (OI/CI flags are for folders only).
  & icacls.exe $dest /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-32-545:(OI)(CI)RX' /Q | Out-Null
  & icacls.exe "$dest\*" /reset /T /Q | Out-Null
  $script = Join-Path $dest 'printsrv-agent.ps1'
  $ps = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
  $psArgs = "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$script`""
  $start = (Get-Date).ToString('yyyy-MM-ddTHH:mm:ss')
  $printErr = "&lt;QueryList&gt;&lt;Query Id='0' Path='Microsoft-Windows-PrintService/Admin'&gt;&lt;Select Path='Microsoft-Windows-PrintService/Admin'&gt;*[System[(Level=1 or Level=2)]]&lt;/Select&gt;&lt;/Query&gt;&lt;/QueryList&gt;"
  $settings = "<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><ExecutionTimeLimit>{0}</ExecutionTimeLimit><Hidden>true</Hidden></Settings>"
  $hourly = "<TimeTrigger><StartBoundary>$start</StartBoundary><Repetition><Interval>PT1H</Interval></Repetition></TimeTrigger>"
  $onError = "<EventTrigger><Delay>PT2M</Delay><Subscription>$printErr</Subscription></EventTrigger>"
  $users = "<Principals><Principal id='a'><GroupId>S-1-5-32-545</GroupId><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>"
  $tasks = @(
    @('printsrv-repair', "<BootTrigger><Delay>PT2M</Delay></BootTrigger>$hourly$onError",
      "<Principals><Principal id='a'><UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel></Principal></Principals>",
      'PT10M', $ps, "$psArgs -Repair"),
    # conhost --headless: no window flashes up for the user
    @('printsrv-report', "<LogonTrigger><Delay>PT3M</Delay></LogonTrigger>$hourly$onError", $users,
      'PT10M', "$env:SystemRoot\System32\conhost.exe", "--headless $ps $psArgs -Auto"),
    @('printsrv-scan-notice', "<LogonTrigger><Delay>PT1M</Delay></LogonTrigger>", $users,
      'PT0S', "$env:SystemRoot\System32\conhost.exe", "--headless $ps $psArgs -WatchScans"),
    @('printsrv-backup', "<BootTrigger><Delay>PT1M</Delay></BootTrigger>$hourly",
      "<Principals><Principal id='a'><UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel></Principal></Principals>",
      'PT0S', $ps, "$psArgs -Backup")
  )
  & schtasks.exe /End /TN '\printsrv\printsrv-backup' 2>$null | Out-Null   # still runs the old script
  foreach ($t in $tasks) {
    $xml = "<?xml version='1.0' encoding='UTF-16'?><Task version='1.2' xmlns='http://schemas.microsoft.com/windows/2004/02/mit/task'>" +
           "<RegistrationInfo><Description>printsrv: print reports, self-repair, scan notices (docs/print-reports.md)</Description></RegistrationInfo>" +
           "<Triggers>$($t[1])</Triggers>$($t[2])$($settings -f $t[3])" +
           "<Actions Context='a'><Exec><Command>$([Security.SecurityElement]::Escape($t[4]))</Command><Arguments>$([Security.SecurityElement]::Escape($t[5]))</Arguments></Exec></Actions></Task>"
    $f = Join-Path $env:TEMP "$($t[0]).xml"
    [IO.File]::WriteAllText($f, $xml, [Text.Encoding]::Unicode)
    $out = & schtasks.exe /Create /TN "\printsrv\$($t[0])" /XML $f /F 2>&1
    Remove-Item $f -Force -ErrorAction SilentlyContinue
    if ($LASTEXITCODE -eq 0) { "task $($t[0]) registered" } else { "task $($t[0]) FAILED: $out" }
  }
  & schtasks.exe /Run /TN '\printsrv\printsrv-backup' 2>$null | Out-Null
  # The scan notice of the signed-in user also still runs the old script. It must start in that user's session (flag 4)
  try {
    $svc = New-Object -ComObject Schedule.Service; $svc.Connect()
    $t = $svc.GetFolder('\printsrv').GetTask('printsrv-scan-notice'); $t.Stop(0)
    # Stop() ends conhost only, not the script inside it
    Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" | Where-Object { $_.CommandLine -like "*$script*-WatchScans*" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 2
    foreach ($id in @(Get-Process explorer -ErrorAction SilentlyContinue | ForEach-Object { $_.SessionId } | Sort-Object -Unique)) { [void]$t.RunEx($null, 4, $id, $null) }
  } catch { "scan notice starts at the next sign-in: $($_.Exception.Message)" }
  # Shortcuts for everyone: Start menu (report, scan) and desktop (scan)
  $menu = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\printsrv'
  New-Item -ItemType Directory -Path $menu -Force | Out-Null
  $sh = New-Object -ComObject WScript.Shell
  $lnk = $sh.CreateShortcut((Join-Path $menu 'Printing problem - send report to IT.lnk'))
  $lnk.TargetPath = $ps; $lnk.Arguments = "$psArgs -Report"; $lnk.IconLocation = "$env:SystemRoot\System32\imageres.dll,46"
  $lnk.Description = 'Checks this PC and sends a printing report to the IT person'; $lnk.Save()
  foreach ($p in $menu, (Join-Path $env:PUBLIC 'Desktop')) {
    $lnk = $sh.CreateShortcut((Join-Path $p 'Printers and scans (printsrv).lnk'))
    # conhost --headless: no black window behind it
    $lnk.TargetPath = "$env:SystemRoot\System32\conhost.exe"; $lnk.Arguments = "--headless $ps $psArgs -App"; $lnk.IconLocation = "$env:SystemRoot\System32\imageres.dll,46"
    $lnk.Description = 'Install the printers, connect drive S:, open your scans'; $lnk.Save()
  }
  $scanUrl = "[InternetShortcut]`r`nURL=https://$(if ($ServerIP) { $ServerIP } else { $Server }):$Port/scan`r`nIconFile=$env:SystemRoot\System32\wiashext.dll`r`nIconIndex=2`r`n"
  foreach ($p in (Join-Path $menu 'Scan (printsrv).url'), (Join-Path $env:PUBLIC 'Desktop\Scan (printsrv).url')) {
    Set-Content -Path $p -Value $scanUrl -Encoding ASCII
  }
  # A running Explorer keeps showing the old icon of a changed shortcut: tell it to refresh
  try {
    Add-Type -Namespace Printsrv -Name Shell -MemberDefinition '[DllImport("shell32.dll")] public static extern void SHChangeNotify(int e, uint f, System.IntPtr a, System.IntPtr b);'
    [Printsrv.Shell]::SHChangeNotify(0x08000000, 0x1000, [IntPtr]::Zero, [IntPtr]::Zero)
  } catch { }
  'shortcuts: Start menu > printsrv, desktop "Printers and scans (printsrv)" and "Scan (printsrv)"'
}

# ---------------------------------------------------------------- main
if ($Install) { Install-Agent; exit 0 }
if ($WatchScans) { Watch-Scans; exit 0 }
if ($App) { Show-App; exit 0 }
if ($Backup) { Watch-Server; exit 0 }
if ($ApplyUpdate) { Complete-Update; exit 0 }
if ($Repair) {
  $fixed = @(Invoke-Repair)
  $r = New-PcReport 'background check (SYSTEM)'
  if ($fixed) { $r.Text = "REPAIRED: $($fixed -join ' | ')`r`n" + $r.Text; $r.Problems = @("repaired: $($fixed -join ', ')") + $r.Problems }
  # Upload when something had to be fixed, or a job is stuck (once an hour at most)
  $stamp = Join-Path $Dir 'last-upload.txt'
  $recent = (Test-Path $stamp) -and ((Get-Date) - (Get-Item $stamp).LastWriteTime).TotalMinutes -lt 55
  if ($fixed -or ($r.Problems | Where-Object { $_ -match 'stuck' -and -not $recent })) {
    Save-Local $r | Out-Null
    Send-PcReport $r 'repair' | Out-Null
    Set-Content $stamp (Get-Date) -ErrorAction SilentlyContinue
  }
  exit 0
}
if ($Auto) {
  $r = New-PcReport 'automatic'
  # Not in the office (laptop at home) is no problem to report
  $real = @($r.Problems | Where-Object { $_ -notmatch 'not reachable' })
  if (-not $real) { exit 0 }
  $state = Join-Path $env:LOCALAPPDATA 'printsrv-agent'
  New-Item -ItemType Directory -Path $state -Force | Out-Null
  $stamp = Join-Path $state 'last-upload.txt'
  $same = (Test-Path $stamp) -and ((Get-Content $stamp -Raw) -eq ($real -join '|'))
  $recent = (Test-Path $stamp) -and ((Get-Date) - (Get-Item $stamp).LastWriteTime).TotalMinutes -lt 55
  if ($recent -or ($same -and ((Get-Date) - (Get-Item $stamp).LastWriteTime).TotalHours -lt 12)) { exit 0 }
  Save-Local $r | Out-Null
  $res = Send-PcReport $r 'automatic'
  if ($res -like 'sent*') { Set-Content $stamp ($real -join '|') -NoNewline }
  exit 0
}

# -Report (default): the person clicked the Start menu entry
Write-Host ''
Write-Host 'Checking this PC for printing problems - please wait (about 30 seconds) ...' -ForegroundColor Cyan
$r = New-PcReport 'sent by the user'
$file = Save-Local $r
$res = Send-PcReport $r 'user'
Write-Host ''
if ($r.Problems) {
  Write-Host 'Found:' -ForegroundColor Yellow
  $r.Problems | ForEach-Object { Write-Host "  - $_" -ForegroundColor Yellow }
} else { Write-Host 'No problem found on this PC.' -ForegroundColor Green }
Write-Host ''
Write-Host "Report $res." -ForegroundColor $(if ($res -like 'sent*') { 'Green' } else { 'Red' })
Write-Host "A copy is saved here: $file"
if ($res -notlike 'sent*') { Write-Host 'Please send that file to your IT person.' -ForegroundColor Yellow }
Write-Host ''
Read-Host 'Press Enter to close'
