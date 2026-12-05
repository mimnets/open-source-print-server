//! Printer drivers: list the ones installed on this PC, install one from the vendor's .inf file,
//! and upload one to \\server\print$ (same files + manifest as export-drivers.ps1), so
//! server/register-drivers.sh can register it in Samba.

use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Graphics::Printing::*;

use crate::win::{self, err_text, w};

#[derive(Clone)]
pub struct LocalDriver {
    pub name: String,
    main: Vec<Option<PathBuf>>, // driver, data, config, help - always 4 places
    deps: Vec<PathBuf>,
}

unsafe fn from_w(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

unsafe fn multi_sz(mut p: *const u16) -> Vec<String> {
    let mut out = vec![];
    if p.is_null() {
        return out;
    }
    loop {
        let s = from_w(p);
        if s.is_empty() {
            break;
        }
        p = p.add(s.encode_utf16().count() + 1);
        out.push(s);
    }
    out
}

/// Type 3, 64-bit drivers on this PC that Samba can hand out (no Microsoft/RDP drivers).
pub fn local_drivers() -> Vec<LocalDriver> {
    let env = w("Windows x64");
    let mut out = vec![];
    unsafe {
        let (mut need, mut count) = (0u32, 0u32);
        EnumPrinterDriversW(null(), env.as_ptr(), 3, null_mut(), 0, &mut need, &mut count);
        if need == 0 {
            return out;
        }
        let mut buf = vec![0u8; need as usize];
        if EnumPrinterDriversW(null(), env.as_ptr(), 3, buf.as_mut_ptr(), need, &mut need, &mut count) == 0 {
            return out;
        }
        for d in std::slice::from_raw_parts(buf.as_ptr() as *const DRIVER_INFO_3W, count as usize) {
            let name = from_w(d.pName);
            if d.cVersion != 3 || name.starts_with("Microsoft") || name.starts_with("Remote Desktop") {
                continue;
            }
            let main: Vec<Option<PathBuf>> = [d.pDriverPath, d.pDataFile, d.pConfigFile, d.pHelpFile]
                .iter()
                .map(|p| from_w(*p))
                .map(|s| if s.is_empty() { None } else { Some(PathBuf::from(s)) })
                .collect();
            let files: Vec<PathBuf> = main.iter().flatten().cloned().collect();
            let deps: Vec<PathBuf> = multi_sz(d.pDependentFiles)
                .into_iter()
                .map(|s| {
                    // usually full paths; a bare file name lives next to the driver file
                    let p = PathBuf::from(&s);
                    if p.is_absolute() { p } else { files.first().and_then(|f| f.parent()).map(|dir| dir.join(&s)).unwrap_or(p) }
                })
                .filter(|p| !files.contains(p))
                .collect();
            out.push(LocalDriver { name, main, deps });
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

// ---------------------------------------------------------------- .inf files

fn read_text(path: &Path) -> String {
    let b = fs::read(path).unwrap_or_default();
    if b.len() >= 2 && b[0] == 0xFF && b[1] == 0xFE {
        let u: Vec<u16> = b[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
        String::from_utf16_lossy(&u)
    } else {
        String::from_utf8_lossy(&b).to_string()
    }
}

/// Printer model names in a driver .inf file (64-bit sections preferred).
pub fn inf_models(path: &Path) -> Vec<String> {
    let text = read_text(path);
    let mut sections: Vec<(String, Vec<String>)> = vec![];
    for raw in text.lines() {
        let line = raw.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            sections.push((line[1..line.len() - 1].trim().to_lowercase(), vec![]));
        } else if let Some(s) = sections.last_mut() {
            s.1.push(line.to_string());
        }
    }
    let section = |n: &str| sections.iter().filter(|s| s.0 == n).flat_map(|s| s.1.clone()).collect::<Vec<_>>();
    let strings: Vec<(String, String)> = section("strings")
        .iter()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().trim_matches('"').to_string()))
        .collect();
    let resolve = |s: &str| {
        let s = s.trim();
        if s.starts_with('%') && s.ends_with('%') && s.len() > 2 {
            let key = s[1..s.len() - 1].to_lowercase();
            strings.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap_or_default()
        } else {
            s.trim_matches('"').to_string()
        }
    };
    // [Manufacturer]: %Vendor% = Section, NTamd64  ->  model sections "Section.NTamd64" (or "Section")
    let mut model_sections = vec![];
    for l in section("manufacturer") {
        let Some((_, rhs)) = l.split_once('=') else { continue };
        let parts: Vec<&str> = rhs.split(',').map(str::trim).collect();
        let base = parts[0].to_lowercase();
        let decorated: Vec<String> = parts[1..]
            .iter()
            .filter(|d| d.to_lowercase().starts_with("ntamd64"))
            .map(|d| format!("{base}.{}", d.to_lowercase()))
            .collect();
        if decorated.is_empty() { model_sections.push(base) } else { model_sections.extend(decorated) }
    }
    let mut models: Vec<String> = vec![];
    for s in model_sections {
        for l in section(&s) {
            if let Some((lhs, _)) = l.split_once('=') {
                let m = resolve(lhs);
                if !m.is_empty() && !models.contains(&m) {
                    models.push(m);
                }
            }
        }
    }
    models
}

/// Installs one model of a vendor .inf on this PC (driver store + printer driver).
pub fn install_from_inf(inf: &Path, model: &str) -> Result<(), String> {
    let inf_s = inf.to_string_lossy().to_string();
    let res = win::run("pnputil.exe", &["/add-driver", &inf_s, "/install"], 300);
    if res.code.is_none() {
        return Err("Windows did not finish adding the driver within 5 minutes".into());
    }
    let q = |s: &str| s.replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference='Stop'; try {{ Add-PrinterDriver -Name '{}' -InfPath '{}'; 'OK' }} catch {{ try {{ Add-PrinterDriver -Name '{}'; 'OK' }} catch {{ 'ERROR ' + $_.Exception.Message; exit 1 }} }}",
        q(model), q(&inf_s), q(model)
    );
    let r = win::powershell(&script, 300);
    if r.code == Some(0) {
        Ok(())
    } else {
        Err(r.output.lines().find_map(|l| l.strip_prefix("ERROR ")).unwrap_or(&r.output).to_string())
    }
}

/// Best matching model for a printer name like "TOSHIBA-STUDIO2329A" (most shared words/digits).
pub fn best_match(printer: &str, models: &[String]) -> usize {
    match_scored(printer, models).map(|(i, _)| i).unwrap_or(0)
}

/// The model that shares at least one word (brand or model number) with the printer name.
pub fn matching(printer: &str, models: &[String]) -> Option<usize> {
    match_scored(printer, models).filter(|(_, s)| *s >= 10).map(|(i, _)| i)
}

fn match_scored(printer: &str, models: &[String]) -> Option<(usize, usize)> {
    let words: Vec<String> = printer
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| s.len() >= 3)
        .map(String::from)
        .collect();
    let score = |m: &String| {
        let m = m.to_lowercase();
        let mut s = words.iter().filter(|wd| m.contains(wd.as_str())).count() * 10;
        if m.contains("pcl6") || m.contains("pcl 6") {
            s += 2;
        }
        s
    };
    models.iter().enumerate().map(|(i, m)| (i, score(m))).max_by_key(|&(_, s)| s)
}

// ---------------------------------------------------------------- upload to \\server\print$

fn can_write(share: &str) -> bool {
    let probe = format!(r"{share}\x64\upload-test-{}.tmp", std::process::id());
    let ok = fs::write(&probe, b"x").is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

/// Opens \\host\print$ for writing with the print-admin login. Tries every host (name, IP):
/// Windows allows one login per server name (error 1219), so the IP often works when the
/// name is already used for printing with another login. Returns the share path.
pub fn open_print_share(hosts: &[String], server: &str, user: &str, pass: &str) -> Result<String, String> {
    let mut why = String::from("no server address");
    for h in hosts {
        let share = format!(r"\\{h}\print$");
        if can_write(&share) {
            return Ok(share);
        }
        let remote = w(&share);
        let user_full = if user.contains('\\') { user.to_string() } else { format!(r"{server}\{user}") };
        let u = w(&user_full);
        let p = w(pass);
        let code = unsafe {
            use windows_sys::Win32::NetworkManagement::WNet::*;
            let mut nr: NETRESOURCEW = std::mem::zeroed();
            nr.dwType = RESOURCETYPE_DISK;
            nr.lpRemoteName = remote.as_ptr() as *mut u16;
            WNetAddConnection2W(&nr, p.as_ptr(), u.as_ptr(), CONNECT_TEMPORARY)
        };
        match code {
            0 if can_write(&share) => return Ok(share),
            0 => {
                why = format!("'{user}' logged in but may not upload drivers: it is not a print admin. \
                               On the server: sudo /opt/printsrv/server/add-user.sh --printadmin {user}");
                unsafe {
                    windows_sys::Win32::NetworkManagement::WNet::WNetCancelConnection2W(remote.as_ptr(), 0, 1);
                }
            }
            1326 | 86 => return Err("wrong print-admin username or password".into()),
            1219 => why = "this PC is already connected to the server with another login (error 1219)".into(),
            e => why = err_text(e),
        }
    }
    Err(why)
}

/// Copies the driver's files to <share>\x64 and writes the manifest for register-drivers.sh.
/// Returns (number of files, warnings).
pub fn upload(d: &LocalDriver, share: &str) -> Result<(usize, Vec<String>), String> {
    let x64 = format!(r"{share}\x64");
    let manifests = format!(r"{share}\vcl-manifests");
    fs::create_dir_all(&manifests).map_err(|e| format!("cannot create {manifests}: {e}"))?;
    let mut warnings = vec![];
    let mut count = 0;
    let mut all: Vec<&PathBuf> = d.main.iter().flatten().chain(d.deps.iter()).collect();
    all.sort();
    all.dedup();
    for f in all {
        let in_store = f
            .parent()
            .map(|p| p.to_string_lossy().to_lowercase().ends_with(r"\x64\3"))
            .unwrap_or(false);
        if !in_store {
            warnings.push(format!("file in a sub-folder, skipped: {}", f.display()));
            continue;
        }
        let leaf = f.file_name().unwrap_or_default().to_string_lossy().to_string();
        fs::copy(f, format!(r"{x64}\{leaf}")).map_err(|e| format!("copy {leaf}: {e}"))?;
        count += 1;
    }
    let leaf = |p: Option<&PathBuf>| p.and_then(|p| p.file_name()).map(|s| s.to_string_lossy().to_string());
    let main: Vec<String> = d.main.iter().map(|p| leaf(p.as_ref()).unwrap_or_else(|| "NULL".into())).collect();
    let deps: Vec<String> = d.deps.iter().filter_map(|p| leaf(Some(p))).collect();
    // Name:DriverFile:DataFile:ConfigFile:HelpFile:LanguageMonitor:DefaultDataType:DependentFiles
    // Language monitor NULL on purpose (Point and Print from Samba cannot install monitors).
    let spec = format!("{}:{}:{}:{}:{}:NULL:RAW:{}\n", d.name, main[0], main[1], main[2], main[3], deps.join(","));
    let safe: String = d.name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    fs::write(format!(r"{manifests}\{safe}.txt"), spec).map_err(|e| format!("manifest: {e}"))?;
    Ok((count, warnings))
}

#[cfg(test)]
mod tests {
    #[test]
    fn inf_models_and_match() {
        let dir = std::env::temp_dir().join(format!("printsrv-inf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inf = dir.join("t.inf");
        std::fs::write(
            &inf,
            "[Version]\r\nClass=Printer\r\n[Manufacturer]\r\n%TSB%=TOSHIBA,NTamd64\r\n\
             [TOSHIBA.NTamd64]\r\n\"TOSHIBA e-STUDIO2829ASeries PCL6\" = A.GPD, X\r\n%M2% = B.GPD, Y\r\n\
             [Strings]\r\nTSB=\"Toshiba\"\r\nM2=\"TOSHIBA e-STUDIO5528A PS3\"\r\n",
        )
        .unwrap();
        let m = super::inf_models(&inf);
        assert_eq!(m, vec!["TOSHIBA e-STUDIO2829ASeries PCL6".to_string(), "TOSHIBA e-STUDIO5528A PS3".to_string()]);
        assert_eq!(super::best_match("RICOH-2014D", &m), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn matching_needs_a_shared_word() {
        let local: Vec<String> = ["TOSHIBA e-STUDIO2829ASeries PCL6", "RICOH MP 2014D DDST", "EPSON L805 Series"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(super::matching("RICOH-2014D", &local), Some(1));
        assert_eq!(super::matching("EPSON-L805", &local), Some(2));
        assert_eq!(super::matching("TOSHIBA-STUDIO2329A", &local), Some(0));
        assert_eq!(super::matching("HP-M402", &local), None);
    }
}
