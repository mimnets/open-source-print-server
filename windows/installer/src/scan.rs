//! Scan to folder: the copiers save scans in \\server\scan\<copier folder>; every PC sees them on
//! drive S:. This module connects S: right away and checks the folders.

use std::fs;
use std::path::Path;
use std::time::SystemTime;

use winreg::enums::*;
use winreg::RegKey;

use crate::setup::{Config, Msg, Reporter};
use crate::win;

/// What drive `letter` is remembered as for this user (HKCU\Network\<letter>), if any.
pub fn remembered(letter: &str) -> Option<String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(format!(r"Network\{letter}"))
        .ok()?
        .get_value::<String, _>("RemotePath")
        .ok()
}

/// Connects drive `letter` to `unc` for the signed-in user, now.
/// This program runs as administrator, and Windows keeps an administrator's drive letters apart
/// from the normal Explorer. So the drive is connected by a short scheduled task that runs as
/// the user, without administrator rights; it uses the saved printsrv login.
/// A drive letter the user already uses for something else is left alone.
pub fn map_drive(letter: &str, unc: &str) -> Result<(), String> {
    if !(letter.len() == 1 && letter.chars().all(|c| c.is_ascii_alphabetic())) || unc.contains(['"', '\'', ' ']) {
        return Err("invalid drive".into());
    }
    if let Some(old) = remembered(letter) {
        if !old.to_lowercase().ends_with(r"\scan") {
            return Err(format!("{letter}: is already used for {old} on this PC"));
        }
    }
    let script = format!(
        r#"$ErrorActionPreference='Stop'
$out = Join-Path $env:TEMP 'printsrv-map-drive.txt'; Remove-Item $out -EA SilentlyContinue
$arg = '/c net use {letter}: /delete /y >nul 2>&1 & (net use {letter}: {unc} /persistent:yes && echo RESULT-OK || echo RESULT-FAIL) > "' + $out + '" 2>&1'
try {{
  $a = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument $arg
  $p = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType Interactive -RunLevel Limited
  # Windows' default: tasks do not start on battery (laptops)
  $s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 1)
  Register-ScheduledTask -TaskName 'printsrv-map-drive' -Action $a -Principal $p -Settings $s -Force | Out-Null
  Start-ScheduledTask -TaskName 'printsrv-map-drive'
  for ($i = 0; $i -lt 40; $i++) {{
    Start-Sleep -Milliseconds 500
    if ((Test-Path $out) -and ((Get-Content $out -Raw) -match 'RESULT-')) {{ break }}
  }}
}} catch {{ 'RESULT-FAIL ' + $_.Exception.Message }}
Unregister-ScheduledTask -TaskName 'printsrv-map-drive' -Confirm:$false -EA SilentlyContinue
if (Test-Path $out) {{ Get-Content $out -Raw; Remove-Item $out -EA SilentlyContinue }} else {{ 'RESULT-FAIL no answer' }}"#
    );
    let res = win::powershell(&script, 60);
    if res.output.contains("RESULT-OK") {
        Ok(())
    } else {
        let msg = res.output.replace("RESULT-FAIL", " ").split_whitespace().collect::<Vec<_>>().join(" ");
        Err(if msg.is_empty() { "Windows did not answer".into() } else { msg.chars().take(200).collect() })
    }
}

fn age(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match s {
        0..=89 => "just now".into(),
        90..=5399 => format!("{} min ago", (s + 30) / 60),
        5400..=129_599 => format!("{} hours ago", (s + 1800) / 3600),
        _ => format!("{} days ago", (s + 43_200) / 86_400),
    }
}

struct FolderInfo {
    files: usize,
    newest: Option<(SystemTime, String)>,
}

fn folder_info(dir: &Path) -> Result<FolderInfo, std::io::Error> {
    let mut info = FolderInfo { files: 0, newest: None };
    for e in fs::read_dir(dir)?.flatten() {
        let Ok(md) = e.metadata() else { continue };
        if !md.is_file() {
            continue;
        }
        info.files += 1;
        if let Ok(t) = md.modified() {
            if info.newest.as_ref().map_or(true, |(n, _)| t > *n) {
                info.newest = Some((t, e.file_name().to_string_lossy().to_string()));
            }
        }
    }
    Ok(info)
}

/// Checks drive S:, the scan share and each copier folder, and shows the copier settings.
pub fn check(cfg: &Config, target: &str, r: &mut Reporter) {
    let share = format!(r"\\{target}\scan");
    let d = if cfg.scan_drive.is_empty() { "S" } else { cfg.scan_drive.as_str() };

    r.step(format!("Drive {d}:"));
    match remembered(d) {
        Some(p) if p.to_lowercase().ends_with(r"\scan") => r.ok(format!("{d}: = {p}")),
        Some(p) => r.warn(format!("{d}: is used for {p} on this PC - the scans are at {share}")),
        None => {
            r.warn(format!("{d}: is not connected for this user"));
            r.info("Click 'Connect drive S: now'.");
        }
    }

    r.step(format!("Scan share {share}"));
    let mut folders: Vec<String> = vec![];
    match fs::read_dir(&share) {
        Ok(entries) => {
            r.ok("opens with this PC's printsrv login");
            let mut found: Vec<String> = entries
                .flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| !n.starts_with('.'))
                .collect();
            found.sort_by_key(|n| n.to_lowercase());
            // can people save and delete files here (moving scans, cleaning up)?
            let probe = Path::new(&share).join(format!(".printsrv-test-{}.tmp", std::process::id()));
            if fs::write(&probe, b"x").is_ok() && fs::remove_file(&probe).is_ok() {
                r.ok("this user can save and delete files there");
            } else {
                r.warn("this user can open but not change files there");
            }
            folders = cfg.scan_folders.clone();
            for f in found {
                if !folders.iter().any(|x| x.eq_ignore_ascii_case(&f)) {
                    folders.push(f);
                }
            }
        }
        Err(e) => {
            r.fail(format!("cannot open it: {e}"));
            r.info("What to do: tab 'Set up this PC' first (it saves the printsrv login).");
            r.send(Msg::ScanDone(vec![]));
            return;
        }
    }

    r.step("Copier folders (one per copier)");
    if folders.is_empty() {
        r.warn("no copier folders yet - set SCAN_SUBDIRS in config/server.conf on the server and run install.sh");
    }
    for f in &folders {
        let configured = cfg.scan_folders.iter().any(|x| x.eq_ignore_ascii_case(f));
        match folder_info(&Path::new(&share).join(f)) {
            Ok(i) => {
                let last = match &i.newest {
                    Some((t, n)) => format!("last scan {} ({n})", age(*t)),
                    None => "no scans yet".into(),
                };
                let extra = if configured { "" } else { "  [not in SCAN_SUBDIRS]" };
                r.ok(format!("{f}: {} file(s), {last}{extra}", i.files));
            }
            Err(_) => {
                r.fail(format!("{f}: folder missing on the server"));
                r.info("   What to do on the server: sudo /opt/printsrv/server/install.sh (creates it)");
            }
        }
    }

    r.step("Settings for the copier (scan to folder / SMB)");
    let host = if cfg.ip.is_empty() { target.to_string() } else { cfg.ip.clone() };
    r.info(format!("Server / host:   {host}"));
    r.info("Share / path:    scan          (only 'scan' - nothing else in this box)");
    r.info(format!(
        "Folder / dir:    {}",
        if folders.is_empty() { "<the copier's folder>".to_string() } else { folders.join("  or  ") }
    ));
    r.info(format!("User:            {}", cfg.scan_account));
    r.info(format!(
        "Password:        the one set with  sudo /opt/printsrv/server/add-user.sh {}",
        cfg.scan_account
    ));
    r.info(format!("Full path:       \\\\{host}\\scan\\<folder>"));
    if cfg.smb1 {
        r.info("SMB1 is switched on on the server (for old copiers).");
    } else {
        r.info("Old copier says 'connection failed'? It may need SMB1: ENABLE_SMB1=yes on the server.");
    }
    r.info("Then press the copier's 'Connection Test' and scan a page: it shows up above");
    r.info("after 'Check scan folders'.");
    r.send(Msg::ScanDone(folders));
}

/// Opens a folder in File Explorer (as the normal user, through Explorer).
pub fn open(path: &str) {
    let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
}

/// Opens drive `letter`: in File Explorer as the signed-in user, because this program (administrator)
/// does not see the user's drive letters - Explorer would open Documents. Falls back to `unc`.
pub fn open_drive(letter: &str, unc: &str) {
    let arg = format!(r#"/c start "" explorer.exe {letter}:\"#);
    if crate::setup::start_as_user("printsrv-open-drive", &arg).is_err() {
        open(unc);
    }
}

/// Worker for the "Connect drive S: now" button.
pub fn connect(cfg: &Config, target: &str, r: &mut Reporter) {
    let d = if cfg.scan_drive.is_empty() { "S" } else { cfg.scan_drive.as_str() };
    let unc = format!(r"\\{target}\scan");
    r.step(format!("Connecting {d}: = {unc}"));
    match map_drive(d, &unc) {
        Ok(()) => r.ok(format!("{d}: is connected - open File Explorer > This PC")),
        Err(e) => {
            r.fail(e);
            r.info("What to do: tab 'Set up this PC' first (it saves the printsrv login), then try again.");
        }
    }
    check(cfg, target, r);
}
