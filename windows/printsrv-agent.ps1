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
  -Install     administrator: registers the tasks and the Start menu / desktop shortcuts.
  Docs: docs/print-reports.md and docs/scanning.md in the project.
#>
param([switch]$Report, [switch]$Auto, [switch]$Repair, [switch]$WatchScans, [switch]$Install)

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
function Send-PcReport($r, [string]$Mode) {
  if (-not $r.Reachable) { return 'not sent: server not reachable' }
  $body = @{ pc = $env:COMPUTERNAME; user = $(if ([Security.Principal.WindowsIdentity]::GetCurrent().IsSystem) { 'SYSTEM' } else { "$env:USERDOMAIN\$env:USERNAME" })
             upn = $r.Upn; joined = $r.Joined; mdm = [bool]$r.Mdm; mode = $Mode; problems = $r.Problems; text = $r.Text } | ConvertTo-Json -Depth 3
  $url = "https://$($r.Target):$Port/api/pc-report"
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
  try {
    if ($pinned) {
      $res = Invoke-RestMethod -Uri $url -Method Post -Body ([Text.Encoding]::UTF8.GetBytes($body)) -ContentType 'application/json; charset=utf-8' -Headers @{ 'X-Printsrv-Client' = '1' } -TimeoutSec 30 -UseBasicParsing
    } else {
      # No certificate pin possible here (old site.ini, or PowerShell limited by policy): curl.
      $tmp = [IO.Path]::GetTempFileName(); [IO.File]::WriteAllText($tmp, $body, (New-Object Text.UTF8Encoding $false))
      $out = & curl.exe -sk --max-time 30 -H 'X-Printsrv-Client: 1' -H 'Content-Type: application/json' --data-binary "@$tmp" $url
      Remove-Item $tmp -Force -ErrorAction SilentlyContinue
      $res = $out | ConvertFrom-Json
    }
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
    New-Item -Path $d.Path -Force -ErrorAction SilentlyContinue | Out-Null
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

function Watch-Scans {
  $seen = @{}; $first = $true
  while ($true) {
    $target = if (Test-Port $Server 445) { $Server } elseif ($ServerIP -and (Test-Port $ServerIP 445)) { $ServerIP } else { '' }
    $user = ''
    foreach ($h in $Hosts) {
      $u = ((& cmdkey.exe "/list:$h" 2>$null) | Where-Object { $_ -match '^\s*User:\s*(.+)$' } | Select-Object -First 1)
      if ($u -match 'User:\s*(?:.*\\)?([^\\\s]+)\s*$') { $user = $Matches[1].ToLower(); break }
    }
    if (-not $user) { $user = $env:USERNAME.ToLower() }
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
      Start-Sleep -Seconds 300
    }
  }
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
      'PT0S', "$env:SystemRoot\System32\conhost.exe", "--headless $ps $psArgs -WatchScans")
  )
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
  # Shortcuts for everyone: Start menu (report, scan) and desktop (scan)
  $menu = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\printsrv'
  New-Item -ItemType Directory -Path $menu -Force | Out-Null
  $sh = New-Object -ComObject WScript.Shell
  $lnk = $sh.CreateShortcut((Join-Path $menu 'Printing problem - send report to IT.lnk'))
  $lnk.TargetPath = $ps; $lnk.Arguments = "$psArgs -Report"; $lnk.IconLocation = "$env:SystemRoot\System32\imageres.dll,46"
  $lnk.Description = 'Checks this PC and sends a printing report to the IT person'; $lnk.Save()
  $scanUrl = "[InternetShortcut]`r`nURL=https://$(if ($ServerIP) { $ServerIP } else { $Server }):$Port/scan`r`nIconFile=$env:SystemRoot\System32\wiashext.dll`r`nIconIndex=2`r`n"
  foreach ($p in (Join-Path $menu 'Scan (printsrv).url'), (Join-Path $env:PUBLIC 'Desktop\Scan (printsrv).url')) {
    Set-Content -Path $p -Value $scanUrl -Encoding ASCII
  }
  # A running Explorer keeps showing the old icon of a changed shortcut: tell it to refresh
  try {
    Add-Type -Namespace Printsrv -Name Shell -MemberDefinition '[DllImport("shell32.dll")] public static extern void SHChangeNotify(int e, uint f, System.IntPtr a, System.IntPtr b);'
    [Printsrv.Shell]::SHChangeNotify(0x08000000, 0x1000, [IntPtr]::Zero, [IntPtr]::Zero)
  } catch { }
  'shortcuts: Start menu > printsrv, desktop "Scan (printsrv)"'
}

# ---------------------------------------------------------------- main
if ($Install) { Install-Agent; exit 0 }
if ($WatchScans) { Watch-Scans; exit 0 }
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
