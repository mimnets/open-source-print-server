//! "Remove old printers...": printers on this PC that are not printsrv's (the person ticks which
//! go), then the printer drivers no printer uses any more - never Windows' own drivers and never
//! the vendor drivers the printsrv printers need.

use std::path::Path;

use crate::direct::is_virtual;
use crate::setup::{is_printsrv, Config, Msg, Reporter};
use crate::win;

/// Printers that can be removed: not printsrv's, not virtual (PDF, OneNote, Fax ...).
pub fn candidates(cfg: &Config) -> Vec<String> {
    let hosts = cfg.hosts();
    let mut v: Vec<String> = win::list_printers()
        .into_iter()
        .filter(|p| !is_printsrv(&p.name, &hosts) && !is_printsrv(&p.port, &hosts) && !is_virtual(p))
        .map(|p| p.name)
        .collect();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

/// Windows' own drivers (Microsoft, generic, Remote Desktop): always kept.
fn is_windows_own(name: &str, manufacturer: &str, inf: &str) -> bool {
    let n = name.to_lowercase();
    let inf = Path::new(inf).file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
    manufacturer.to_lowercase().contains("microsoft")
        || ["microsoft", "remote desktop", "generic", "ms publisher"].iter().any(|w| n.starts_with(w))
        || inf.starts_with("ntprint")
        || inf.starts_with("prnms")
}

/// A driver goes only if it is not Windows' own, no printer uses it and printsrv does not need it.
fn removable(name: &str, manufacturer: &str, inf: &str, keep: &[String]) -> bool {
    !is_windows_own(name, manufacturer, inf) && !keep.iter().any(|k| k.eq_ignore_ascii_case(name))
}

fn ps_text(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Worker for "Remove ticked": the ticked printers, then the drivers left unused.
pub fn remove(cfg: &Config, printers: &[String], r: &mut Reporter) {
    r.step("Removing old printers");
    for n in printers {
        match win::remove_printer(n) {
            Ok(()) => r.ok(format!("removed \"{n}\"")),
            Err(e) => r.warn(format!("could not remove \"{n}\": {}", win::err_text(e))),
        }
    }

    r.step("Removing printer drivers no printer uses any more");
    // kept: drivers of the printers still here, and the drivers the printsrv printers need
    let mut keep: Vec<String> = win::list_printers().into_iter().map(|p| p.driver).collect();
    keep.extend(cfg.printers.iter().map(|p| p.driver.clone()).filter(|d| !d.is_empty()));
    let res = win::powershell(
        "Get-PrinterDriver | ForEach-Object { [pscustomobject]@{ n = $_.Name; m = [string]$_.Manufacturer; \
         i = [string]$_.InfPath; e = $_.PrinterEnvironment } } | ConvertTo-Json -Compress",
        60,
    );
    let list = match serde_json::from_str::<serde_json::Value>(res.output.trim()) {
        Ok(serde_json::Value::Array(a)) => a,
        Ok(one @ serde_json::Value::Object(_)) => vec![one], // ConvertTo-Json: one driver = no list
        _ => {
            r.warn(format!("could not list the drivers: {}", res.output.trim()));
            r.send(Msg::CleanedUp(r.failures));
            return;
        }
    };
    let mut removed = 0;
    for d in &list {
        let (n, m, i, e) = (d["n"].as_str().unwrap_or(""), d["m"].as_str().unwrap_or(""), d["i"].as_str().unwrap_or(""), d["e"].as_str().unwrap_or(""));
        if n.is_empty() || !removable(n, m, i, &keep) {
            continue;
        }
        removed += 1;
        // with its files from the driver store; if the package is shared, the driver alone
        let script = format!(
            "$ErrorActionPreference='Stop'
try {{ Remove-PrinterDriver -Name {name} -PrinterEnvironment {env} -RemoveFromDriverStore; 'RESULT-OK' }}
catch {{ $why = $_.Exception.Message
  try {{ Remove-PrinterDriver -Name {name} -PrinterEnvironment {env}; 'RESULT-KEPT ' + $why }} catch {{ 'RESULT-FAIL ' + $_.Exception.Message }} }}",
            name = ps_text(n),
            env = ps_text(e),
        );
        let out = win::powershell(&script, 120).output;
        let why = |tag: &str| out.split(tag).nth(1).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
        if out.contains("RESULT-OK") {
            r.ok(format!("removed driver \"{n}\""));
        } else if out.contains("RESULT-KEPT") {
            r.ok(format!("removed driver \"{n}\" (its files stay in Windows' driver store: {})", why("RESULT-KEPT")));
        } else {
            r.warn(format!("kept driver \"{n}\": {}", why("RESULT-FAIL")));
        }
    }
    if removed == 0 {
        r.ok("no unused printer drivers");
    }
    r.send(Msg::CleanedUp(r.failures));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_windows_and_needed_drivers() {
        let keep = vec!["RICOH MP 2014D DDST".to_string(), "HP LaserJet 1020".to_string()];
        let drv = r"C:\Windows\System32\DriverStore\FileRepository\x\oem12.inf";
        // Windows' own
        assert!(!removable("Microsoft IPP Class Driver", "Microsoft", "", &keep));
        assert!(!removable("Microsoft Print To PDF", "", "", &keep));
        assert!(!removable("Remote Desktop Easy Print", "", "", &keep));
        assert!(!removable("Generic / Text Only", "Generic", r"C:\Windows\INF\ntprint.inf", &keep));
        assert!(!removable("Some driver", "", r"C:\x\prnms009.inf", &keep));
        // needed by printsrv or still used by a printer (any case)
        assert!(!removable("ricoh mp 2014d ddst", "Ricoh", drv, &keep));
        assert!(!removable("HP LaserJet 1020", "HP", drv, &keep));
        // left over from old printers
        assert!(removable("Canon iR-ADV C3525 PCL6", "Canon", drv, &keep));
        assert!(removable("EPSON L3150 Series", "EPSON", drv, &keep));
    }

    #[test]
    fn quotes_for_powershell() {
        assert_eq!(ps_text("Brother's PCL"), "'Brother''s PCL'");
    }
}
