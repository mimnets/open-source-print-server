<#
.SYNOPSIS
  Copy Type 3 x64 printer drivers that are INSTALLED on this PC to \\printsrv\print$.

.DESCRIPTION
  For each driver name (default: the names in drivers.csv) it reads the driver's files from
  Windows, copies them to \\printsrv\print$\x64\, and writes a manifest to
  \\printsrv\print$\vcl-manifests\. Then on printsrv run:
      sudo /opt/vcl-printer/server/register-drivers.sh
  which registers the drivers in Samba and binds them to the printers.

  Needs: your printsrv account is a print admin (add-user.sh --printadmin) and Windows can open
  \\printsrv\print$ without asking (same password, or save-login.bat). No administrator rights needed.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\export-drivers.ps1
  powershell -ExecutionPolicy Bypass -File .\export-drivers.ps1 -Names "EPSON L805 Series"
#>
param(
  [string]$Server = "printsrv",
  [string[]]$Names
)
$ErrorActionPreference = "Stop"
if (-not $Names) {
  $Names = Import-Csv (Join-Path $PSScriptRoot "drivers.csv") |
    Where-Object { $_.driver_name -and -not $_.driver_name.StartsWith("#") } |
    ForEach-Object { $_.driver_name }
}
$share = "\\$Server\print$"
if (-not (Test-Path "$share\x64")) { Write-Host "Cannot open $share\x64 - run save-login.bat or check print-admin rights." -ForegroundColor Red; exit 1 }
New-Item -ItemType Directory -Force -Path "$share\vcl-manifests" | Out-Null

$fail = 0
foreach ($name in $Names) {
  $d = Get-CimInstance Win32_PrinterDriver | Where-Object { $_.Name -eq "$name,3,Windows x64" }
  if (-not $d) { Write-Host "  FAIL  '$name' is not installed on this PC as a Type 3 x64 driver" -ForegroundColor Red; $fail++; continue }

  $main = @($d.DriverPath, $d.DataFile, $d.ConfigFile, $d.HelpFile) | Where-Object { $_ }
  $deps = @($d.DependentFiles) | Where-Object { $_ -and ($main -notcontains $_) }
  $all  = @($main) + @($deps) | Sort-Object -Unique
  foreach ($f in $all) {
    if ((Split-Path $f -Parent) -notmatch '\\x64\\3$') { Write-Host "  WARN  file in a sub-folder, skipped: $f" -ForegroundColor Yellow; continue }
    Copy-Item -LiteralPath $f -Destination "$share\x64\" -Force
  }
  $leaf = { param($p) if ($p) { [IO.Path]::GetFileName($p) } else { "NULL" } }
  # Name:DriverFile:DataFile:ConfigFile:HelpFile:LanguageMonitor:DefaultDataType:DependentFiles
  # Language monitor left NULL on purpose (Point and Print from Samba cannot install monitors).
  $spec = "{0}:{1}:{2}:{3}:{4}:NULL:RAW:{5}" -f $name, (& $leaf $d.DriverPath), (& $leaf $d.DataFile),
          (& $leaf $d.ConfigFile), (& $leaf $d.HelpFile), (($deps | ForEach-Object { [IO.Path]::GetFileName($_) }) -join ",")
  $safe = ($name -replace '[^A-Za-z0-9._-]', '_')
  [IO.File]::WriteAllText("$share\vcl-manifests\$safe.txt", $spec + "`n", (New-Object Text.UTF8Encoding $false))
  Write-Host ("  OK    {0}  ({1} files)" -f $name, $all.Count) -ForegroundColor Green
}
Write-Host ""
Write-Host "Next: dashboard > Printers > + Add printer > Register uploaded drivers  (or on the server: sudo <repo>/server/register-drivers.sh)"
exit $fail
