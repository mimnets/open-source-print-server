//! Old "direct" printers: printers on this PC that print straight to one of the printsrv devices,
//! past the server (pages not counted, no wake-up, two entries for the same printer).
//! Found by the device's address (TCP/IP port), its driver, or its model number.
//! They are removed only after the same printer was set up through printsrv.

use winreg::enums::*;
use winreg::RegKey;

use crate::setup::{is_printsrv, Config};
use crate::win::{self, PrinterInfo};

/// Not real printers, or printers that are none of our business.
pub fn is_virtual(p: &PrinterInfo) -> bool {
    let n = p.name.to_lowercase();
    let port = p.port.to_lowercase();
    let drv = p.driver.to_lowercase();
    ["pdf", "onenote", "fax", "xps", "anydesk", "rustdesk", "teamviewer", "send to", "print to"]
        .iter()
        .any(|w| n.contains(w) || drv.contains(w))
        || ["portprompt:", "file:", "nul:", "nul", "ad_port"].contains(&port.as_str())
        || port.starts_with("ts") // remote desktop redirected printers
}

/// Address behind a Standard TCP/IP port (HostName or IPAddress in the registry).
fn port_host(port: &str) -> Option<String> {
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(format!(r"SYSTEM\CurrentControlSet\Control\Print\Monitors\Standard TCP/IP Port\Ports\{port}"))
        .ok()?;
    for v in ["HostName", "IPAddress"] {
        if let Ok(h) = key.get_value::<String, _>(v) {
            if !h.trim().is_empty() {
                return Some(h.trim().to_lowercase());
            }
        }
    }
    None
}

fn squash(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// Model numbers like "l805", "2014d", "2329a": words with a digit, at least 4 characters.
fn model_numbers(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 4 && w.chars().any(|c| c.is_ascii_digit()))
        // printer languages and versions are not model numbers
        .filter(|w| !(w.starts_with("pcl") || w.starts_with("ps") || w.starts_with("ipp") || w.starts_with("win")))
        .map(String::from)
        .collect()
}

/// Which printsrv printer (if any) this local printer is a direct copy of.
pub fn matches(p: &PrinterInfo, host: Option<&str>, cfg: &Config) -> Option<String> {
    let text = squash(&format!("{} {}", p.name, p.driver));
    for s in &cfg.printers {
        if let Some(h) = host {
            if !s.device_host.is_empty() && h.eq_ignore_ascii_case(&s.device_host) {
                return Some(s.name.clone());
            }
        }
        if !s.driver.is_empty() && p.driver.eq_ignore_ascii_case(&s.driver) {
            return Some(s.name.clone());
        }
        let nums: Vec<String> = model_numbers(&format!("{} {}", s.model, s.name));
        if nums.iter().any(|n| text.contains(n.as_str())) {
            return Some(s.name.clone());
        }
    }
    None
}

/// Old direct printers on this PC: (local printer name, printsrv printer it duplicates).
pub fn find(cfg: &Config) -> Vec<(String, String)> {
    let hosts = cfg.hosts();
    let mut out = vec![];
    for p in win::list_printers() {
        // printsrv's own printers, and connections to other print servers, are left alone
        if !p.server.is_empty() || p.name.starts_with(r"\\") || is_printsrv(&p.name, &hosts)
            || is_printsrv(&p.port, &hosts) || is_virtual(&p)
        {
            continue;
        }
        let host = port_host(&p.port);
        if let Some(s) = matches(&p, host.as_deref(), cfg) {
            out.push((p.name.clone(), s));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::Printer;

    fn cfg() -> Config {
        let pr = |name: &str, mode: &str, driver: &str, host: &str, model: &str| Printer {
            name: name.into(),
            mode: mode.into(),
            default: false,
            driver: driver.into(),
            device_host: host.into(),
            model: model.into(),
        };
        Config {
            server: "printsrv".into(),
            ip: "10.0.0.5".into(),
            port: 8631,
            cert: String::new(),
            printers: vec![
                pr("RICOH-2014D", "smb", "RICOH MP 2014D DDST", "10.0.0.27", "Ricoh MP 2014D"),
                pr("EPSON-L805", "ipp", "", "10.0.0.28", "Epson L805 Series"),
                pr("TOSHIBA-STUDIO2329A", "smb", "TOSHIBA e-STUDIO2829ASeries PCL6", "10.0.0.26", "Toshiba e-STUDIO2329A"),
            ],
            scan_drive: "S".into(),
            scan_folders: vec![],
            scan_account: "scanner".into(),
            smb1: false,
        }
    }
    fn local(name: &str, driver: &str, port: &str) -> PrinterInfo {
        PrinterInfo { name: name.into(), port: port.into(), server: String::new(), driver: driver.into() }
    }

    #[test]
    fn finds_the_old_direct_printers() {
        let c = cfg();
        // as on the laptop: printer discovery ports, named after the driver
        let m = |p: &PrinterInfo, h: Option<&str>| matches(p, h, &c);
        assert_eq!(m(&local("EPSON L805 Series", "EPSON L805 Series", "pd_x"), None).as_deref(), Some("EPSON-L805"));
        assert_eq!(m(&local("RICOH MP 2014D DDST", "RICOH MP 2014D DDST", "pd_y"), None).as_deref(), Some("RICOH-2014D"));
        assert_eq!(
            m(&local("TOSHIBA e-STUDIO2829ASeries PCL6", "TOSHIBA e-STUDIO2829ASeries PCL6", "pd_z"), None).as_deref(),
            Some("TOSHIBA-STUDIO2329A")
        );
        // by address only (any driver)
        assert_eq!(m(&local("Copier 2nd floor", "Generic PCL", "IP_10.0.0.26"), Some("10.0.0.26")).as_deref(), Some("TOSHIBA-STUDIO2329A"));
        // unrelated printers stay
        assert_eq!(m(&local("HP LaserJet M404", "HP Universal Printing PCL 6", "IP_10.0.0.90"), Some("10.0.0.90")), None);
        assert_eq!(m(&local("Canon G3010", "Canon G3010 series", "USB001"), None), None);
        assert_eq!(model_numbers("TOSHIBA e-STUDIO2829ASeries PCL6 PS3"), vec!["studio2829aseries".to_string()]);
    }

    /// Read-only look at this PC's printers:  cargo test -- --ignored --nocapture
    #[test]
    #[ignore]
    fn show_this_pc() {
        for p in crate::win::list_printers() {
            println!("{:30} | {:35} | {:40} | {:?}", p.name, p.driver, p.port, port_host(&p.port));
        }
        println!("=> direct: {:?}", find(&cfg()));
    }

    #[test]
    fn skips_virtual_printers() {
        assert!(is_virtual(&local("Microsoft Print to PDF", "Microsoft Print To PDF", "PORTPROMPT:")));
        assert!(is_virtual(&local("RustDesk Printer", "RustDesk v4 Printer Driver", "RustDesk Printer")));
        assert!(is_virtual(&local("AnyDesk Printer", "AnyDesk v4 Printer Driver", "AD_Port")));
        assert!(!is_virtual(&local("EPSON L805 Series", "EPSON L805 Series", "pd_x")));
    }
}
