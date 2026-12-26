//! What the setup does. Runs on a worker thread and reports every line to the window
//! (and to the log file in C:\ProgramData\VCL-Printers).
//!
//! Same steps as setup-printers.ps1: clean out an old/unfinished setup, Point and Print policy,
//! printers for all users, IPP printers with Windows' own driver, default printer, scan drive.

use std::fs::{self, File};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

use winreg::enums::*;
use winreg::RegKey;

use crate::win;

pub const LOG_DIR: &str = r"C:\ProgramData\VCL-Printers";

// ---------------------------------------------------------------- messages to the window

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Step,
    Ok,
    Warn,
    Fail,
    Info,
}

pub enum Msg {
    /// A line for the log of a tab (0 = Set up this PC, 1 = Printer drivers).
    Line(u8, Kind, String),
    /// Result of the checks at start (with the printer list, fresh from the server if it answered).
    Checked(Checks, Option<Config>),
    /// Login typed in the window was refused: ask again.
    LoginRefused(String),
    /// Setup finished; number of problems.
    Finished(u32),
    /// "Check drivers again" finished; number of problems.
    Rechecked(u32),
    /// "Scanner setup / fix" finished; number of problems.
    ScannerDone(u32),
    /// "Remove old printers" finished; number of problems.
    CleanedUp(u32),
    /// Admin tab: logged in to the dashboard; printers (name, text) and drivers on this PC.
    AdminReady(Vec<(String, String)>, Vec<String>),
    /// Admin tab: a job ended (true = success).
    AdminDone(bool),
    /// Scan tab: check finished; the copier folders found (empty = share not reachable).
    ScanDone(Vec<String>),
}

#[derive(Clone, Default)]
pub struct Checks {
    pub ok: bool,          // server found and printers to set up: setup can start
    pub target: String,    // name or IP used to reach the server
    pub login_ok: bool,    // this Windows user (or a saved login) works on the server
    pub unfinished: bool,  // last setup on this PC did not finish
    pub summary: String,   // "Server ... · Printers ..."
    /// Old printers on this PC that print straight to a printsrv printer: (local name, printsrv name)
    pub direct: Vec<(String, String)>,
}

pub struct Reporter {
    pub pane: u8,
    tx: Sender<Msg>,
    notice: native_windows_gui::NoticeSender,
    log: Option<File>,
    pub failures: u32,
}

impl Reporter {
    pub fn new(tx: Sender<Msg>, notice: native_windows_gui::NoticeSender, log: Option<File>) -> Self {
        Reporter { pane: 0, tx, notice, log, failures: 0 }
    }
    pub fn send(&mut self, m: Msg) {
        let _ = self.tx.send(m);
        self.notice.notice();
    }
    pub fn line(&mut self, k: Kind, text: impl Into<String>) {
        let text = text.into();
        if k == Kind::Fail {
            self.failures += 1;
        }
        if let Some(f) = self.log.as_mut() {
            let tag = match k { Kind::Step => "==>", Kind::Ok => "OK  ", Kind::Warn => "WARN", Kind::Fail => "FAIL", Kind::Info => "    " };
            let _ = writeln!(f, "{tag} {text}");
        }
        self.send(Msg::Line(self.pane, k, text));
    }
    /// A detail for the log file, not shown in the window.
    pub fn log_only(&mut self, t: &str) {
        if let Some(f) = self.log.as_mut() {
            let _ = writeln!(f, "     {t}");
        }
    }
    pub fn step(&mut self, t: impl Into<String>) { self.line(Kind::Step, t) }
    pub fn ok(&mut self, t: impl Into<String>) { self.line(Kind::Ok, t) }
    pub fn warn(&mut self, t: impl Into<String>) { self.line(Kind::Warn, t) }
    pub fn fail(&mut self, t: impl Into<String>) { self.line(Kind::Fail, t) }
    pub fn info(&mut self, t: impl Into<String>) { self.line(Kind::Info, t) }
}

pub fn open_log() -> Option<File> {
    fs::create_dir_all(LOG_DIR).ok()?;
    let ts = local_timestamp();
    File::create(Path::new(LOG_DIR).join(format!("setup-{ts}.log"))).ok()
}

pub fn open_admin_log() -> Option<File> {
    fs::create_dir_all(LOG_DIR).ok()?;
    File::create(Path::new(LOG_DIR).join(format!("drivers-{}.log", local_timestamp()))).ok()
}

fn local_timestamp() -> String {
    // yyyyMMdd-HHmmss without extra crates: ask Windows' clock via the file time of a new file
    // is overkill; seconds since 1970 are unique and sort correctly too.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("exe-{secs}")
}

// ---------------------------------------------------------------- configuration (from the ZIP)

#[derive(Clone)]
pub struct Printer {
    pub name: String,
    pub mode: String,   // smb = vendor driver from the server, ipp = Windows' own IPP driver
    pub default: bool,
    pub driver: String, // Windows driver on the server (smb), may be empty
    pub device_host: String, // the printer's own address (from the server), may be empty
    pub model: String,       // make and model (from the server), may be empty
}

#[derive(Clone)]
pub struct Config {
    pub server: String,
    pub ip: String,
    pub port: u16,      // dashboard (HTTPS)
    pub cert: String,   // SHA-256 of the dashboard certificate (site.ini)
    pub printers: Vec<Printer>,
    pub scan_drive: String,
    pub scan_folders: Vec<String>, // one folder per copier inside the "scan" share (from the server)
    pub scan_account: String,      // the copiers' login for scan to folder
    pub smb1: bool,                // server accepts SMB1 (old copiers)
}

impl Config {
    pub fn smb(&self) -> impl Iterator<Item = &Printer> { self.printers.iter().filter(|p| p.mode == "smb") }
    pub fn ipp(&self) -> impl Iterator<Item = &Printer> { self.printers.iter().filter(|p| p.mode == "ipp") }
    pub fn hosts(&self) -> Vec<String> {
        let mut h = vec![self.server.clone(), format!("{}.local", self.server)];
        if !self.ip.is_empty() && !h.contains(&self.ip) {
            h.push(self.ip.clone());
        }
        h
    }
}

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
fn valid_host(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

/// site.ini (server name + IP) and printers.csv (printer list) come with the dashboard ZIP.
pub fn load_config() -> Result<Config, String> {
    let dir = exe_dir();
    let mut cfg = Config {
        server: "printsrv".into(),
        ip: String::new(),
        port: 8631,
        cert: String::new(),
        printers: vec![],
        scan_drive: "S".into(),
        scan_folders: vec![],
        scan_account: "scanner".into(),
        smb1: false,
    };
    if let Ok(ini) = fs::read_to_string(dir.join("site.ini")) {
        for line in ini.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim();
                match k.trim() {
                    "server" if valid_host(v) => cfg.server = v.to_string(),
                    "ip" if valid_host(v) => cfg.ip = v.to_string(),
                    "dashboard_port" => cfg.port = v.parse().unwrap_or(8631),
                    "cert_sha256" if v.chars().all(|c| c.is_ascii_hexdigit()) => cfg.cert = v.to_string(),
                    _ => {}
                }
            }
        }
    }
    // No printers.csv: the list is fetched from the server at start (run_checks).
    let Ok(csv) = fs::read_to_string(dir.join("printers.csv")) else { return Ok(cfg) };
    let mut lines = csv.lines();
    let header: Vec<String> = lines.next().unwrap_or("").split(',').map(|s| s.trim().to_lowercase()).collect();
    let col = |n: &str| header.iter().position(|h| h == n);
    let (c_name, c_mode, c_def, c_drv) = (col("name"), col("windows_mode"), col("default"), col("windows_driver"));
    for line in lines {
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        let get = |c: Option<usize>| c.and_then(|i| f.get(i)).copied().unwrap_or("");
        let name = get(c_name);
        if !valid_name(name) {
            continue;
        }
        let mode = get(c_mode).to_lowercase();
        if mode != "smb" && mode != "ipp" {
            continue;
        }
        cfg.printers.push(Printer {
            name: name.to_string(),
            mode,
            default: get(c_def) == "1",
            driver: get(c_drv).to_string(),
            device_host: String::new(),
            model: String::new(),
        });
    }
    Ok(cfg)
}

/// Current printer list from the dashboard (public, like the setup ZIP). None = not reachable.
/// Also takes the scan folder settings into `cfg`.
pub fn fetch_printers(cfg: &mut Config, host: &str) -> Result<Vec<Printer>, String> {
    let mut api = crate::http::Api::new(host, cfg.port, &cfg.cert)?;
    let reply = api.get("/api/pc-setup")?;
    let j = reply.json();
    if let Some(f) = j["scan_folders"].as_array() {
        cfg.scan_folders = f.iter().filter_map(|x| x.as_str()).filter(|x| valid_name(x)).map(String::from).collect();
    }
    if let Some(a) = j["scan_account"].as_str() {
        cfg.scan_account = a.to_string();
    }
    cfg.smb1 = j["smb1"].as_bool().unwrap_or(false);
    let list = j["printers"].as_array().ok_or(format!("unexpected answer (HTTP {})", reply.status))?;
    Ok(list
        .iter()
        .filter_map(|p| {
            let name = p["name"].as_str()?.to_string();
            let mode = p["windows_mode"].as_str().unwrap_or("smb").to_string();
            (valid_name(&name) && (mode == "smb" || mode == "ipp")).then(|| Printer {
                name,
                mode,
                default: p["default"].as_bool().unwrap_or(false),
                driver: p["windows_driver"].as_str().unwrap_or("").to_string(),
                device_host: p["device_host"].as_str().unwrap_or("").to_string(),
                model: p["model"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect())
}

// ---------------------------------------------------------------- helpers

fn port_open(host: &str, port: u16) -> bool {
    let Ok(addrs) = (host, port).to_socket_addrs() else { return false };
    addrs.filter(|a| a.is_ipv4()).any(|a| TcpStream::connect_timeout(&a, Duration::from_secs(3)).is_ok())
}

fn resolve(host: &str) -> Option<String> {
    (host, 445).to_socket_addrs().ok()?.find(|a| a.is_ipv4()).map(|a| a.ip().to_string())
}

/// Does this text (printer name, port, server) point to printsrv?
pub fn is_printsrv(text: &str, hosts: &[String]) -> bool {
    let t = text.to_lowercase();
    if t.ends_with("(printsrv)") {
        return true;
    }
    for h in hosts {
        let h = h.to_lowercase();
        let mut from = 0;
        while let Some(i) = t[from..].find(&h) {
            let s = from + i;
            let e = s + h.len();
            let before = t[..s].chars().last();
            let after = t[e..].chars().next();
            let b_ok = matches!(before, None | Some('\\') | Some('/') | Some(',') | Some('@'));
            let a_ok = matches!(after, None | Some('\\') | Some('/') | Some(',') | Some(':'));
            if b_ok && a_ok {
                return true;
            }
            from = s + 1;
        }
    }
    false
}

fn last_run_unfinished() -> bool {
    let dir = Path::new(LOG_DIR);
    if dir.join("setup-unfinished.flag").exists() {
        return true;
    }
    let mut logs: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with("setup-") && n.ends_with(".log")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    logs.sort();
    match logs.last() {
        Some((_, p)) => {
            let text = fs::read(p).map(|b| String::from_utf8_lossy(&b).replace('\0', "")).unwrap_or_default();
            !(text.contains("SUCCESS - ") || text.contains("FINISHED WITH"))
        }
        None => false,
    }
}

fn login_works(target: &str) -> bool {
    let t = target.to_string();
    win::with_timeout(30, move || login_works_inner(&t)).unwrap_or(false)
}

fn login_works_inner(target: &str) -> bool {
    win::disconnect_ipc(target);
    let ok = win::connect_ipc(target, None, None) == 0;
    win::disconnect_ipc(target);
    ok
}

fn restart_spooler(r: &mut Reporter, clear_jobs: bool) {
    win::run("net", &["stop", "spooler", "/y"], 60);
    if clear_jobs {
        let dir = Path::new(&std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()))
            .join(r"System32\spool\PRINTERS");
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let _ = fs::remove_file(e.path());
        }
    }
    let res = win::run("net", &["start", "spooler"], 60);
    if res.code != Some(0) && !res.output.contains("already") {
        r.warn(format!("print spooler start: {}", res.output));
    }
    std::thread::sleep(Duration::from_secs(2));
}

fn printui(args: &[&str]) {
    let mut a = vec!["printui.dll,PrintUIEntry"];
    a.extend_from_slice(args);
    win::run("rundll32.exe", &a, 120);
}

// ---------------------------------------------------------------- 1. checks at start

/// Finds the server, checks the drivers on it and whether this Windows user can log in.
pub fn run_checks(cfg: &Result<Config, String>, r: &mut Reporter) -> (Checks, Option<Config>) {
    let mut c = Checks::default();
    let mut cfg = match cfg {
        Ok(cfg) => cfg.clone(),
        Err(e) => {
            r.fail(e.clone());
            return (c, None);
        }
    };
    let c2 = checks_inner(&mut cfg, &mut c, r);
    (c2, Some(cfg))
}

fn checks_inner(cfg: &mut Config, c: &mut Checks, r: &mut Reporter) -> Checks {
    // Server reachable?
    r.step(format!("Finding the print server {}", cfg.server));
    if let Some(ip) = resolve(&cfg.server).filter(|_| port_open(&cfg.server, 445)) {
        c.target = cfg.server.clone();
        r.ok(format!("{} = {ip}, answers", cfg.server));
    } else if !cfg.ip.is_empty() && port_open(&cfg.ip, 445) {
        c.target = cfg.ip.clone();
        r.warn(format!("the name {} does not work on this PC - using the IP {}", cfg.server, cfg.ip));
    } else {
        r.fail(format!("the print server does not answer ({} / {}, port 445)", cfg.server, if cfg.ip.is_empty() { "no IP" } else { &cfg.ip }));
        r.info("What to do: check that this PC is on the office network (cable or");
        r.info("office Wi-Fi), that the server is on, and that the dashboard opens");
        r.info("in the browser. Then click Retry.");
        r.info("No print server yet? 'Setup guides (web)' shows how to install one.");
        return c.clone();
    }

    // Printer list: fresh from the server (so drivers linked a minute ago count), else the ZIP's
    r.step("Getting the printer list");
    match fetch_printers(cfg, &c.target) {
        Ok(list) if !list.is_empty() => {
            cfg.printers = list;
            r.ok("current list from the server");
        }
        Ok(_) => r.warn("the server lists no printers for Windows"),
        Err(e) if !cfg.printers.is_empty() => r.warn(format!("from the setup files (server: {e})")),
        Err(e) => r.fail(format!("no printer list: {e}")),
    }
    if cfg.printers.is_empty() {
        r.info("What to do: add the printers on the dashboard (Printers > Add printer),");
        r.info("then click Retry.");
        return c.clone();
    }
    let names: Vec<_> = cfg.printers.iter().map(|p| p.name.clone()).collect();
    r.ok(format!("{} printer(s): {}", names.len(), names.join(", ")));

    // Old printers that print straight to the same devices (past the server)
    c.direct = crate::direct::find(cfg);
    if !c.direct.is_empty() {
        r.step("Old printers on this PC that print past the server");
        for (local, srv) in &c.direct {
            r.warn(format!("\"{local}\"  (same device as {srv})"));
        }
        r.info("Their pages are not counted. They are removed after setup, once the same");
        r.info("printer works through printsrv (box below - untick it to keep them).");
    }
    if cfg.ipp().next().is_some() {
        if port_open(&c.target, 631) {
            r.ok("printing port 631 answers (needed for the IPP printers)");
        } else {
            r.warn("port 631 does not answer - the IPP printers may fail (server firewall?)");
        }
    }
    c.summary = format!("Server: {} ({})   ·   Printers: {}", cfg.server, c.target, names.join(", "));

    // Drivers on the server (may need the login; then checked again during setup)
    r.step("Checking the printer drivers on the server");
    check_drivers(cfg, &c.target.clone(), r, false);

    // Last run unfinished?
    c.unfinished = last_run_unfinished();
    if c.unfinished {
        r.warn("the last setup on this PC did not finish - its leftovers will be cleaned out first");
    }

    // Login
    r.step(format!("Login to {} for Windows user {}", cfg.server, std::env::var("USERNAME").unwrap_or_default()));
    c.login_ok = login_works(&c.target);
    if c.login_ok {
        r.ok("this Windows user can log in - no password needed");
    } else {
        r.info("this Windows user has no login on the server yet: type the");
        r.info("printsrv username and password (dashboard > Users) below.");
    }
    c.ok = true;
    c.clone()
}

/// Checks that every "smb" printer's driver is installed on the server.
/// Returns false only when the list could be read and a driver is missing.
fn check_drivers(cfg: &Config, target: &str, r: &mut Reporter, after_login: bool) -> bool {
    if cfg.smb().next().is_none() {
        r.ok("no vendor drivers needed (all printers use Windows' own IPP driver)");
        return true;
    }
    match win::server_drivers_timeout(target, 20) {
        Ok(list) => {
            let mut all = true;
            for p in cfg.smb() {
                if p.driver.is_empty() {
                    r.info(format!("{}: driver name not known (dashboard) - checked when it is added", p.name));
                } else if list.iter().any(|d| d.eq_ignore_ascii_case(&p.driver)) {
                    r.ok(format!("{}: driver \"{}\" is on the server", p.name, p.driver));
                } else {
                    all = false;
                    r.fail(format!("{}: driver \"{}\" is NOT on the server", p.name, p.driver));
                    r.info("   This printer is skipped. What to do: dashboard > Add printer >");
                    r.info("   driver upload (upload-driver.bat), then dashboard > Printers >");
                    r.info("   Register uploaded drivers. Then run this setup again.");
                }
            }
            all
        }
        Err(e) if !after_login => {
            r.info(format!("the driver list needs the login - checked after login ({})", win::err_text(e)));
            true
        }
        Err(e) => {
            r.warn(format!("could not read the driver list: {} - each printer is checked when added", win::err_text(e)));
            true
        }
    }
}

// ---------------------------------------------------------------- 2. setup

pub struct Login {
    pub user: String,
    pub pass: String,
    /// Dashboard login (user, password): create this printsrv user first (or reset its password).
    pub create: Option<(String, String)>,
}

/// Saves and tests a typed login. Err = refused (message for the window).
fn save_typed_login(cfg: &Config, target: &str, l: &Login, r: &mut Reporter) -> Result<(), String> {
    r.step(format!("Saving the printsrv login for {}", l.user));
    let user = if l.user.contains('\\') { l.user.clone() } else { format!("{}\\{}", cfg.server, l.user) };
    let mut hosts = vec![cfg.server.clone()];
    if !cfg.ip.is_empty() && cfg.ip != cfg.server {
        hosts.push(cfg.ip.clone());
    }
    for h in &hosts {
        win::disconnect_ipc(h);
        if let Err(e) = win::save_login(h, &user, &l.pass) {
            return Err(format!("could not save the login: {}", win::err_text(e)));
        }
    }
    let code = win::connect_ipc(target, None, None);
    win::disconnect_ipc(target);
    if code == 0 {
        r.ok(format!("login saved for {} - Windows will not ask again", l.user));
        Ok(())
    } else {
        for h in &hosts {
            win::delete_login(h);
        }
        // 1326 = wrong user name or password
        let why = if code == 1326 || code == 86 {
            "Wrong printsrv username or password (this is the person's account from dashboard > Users, not the dashboard 'admin')".to_string()
        } else {
            win::err_text(code)
        };
        r.warn(format!("login refused: {why}"));
        Err(why)
    }
}

fn clean_old_setup(cfg: &Config, r: &mut Reporter) {
    r.step("Removing the old printsrv setup on this PC");
    let hosts = cfg.hosts();
    restart_spooler(r, true);
    r.ok("print spooler emptied (stuck print jobs removed)");

    // Printer connections for all users (printui /ga), also half-added ones
    let conn = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SYSTEM\CurrentControlSet\Control\Print\Connections");
    if let Ok(conn) = conn {
        let keys: Vec<String> = conn.enum_keys().flatten().collect();
        for k in keys {
            let parts: Vec<&str> = k.split(',').collect(); // ",,server,QUEUE"
            if parts.len() >= 4 && is_printsrv(&format!(r"\\{}\", parts[2]), &hosts) {
                let unc = format!(r"\\{}\{}", parts[2], parts[3]);
                printui(&["/gd", &format!("/n{unc}"), "/q"]);
                r.ok(format!("removed for all users: {unc}"));
            }
        }
    }
    // This user's connections and local printers that point to printsrv
    for p in win::list_printers() {
        if is_printsrv(&p.name, &hosts) || is_printsrv(&p.port, &hosts) || is_printsrv(&p.server, &hosts) {
            match win::remove_printer(&p.name) {
                Ok(()) => r.ok(format!("removed printer: {}", p.name)),
                Err(e) => r.warn(format!("could not remove {}: {}", p.name, win::err_text(e))),
            }
        }
    }
    // Their ports (Windows has no simple API for this; PowerShell's PrintManagement does it)
    let pats: Vec<String> = hosts
        .iter()
        .flat_map(|h| [format!("'*//{h}:*'"), format!("'*//{h}/*'"), format!("'\\\\{h}\\*'")])
        .collect();
    let script = format!(
        "$p=@({}); Get-PrinterPort -EA SilentlyContinue | Where-Object {{ $n=$_.Name; @($p | Where-Object {{ $n -like $_ }}).Count }} | ForEach-Object {{ Remove-PrinterPort -Name $_.Name -EA SilentlyContinue; 'removed port: ' + $_.Name }}",
        pats.join(",")
    );
    let res = win::powershell(&script, 60);
    for l in res.output.lines().filter(|l| l.starts_with("removed port")) {
        r.ok(l.to_string());
    }
    r.ok("old printsrv setup removed - setting up fresh");
}

/// The print spooler must start with Windows: when it is set to "Manual" (some "speed-up"
/// tools do that) every printer shows "Not connected" after a restart. Also makes Windows
/// restart it by itself if it ever stops.
fn ensure_spooler_starts(r: &mut Reporter) {
    r.step("Print spooler starts with Windows");
    let res = win::run("sc.exe", &["config", "spooler", "start=", "auto"], 30);
    let _ = win::run("sc.exe", &["failure", "spooler", "reset=", "86400", "actions=", "restart/5000/restart/10000/restart/30000"], 30);
    if res.code == Some(0) {
        r.ok("print spooler: starts automatically, restarts by itself if it stops");
    } else {
        r.warn(format!("could not set the print spooler to start automatically: {}", res.output.trim()));
        r.info("   Printers may show 'Not connected' after a restart: services.msc > Print Spooler >");
        r.info("   Startup type: Automatic.");
    }
}

fn set_policy(cfg: &Config, r: &mut Reporter) {
    r.step(format!("Point and Print policy (drivers only from {})", cfg.server));
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let mut errors = vec![];
    let mut put = |path: &str, name: &str, v: u32| {
        if let Err(e) = hklm.create_subkey(path).and_then(|(k, _)| k.set_value(name, &v)) {
            errors.push(format!("{name}: {e}"));
        }
    };
    let pp = r"SOFTWARE\Policies\Microsoft\Windows NT\Printers\PointAndPrint";
    put(pp, "Restricted", 1);
    put(pp, "TrustedServers", 1);
    put(pp, "InForest", 0);
    put(pp, "NoWarningNoElevationOnInstall", 1);
    put(pp, "UpdatePromptSettings", 2);
    put(pp, "RestrictDriverInstallationToAdministrators", 0);
    // Samba cannot render jobs for the client ("render on server" gives error 0x6d1)
    put(r"SOFTWARE\Policies\Microsoft\Windows NT\Printers", "ForceCSREMFDespooling", 0);
    // Windows 11 22H2+ prints over RPC/TCP by default; Samba needs named pipes
    put(r"SOFTWARE\Policies\Microsoft\Windows NT\Printers\RPC", "RpcUseNamedPipeProtocol", 1);
    let list = format!("{0};{0}.local;{1}", cfg.server, if cfg.ip.is_empty() { &cfg.server } else { &cfg.ip });
    if let Err(e) = hklm.create_subkey(pp).and_then(|(k, _)| k.set_value("ServerList", &list)) {
        errors.push(format!("ServerList: {e}"));
    }
    if errors.is_empty() {
        r.ok(format!("drivers install without questions only from: {list}"));
        r.ok("Samba settings: client-side rendering, named pipes (Windows 11)");
    } else {
        for e in errors {
            r.fail(format!("policy {e}"));
        }
    }
}

/// The printsrv printers on this PC, by the name Windows shows (\\server\NAME or NAME (printsrv)).
pub fn printsrv_printers(cfg: &Config) -> Vec<String> {
    let hosts = cfg.hosts();
    let mut v: Vec<String> = win::list_printers()
        .into_iter()
        .map(|p| p.name)
        .filter(|n| is_printsrv(n, &hosts))
        .collect();
    // Connections for all users (printui /ga): this program (administrator) may not list them
    // until the next sign-in, although the person at the screen already sees and uses them.
    if let Ok(conn) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SYSTEM\CurrentControlSet\Control\Print\Connections") {
        for k in conn.enum_keys().flatten() {
            let parts: Vec<&str> = k.split(',').collect(); // ",,server,QUEUE"
            if parts.len() >= 4 && is_printsrv(&format!(r"\\{}\", parts[2]), &hosts) {
                let unc = format!(r"\\{}\{}", parts[2], parts[3]);
                if !v.iter().any(|n| n.eq_ignore_ascii_case(&unc)) {
                    v.push(unc);
                }
            }
        }
    }
    v.sort_by_key(|n| n.to_lowercase());
    v
}

/// Opens the printer's classic "Printing preferences" dialog (all the vendor's tabs). Some vendor
/// drivers (e.g. Toshiba) show only "SystemSettings.ViewModel.SettingEntry" on the Windows 11
/// Settings page; this dialog works for them. Preferences belong to the user, and this program
/// runs as administrator (maybe with another account), so the dialog is started by a short
/// scheduled task as the user who is signed in at the screen.
pub fn open_preferences(printer: &str) -> Result<(), String> {
    if printer.is_empty() || printer.contains(['"', '\'', '`', '$']) {
        return Err("invalid printer name".into());
    }
    let arg = format!(r#"/c start "" rundll32.exe printui.dll,PrintUIEntry /e /n "{printer}""#);
    if let Err(msg) = start_as_user("printsrv-preferences", &arg) {
        // no scheduled task: open it from here (as the administrator's Windows user)
        return match std::process::Command::new("rundll32.exe")
            .args(["printui.dll,PrintUIEntry", "/e", "/n", printer])
            .spawn()
        {
            Ok(_) => Err(format!("opened as the administrator's Windows user instead ({msg})")),
            Err(e) => Err(format!("{msg}; {e}")),
        };
    }
    Ok(())
}

/// Runs `cmd.exe <arg>` as the signed-in (console) user without administrator rights, through a
/// short scheduled task. This program runs as administrator, and Windows keeps an administrator's
/// drive letters and windows apart from the user's normal ones. `arg` must not contain a '.
pub fn start_as_user(task: &str, arg: &str) -> Result<(), String> {
    if arg.contains('\'') || !task.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("invalid command".into());
    }
    let script = format!(
        r#"$ErrorActionPreference='Stop'
try {{
  $u = (Get-CimInstance Win32_ComputerSystem).UserName
  if (-not $u) {{ $u = "$env:USERDOMAIN\$env:USERNAME" }}
  $a = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument '{arg}'
  $p = New-ScheduledTaskPrincipal -UserId $u -LogonType Interactive -RunLevel Limited
  # Windows' default: tasks do not start on battery (laptops)
  $s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 1)
  Register-ScheduledTask -TaskName '{task}' -Action $a -Principal $p -Settings $s -Force | Out-Null
  Start-ScheduledTask -TaskName '{task}'
  $ran = $false
  for ($i = 0; $i -lt 20; $i++) {{
    Start-Sleep -Milliseconds 500
    $info = Get-ScheduledTaskInfo -TaskName '{task}'
    if ($info.LastTaskResult -eq 0 -and $info.LastRunTime -gt (Get-Date).AddMinutes(-2)) {{ $ran = $true; break }}
  }}
  if ($ran) {{ 'RESULT-OK' }} else {{ 'RESULT-FAIL the task as ' + $u + ' did not run (result ' + $info.LastTaskResult + ')' }}
}} catch {{ 'RESULT-FAIL ' + $_.Exception.Message }}
Unregister-ScheduledTask -TaskName '{task}' -Confirm:$false -EA SilentlyContinue"#
    );
    let res = win::powershell(&script, 30);
    if res.output.contains("RESULT-OK") {
        return Ok(());
    }
    Err(res.output.replace("RESULT-FAIL", " ").split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The name this printer has on this PC: \\server\NAME, or NAME (printsrv) (IPP, also the
/// fallback when the server's driver did not work).
fn installed_name(p: &Printer, target: &str, have: &[String]) -> Option<String> {
    let unc = format!(r"\\{target}\{}", p.name);
    let ipp = format!("{} (printsrv)", p.name);
    let order = if p.mode == "smb" { [unc, ipp] } else { [ipp, unc] };
    order.into_iter().find(|n| have.contains(&n.to_lowercase()))
}

/// Removes old direct printers - each only if the same printer now works through printsrv.
fn remove_direct_printers(cfg: &Config, target: &str, direct: &[(String, String)], r: &mut Reporter) {
    if direct.is_empty() {
        return;
    }
    r.step("Removing old printers that print past the server");
    let have: Vec<String> = win::list_printers().into_iter().map(|p| p.name.to_lowercase()).collect();
    for (local, srv) in direct {
        let Some(p) = cfg.printers.iter().find(|p| &p.name == srv) else { continue };
        let Some(via) = installed_name(p, target, &have) else {
            r.warn(format!("kept \"{local}\": {srv} is not set up through printsrv yet"));
            continue;
        };
        match win::remove_printer(local) {
            Ok(()) => r.ok(format!("removed \"{local}\" - use \"{via}\" instead")),
            Err(e) => r.warn(format!("could not remove \"{local}\": {}", win::err_text(e))),
        }
    }
    // the default printer may have been one of them
    if let Some((_, name)) = wanted_default(cfg, target) {
        let _ = win::set_default_printer(&name);
    }
}

/// Printers that changed on the server: removed there, or switched between "driver from the
/// server" (\\server\NAME) and "Windows' own IPP driver" (NAME (printsrv)).
fn remove_stale(cfg: &Config, r: &mut Reporter) {
    let hosts = cfg.hosts();
    let smb: Vec<String> = cfg.smb().map(|p| p.name.to_lowercase()).collect();
    let ipp: Vec<String> = cfg.ipp().map(|p| p.name.to_lowercase()).collect();
    let mut first = true;
    for p in win::list_printers() {
        let n = p.name.to_lowercase();
        let is_unc = n.starts_with(r"\\");
        let stale = if let Some(q) = n.strip_suffix(" (printsrv)") {
            !ipp.iter().any(|x| x == q) && !smb.iter().any(|x| x == q)
        } else if is_unc && is_printsrv(&p.name, &hosts) {
            let q = n.rsplit('\\').next().unwrap_or("");
            !smb.iter().any(|x| x == q)
        } else {
            false
        };
        if !stale {
            continue;
        }
        if first {
            r.step("Removing printers that changed on the server");
            first = false;
        }
        if is_unc {
            printui(&["/gd", &format!("/n{}", p.name), "/q"]); // the "for all users" part
        }
        match win::remove_printer(&p.name) {
            Ok(()) => r.ok(format!("removed {}", p.name)),
            Err(e) if is_unc && e == 1801 => r.ok(format!("removed {}", p.name)), // already gone via printui
            Err(e) => r.warn(format!("could not remove {}: {}", p.name, win::err_text(e))),
        }
    }
}

/// Adds the "driver from the server" printers. Returns the ones that did not work: they are
/// added with Windows' own IPP driver instead, so they print anyway.
fn add_smb_printers(cfg: &Config, target: &str, skip: &[String], r: &mut Reporter) -> Vec<String> {
    let mut failed: Vec<String> = skip.to_vec();
    let list: Vec<&Printer> = cfg.smb().filter(|p| !skip.contains(&p.name)).collect();
    if list.is_empty() {
        return failed;
    }
    r.step("Adding the printers for all users of this PC");
    let other = if target == cfg.server { cfg.ip.as_str() } else { cfg.server.as_str() };
    for p in &list {
        // no duplicate by the other name/IP
        if !other.is_empty() {
            let dup = format!(r"\\{other}\{}", p.name);
            printui(&["/gd", &format!("/n{dup}"), "/q"]);
            let _ = win::remove_printer(&dup);
        }
        let unc = format!(r"\\{target}\{}", p.name);
        printui(&["/ga", &format!("/n{unc}"), "/q"]);
        r.ok(format!("requested {unc}"));
    }
    restart_spooler(r, false);

    r.step("Checking each printer (downloads the driver from the server)");
    for p in &list {
        let unc = format!(r"\\{target}\{}", p.name);
        // The machine-wide connection (printui /ga) shows up only some seconds after the
        // spooler restart. Calling AddPrinterConnection on top of it fails with error 10
        // although the printer works - so wait for it, and check again after an error.
        if !smb_connected(target, p, 20) {
            if let Err(e) = win::add_connection(&unc) {
                if smb_connected(target, p, 5) {
                    r.log_only(&format!("{unc}: AddPrinterConnection said error {e}, but the connection and driver are there"));
                } else {
                    r.warn(format!("{unc}: {}", win::err_text(e)));
                    r.info(format!("   {}", hint_for(e)));
                    r.info(format!("   {} is added with Windows' own driver instead (below), so it prints anyway.", p.name));
                    printui(&["/gd", &format!("/n{unc}"), "/q"]); // no half-added entry
                    failed.push(p.name.clone());
                    continue;
                }
            }
        }
        match win::printer_driver(&unc) {
            Ok(d) => {
                r.ok(format!("{unc}  (driver: {d})"));
                // a fallback from an earlier run is not needed any more
                let _ = win::remove_printer(&format!("{} (printsrv)", p.name));
            }
            Err(e) => {
                r.warn(format!("{unc}: {}", win::err_text(e)));
                failed.push(p.name.clone());
            }
        }
    }
    failed
}

/// Which "driver from the server" printers really use their vendor driver on this PC.
/// Returns the ones that do not (only the "(printsrv)" copy with Windows' basic driver, or missing).
fn vendor_status(cfg: &Config, target: &str, r: &mut Reporter) -> Vec<String> {
    r.step("Vendor drivers on this PC");
    let list = win::list_printers();
    let mut todo = vec![];
    for p in cfg.smb() {
        let unc = format!(r"\\{target}\{}", p.name).to_lowercase();
        if let Some(x) = list.iter().find(|x| x.name.to_lowercase() == unc) {
            r.ok(format!("{}: vendor driver \"{}\"", p.name, x.driver));
            continue;
        }
        if smb_connected(target, p, 0) {
            r.ok(format!("{}: vendor driver \"{}\" (for all users of this PC)", p.name, p.driver));
            continue;
        }
        let basic = format!("{} (printsrv)", p.name).to_lowercase();
        if list.iter().any(|x| x.name.to_lowercase() == basic) {
            r.warn(format!("{}: Windows' basic driver only - no vendor printing preferences", p.name));
        } else {
            r.warn(format!("{}: not on this PC", p.name));
        }
        todo.push(p.name.clone());
    }
    for p in cfg.ipp() {
        r.info(format!("{}: Windows' built-in driver (chosen on the dashboard)", p.name));
    }
    todo
}

/// "Check drivers again": every "driver from the server" printer that does not use its vendor
/// driver on this PC gets it now (e.g. after the IT person uploaded the driver). The printers
/// that already work are not touched. Ends with Msg::Rechecked(number of problems).
pub fn recheck_drivers(cfg: &Config, checks: &Checks, r: &mut Reporter) {
    let target = checks.target.as_str();
    let todo = vendor_status(cfg, target, r);
    if todo.is_empty() {
        r.ok("every printer uses its vendor driver - nothing to do");
        r.send(Msg::Rechecked(0));
        return;
    }
    if !login_works(target) {
        r.fail("the login to the server does not work on this PC - click 'Set up printers' (it asks for it)");
        r.send(Msg::Rechecked(r.failures));
        return;
    }
    let mut skip: Vec<String> = vec![];
    if let Ok(list) = win::server_drivers_timeout(target, 20) {
        for p in cfg.smb().filter(|p| todo.contains(&p.name)) {
            if !p.driver.is_empty() && !list.iter().any(|d| d.eq_ignore_ascii_case(&p.driver)) {
                r.warn(format!("{}: its driver \"{}\" is not on the server yet", p.name, p.driver));
                r.info("   The IT person uploads it: tab 'Printer drivers (admin)' > Upload and link.");
                skip.push(p.name.clone());
            }
        }
    }
    let mut sub = cfg.clone();
    sub.printers.retain(|p| p.mode == "smb" && todo.contains(&p.name) && !skip.contains(&p.name));
    if !sub.printers.is_empty() {
        ensure_spooler_starts(r);
        set_policy(cfg, r);
        let failed = add_smb_printers(&sub, target, &[], r);
        add_ipp_printers(&sub, target, &failed, r); // those still failing keep a printer that prints
        vendor_status(cfg, target, r);
    }
    let failures = r.failures;
    r.send(Msg::Rechecked(failures));
}

/// Removes the users' own printing preferences of the printsrv printers ("driver from the
/// server" ones), so Windows uses the server's Printing Defaults again. Done for every Windows
/// user that is logged in now (their settings are in HKEY_USERS\<SID>\Printers); users not
/// logged in keep theirs until the setup runs while they are logged in.
fn reset_preferences(cfg: &Config, r: &mut Reporter) {
    r.step("Resetting printing preferences to the server's defaults");
    let mut hosts: Vec<String> = vec![cfg.server.to_lowercase()];
    if !cfg.ip.is_empty() {
        hosts.push(cfg.ip.to_lowercase());
    }
    let names: Vec<String> = cfg
        .smb()
        .flat_map(|p| hosts.iter().map(move |h| format!(r"\\{h}\{}", p.name.to_lowercase())))
        .collect();
    let users = RegKey::predef(HKEY_USERS);
    let mut removed = 0;
    let sids: Vec<String> =
        users.enum_keys().flatten().filter(|k| k.starts_with("S-1-5-21-") && !k.ends_with("_Classes")).collect();
    for sid in sids {
        for sub in ["DevModePerUser", "DevModes2"] {
            let Ok(key) = users.open_subkey_with_flags(format!(r"{sid}\Printers\{sub}"), KEY_READ | KEY_SET_VALUE)
            else {
                continue;
            };
            let values: Vec<String> = key.enum_values().flatten().map(|(n, _)| n).collect();
            for v in values {
                if names.contains(&v.to_lowercase()) && key.delete_value(&v).is_ok() {
                    removed += 1;
                    r.log_only(&format!(r"removed {sid}\Printers\{sub}\{v}"));
                }
            }
        }
    }
    if removed == 0 {
        r.ok("nothing to reset - the printers already use the server's defaults");
    } else {
        r.ok(format!("{removed} saved setting(s) removed - the printers use the server's Printing Defaults"));
        r.info("   Programs that are open keep the old settings until they are closed.");
    }
}

/// True when \\target\QUEUE is on this PC: in the printer list, or as a machine-wide
/// connection (printui /ga) whose vendor driver is installed. Waits up to `secs` seconds.
fn smb_connected(target: &str, p: &Printer, secs: u64) -> bool {
    let unc = format!(r"\\{target}\{}", p.name).to_lowercase();
    let conn_key = format!(r"SYSTEM\CurrentControlSet\Control\Print\Connections\,,{target},{}", p.name);
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let end = std::time::Instant::now() + Duration::from_secs(secs);
    loop {
        if win::list_printers().iter().any(|x| x.name.to_lowercase() == unc) {
            return true;
        }
        if hklm.open_subkey(&conn_key).is_ok() && !p.driver.is_empty() && driver_installed(&p.driver) {
            return true;
        }
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The driver (Type 3, x64 or x86) is installed on this PC.
fn driver_installed(name: &str) -> bool {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    ["Windows x64", "Windows NT x86"].iter().any(|env| {
        hklm.open_subkey(format!(r"SYSTEM\CurrentControlSet\Control\Print\Environments\{env}\Drivers\Version-3\{name}"))
            .is_ok()
    })
}

fn hint_for(code: u32) -> &'static str {
    match code {
        5 => "What to do: the login has no access - check the user on the dashboard (Users).",
        1797 | 3019 => "What to do: the driver is not on the server - upload it (dashboard > Add printer > driver upload).",
        1260 => "What to do: Windows blocked the driver - run this setup again; if it repeats, use IPP for this printer (dashboard).",
        1801 => "What to do: the printer is not shared on the server - check it on the dashboard (Printers).",
        87 => "Windows and the server did not agree on the printer connection (error 87) - the printer is added with Windows' own driver instead.",
        10 => "Windows refused the driver package from the server (error 10). Fix for all PCs: tab 'Printer drivers (admin)' > Upload and link again, or choose 'Use Windows' own IPP driver'.",
        0x6D1 | 1722 | 1726 => "What to do: the print service did not answer - restart this PC and run the setup again.",
        _ => "What to do: run this setup again; if it repeats, send a photo of this window to the IT person.",
    }
}


/// Repairs the print spooler's own list when it holds printsrv printers that no longer load
/// ("NAME (printsrv),1" copies left by an interrupted delete, dead IPP ports and devices).
/// Windows then refuses to add those printers again ("The specified printer already exists"),
/// and calls to the print server through the spooler time out. Other printers are not touched;
/// broken ones are only reported.
const REPAIR_SPOOLER: &str = r#"$ErrorActionPreference = 'Continue'
$pr = 'HKLM:\SYSTEM\CurrentControlSet\Control\Print\Printers'
$wsd = 'HKLM:\SYSTEM\CurrentControlSet\Control\Print\Monitors\WSD Port\Ports'
$loaded = @(Get-Printer -EA SilentlyContinue | ForEach-Object { $_.Name })
Stop-Service Spooler -Force -EA SilentlyContinue
Start-Sleep -Seconds 2
foreach ($k in @(Get-ChildItem $pr -EA SilentlyContinue)) {
  $n = $k.PSChildName
  if ($loaded -contains $n) { continue }
  if ($n -like '*(printsrv)*') { Remove-Item $k.PSPath -Recurse -Force -EA SilentlyContinue; 'REMOVED queue ' + $n }
  else { 'BROKEN ' + $n }
}
$ports = @(Get-ChildItem $pr -EA SilentlyContinue | ForEach-Object { [string](Get-ItemProperty $_.PSPath).Port })
foreach ($k in @(Get-ChildItem $wsd -EA SilentlyContinue)) {
  if ((Get-ItemProperty $k.PSPath).'IPP PortId' -and ($ports -notcontains $k.PSChildName)) {
    Remove-Item $k.PSPath -Recurse -Force -EA SilentlyContinue; 'REMOVED port ' + $k.PSChildName
  }
}
Remove-Item "$env:SystemRoot\System32\spool\PRINTERS\*" -Force -EA SilentlyContinue
Start-Service Spooler
Start-Sleep -Seconds 3
foreach ($d in @(Get-PnpDevice -EA SilentlyContinue | Where-Object { $_.Status -ne 'OK' -and ($_.InstanceId -like 'SWD\IPP\*' -or $_.InstanceId -like 'SWD\PRINTENUM\WSD-*' -or $_.FriendlyName -like '*(printsrv)*') })) {
  pnputil /remove-device "$($d.InstanceId)" | Out-Null
  'REMOVED device ' + $d.FriendlyName
}
'SPOOLER ' + (Get-Service Spooler).Status
"#;

/// printsrv printers in the spooler's list that Windows cannot load (left by an interrupted delete).
fn spooler_has_ghosts() -> bool {
    let loaded: Vec<String> = win::list_printers().into_iter().map(|p| p.name.to_lowercase()).collect();
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\CurrentControlSet\Control\Print\Printers")
        .map(|k| {
            k.enum_keys()
                .flatten()
                .any(|n| n.to_lowercase().contains("(printsrv)") && !loaded.contains(&n.to_lowercase()))
        })
        .unwrap_or(false)
}

fn repair_spooler(r: &mut Reporter) {
    r.step("Repairing the print spooler (printsrv printers that no longer load)");
    let res = win::powershell(REPAIR_SPOOLER, 120);
    for l in res.output.lines() {
        if l.starts_with("REMOVED ") {
            r.log_only(l);
        } else if let Some(n) = l.strip_prefix("BROKEN ") {
            r.warn(format!("printer \"{n}\" is broken on this PC (Windows cannot load it) - remove and add it again if it is needed"));
        }
    }
    let removed = res.output.lines().filter(|l| l.starts_with("REMOVED ")).count();
    if res.output.contains("SPOOLER Running") {
        r.ok(format!("spooler repaired ({removed} dead entries removed) and running again"));
    } else {
        r.fail("the print spooler did not start again - restart this PC, then run this setup again");
    }
}

fn add_ipp_printers(cfg: &Config, target: &str, fallback: &[String], r: &mut Reporter) {
    let list: Vec<&Printer> =
        cfg.printers.iter().filter(|p| p.mode == "ipp" || fallback.contains(&p.name)).collect();
    if list.is_empty() {
        return;
    }
    r.step("Adding the IPP printers (Windows' own driver)");
    let mut todo = list;
    for pass in 0..2 {
        let mut refused = vec![];
        for p in todo {
            if let Err(msg) = add_ipp_one(cfg, target, p, pass == 0, r) {
                refused.push(p);
                if pass == 1 {
                    r.fail(format!("{} (printsrv): {msg}", p.name));
                    manual_steps(cfg, target, p, r);
                }
            }
        }
        if refused.is_empty() || pass == 1 {
            break;
        }
        r.warn(format!("{} printer(s) refused - repairing the print spooler, then trying again", refused.len()));
        repair_spooler(r);
        r.step("Adding the IPP printers again");
        todo = refused;
    }
}

/// How to add this printer by hand (both automatic ways failed). Also on the dashboard's
/// PC setup page and in the guides.
fn manual_steps(cfg: &Config, target: &str, p: &Printer, r: &mut Reporter) {
    let host = if cfg.ip.is_empty() { target } else { cfg.ip.as_str() };
    let url = format!("http://{host}:631/printers/{}", p.name);
    let n = &p.name;
    r.info("   Add it by hand (PowerShell as administrator), try A, then B:");
    r.info(format!("   A (Windows' IPP driver):   Add-Printer -Name \"{n} (printsrv)\" -IppURL \"{url}\""));
    r.info("   B (Windows' PostScript driver):");
    r.info("     Add-PrinterDriver -Name \"Microsoft PS Class Driver\"");
    r.info(format!(
        "     Add-Printer -Name \"{n} (printsrv)\" -DriverName \"Microsoft PS Class Driver\" -PortName \"{url}\""
    ));
    r.info(format!("   Or: Settings > Printers & scanners > Add device > Add manually > IPP Device > {url}"));
    r.info("   Step by step: dashboard > PC setup > 'Add a printer by hand'.");
}

/// Adds one IPP printer. `first`: on failure only a warning (it is tried again after a repair).
fn add_ipp_one(cfg: &Config, target: &str, p: &Printer, first: bool, r: &mut Reporter) -> Result<(), String> {
    {
        let name = format!("{} (printsrv)", p.name);
        let url = format!("http://{target}:631/printers/{}", p.name);
        // the http port of the fallback: by IP (the name can resolve to IPv6 first)
        let urlip = format!("http://{}:631/printers/{}", if cfg.ip.is_empty() { target } else { cfg.ip.as_str() }, p.name);
        r.info(format!("adding {name} (can take up to a minute) ..."));
        let script = format!(
            "$ErrorActionPreference='Stop'; $name='{name}'; $url='{url}'; $urlip='{urlip}'
function Show-Diag($e) {{
  'DIAG error: ' + $e.Exception.Message + ' | id ' + $e.FullyQualifiedErrorId + ' | hresult ' + ('0x{{0:X8}}' -f $e.Exception.HResult)
  Get-Printer -EA SilentlyContinue | ForEach-Object {{ 'DIAG printer: ' + $_.Name + ' | ' + $_.PortName + ' | ' + $_.DriverName + ' | ' + $_.PrinterStatus }}
  Get-ChildItem 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Print\\Printers' -EA SilentlyContinue | ForEach-Object {{ 'DIAG spooler entry: ' + $_.PSChildName }}
  Get-PnpDevice -EA SilentlyContinue | Where-Object {{ $_.InstanceId -like 'SWD\\IPP\\*' -or $_.InstanceId -like 'SWD\\PRINTENUM\\*' -or $_.InstanceId -like '*IPP*' }} | ForEach-Object {{ 'DIAG device: ' + $_.Status + ' | ' + $_.InstanceId + ' | ' + $_.FriendlyName }}
  Get-PrinterPort -EA SilentlyContinue | Where-Object {{ $_.Name -like 'WSD*' -or $_.Description -like '*IPP*' }} | ForEach-Object {{ 'DIAG port: ' + $_.Name + ' | ' + $_.Description }}
}}
try {{
  if (-not (Get-Printer -Name $name -EA SilentlyContinue)) {{
    try {{ Add-Printer -Name $name -IppURL $url }}
    catch {{
      Show-Diag $_
      Start-Sleep -Seconds 3
      # Windows' IPP setup refuses some printers ('already exists') for reasons it does not show.
      # The older way works: Windows' PostScript class driver + an http port to the server's
      # queue; the server turns PostScript into the copier's own language.
      if (-not (Get-Printer -Name $name -EA SilentlyContinue)) {{
        try {{
          Add-PrinterDriver -Name 'Microsoft PS Class Driver' -EA SilentlyContinue
          Add-Printer -Name $name -DriverName 'Microsoft PS Class Driver' -PortName $urlip
          'METHOD ps'
        }} catch {{ 'DIAG ps method: ' + $_.Exception.Message }}
      }}
      if (-not (Get-Printer -Name $name -EA SilentlyContinue)) {{
        $same = Get-Printer -EA SilentlyContinue | Where-Object {{ $_.PortName -eq $url -or $_.PortName -like '*/printers/{q}' }} | Select-Object -First 1
        if ($same) {{ Rename-Printer -Name $same.Name -NewName $name; 'RENAMED ' + $same.Name }} else {{ throw }}
      }}
    }}
  }}
  'DRIVER ' + (Get-Printer -Name $name).DriverName
}} catch {{ 'ERROR ' + $_.Exception.Message; exit 1 }}",
            q = p.name
        );
        let res = win::powershell(&script, 180);
        let out = res.output;
        // details for the log file only (what Windows had when it refused)
        for l in out.lines().filter(|l| l.starts_with("DIAG ")) {
            r.log_only(l);
        }
        if let Some(l) = out.lines().find(|l| l.starts_with("RENAMED ")) {
            r.warn(format!("renamed '{}' to '{name}'", &l[8..]));
        }
        let msg = if res.code == Some(0) {
            let drv = out.lines().find_map(|l| l.strip_prefix("DRIVER ")).unwrap_or("?");
            if out.lines().any(|l| l == "METHOD ps") {
                r.ok(format!("{name}  ({urlip}, driver: {drv})"));
                r.info("   Windows refused its IPP setup for this printer, so it uses Windows' PostScript driver - prints the same.");
            } else {
                r.ok(format!("{name}  ({url}, driver: {drv})"));
            }
            return Ok(());
        } else if res.code.is_none() {
            "Windows did not finish adding it within 3 minutes".to_string()
        } else {
            out.lines().find_map(|l| l.strip_prefix("ERROR ")).unwrap_or(&out).to_string()
        };
        if first {
            r.warn(format!("{name}: {msg}"));
        }
        Err(msg)
    }
}

/// The default printer chosen on this PC with "Set as default" (kept over the server's default).
fn local_default_file() -> std::path::PathBuf {
    Path::new(LOG_DIR).join("default-printer.txt")
}

fn local_default() -> Option<String> {
    let n = fs::read_to_string(local_default_file()).ok()?.trim().to_string();
    (!n.is_empty()).then_some(n)
}

/// The default printer this PC should have: its own choice (if that printer is still installed),
/// else the server's default. (label for the log, Windows printer name)
fn wanted_default(cfg: &Config, target: &str) -> Option<(String, String)> {
    let have: Vec<String> = win::list_printers().into_iter().map(|p| p.name.to_lowercase()).collect();
    if let Some(n) = local_default().filter(|n| have.contains(&n.to_lowercase())) {
        return Some((format!("{n} (chosen on this PC)"), n));
    }
    let p = cfg.printers.iter().find(|p| p.default)?;
    let name = installed_name(p, target, &have).unwrap_or_else(|| {
        if p.mode == "smb" { format!(r"\\{target}\{}", p.name) } else { format!("{} (printsrv)", p.name) }
    });
    Some((p.name.clone(), name))
}

/// "Set as default": makes `name` this PC's default printer - for the signed-in user now, for the
/// other users at their next login - and remembers it, so a new setup run keeps it.
pub fn set_local_default(name: &str) -> Result<String, String> {
    if name.is_empty() || name.contains(['"', '\'', '`', '$', '&', '|', '<', '>', '^']) {
        return Err("invalid printer name".into());
    }
    let _ = fs::create_dir_all(LOG_DIR);
    fs::write(local_default_file(), name).map_err(|e| format!("could not save the choice: {e}"))?;
    // "Let Windows manage my default printer" off, then the default - as the user at the screen
    let cmd = format!(
        "reg add \"HKCU\\Software\\Microsoft\\Windows NT\\CurrentVersion\\Windows\" /v LegacyDefaultPrinterMode /t REG_DWORD /d 1 /f & rundll32 printui.dll,PrintUIEntry /y /n \"{name}\" /q"
    );
    let now = match start_as_user("printsrv-default", &format!("/c {cmd}")) {
        Ok(()) => "default for the signed-in user".to_string(),
        Err(why) => {
            // as this program's own Windows user (the same person when they clicked "Yes" in UAC)
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let _ = hkcu
                .create_subkey(r"Software\Microsoft\Windows NT\CurrentVersion\Windows")
                .and_then(|(k, _)| k.set_value("LegacyDefaultPrinterMode", &1u32));
            win::set_default_printer(name)
                .map_err(|e| format!("{why}; {}", win::err_text(e)))?;
            "default for this program's Windows user".to_string()
        }
    };
    let _ = active_setup("VCL-DefaultPrinter", "VCL default printer", &format!("cmd /c {cmd}"));
    Ok(format!("{now}; other users of this PC get it at their next login"))
}

fn set_default(cfg: &Config, target: &str, r: &mut Reporter) {
    let Some((label, name)) = wanted_default(cfg, target) else { return };
    r.step(format!("Default printer = {label}"));
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hkcu
        .create_subkey(r"Software\Microsoft\Windows NT\CurrentVersion\Windows")
        .and_then(|(k, _)| k.set_value("LegacyDefaultPrinterMode", &1u32));
    match win::set_default_printer(&name) {
        Ok(()) => r.ok("default for the current user"),
        Err(e) => r.warn(format!("could not set it now ({}) - it is set at the next login", win::err_text(e))),
    }
    // Every other user: Active Setup runs once at their next login
    let stub = format!(
        "cmd /c reg add \"HKCU\\Software\\Microsoft\\Windows NT\\CurrentVersion\\Windows\" /v LegacyDefaultPrinterMode /t REG_DWORD /d 1 /f & rundll32 printui.dll,PrintUIEntry /y /n \"{name}\" /q"
    );
    if active_setup("VCL-DefaultPrinter", "VCL default printer", &stub).is_ok() {
        r.ok(format!("other users get {name} as default at their next login"));
    }
}

fn set_scan_drive(cfg: &Config, target: &str, r: &mut Reporter) {
    if cfg.scan_drive.is_empty() {
        return;
    }
    let d = &cfg.scan_drive;
    let unc = format!(r"\\{target}\scan");
    r.step(format!("Scan folder: drive {d}: = {unc}"));
    // Only a remembered network drive is written (no "net use"), so a missing password can never
    // block anybody's login. Windows connects it with the user's login or the saved one.
    let nk = format!(r"HKCU\Network\{d}");
    let stub = format!(
        "cmd /c reg query {nk} >nul 2>&1 || (reg add {nk} /v RemotePath /d \"{unc}\" /f & reg add {nk} /v UserName /d \"\" /f & reg add {nk} /v ProviderName /d \"Microsoft Windows Network\" /f & reg add {nk} /v ProviderType /t REG_DWORD /d 0x20000 /f & reg add {nk} /v ConnectionType /t REG_DWORD /d 1 /f & reg add {nk} /v DeferFlags /t REG_DWORD /d 4 /f)"
    );
    match active_setup("VCL-ScanDrive", "VCL scan drive", &stub) {
        Ok(()) => r.ok(format!("other users of this PC get {d}: when they sign in")),
        Err(e) => r.fail(format!("scan drive: {e}")),
    }
    // This user: connect it now, no signing out needed
    match crate::scan::map_drive(d, &unc) {
        Ok(()) => r.ok(format!("{d}: is connected now for {} (open File Explorer)", std::env::var("USERNAME").unwrap_or_default())),
        Err(e) => r.warn(format!("{d}: not connected now ({e}) - it comes after signing out and in again")),
    }
}

/// printsrv-agent.ps1 (built into this program): print problem reports for IT, the hourly
/// self-repair of the print settings, new-scan notices, Start menu / desktop shortcuts.
/// See docs/print-reports.md. Not a printer problem when it fails (warning only); true = installed.
fn install_agent(cfg: &Config, r: &mut Reporter) -> bool {
    r.step("Print problem reports and self-repair (background check)");
    let dir = Path::new(LOG_DIR).join("agent");
    let script = dir.join("printsrv-agent.ps1");
    let ini = format!(
        "server={}\r\nip={}\r\ndashboard_port={}\r\ncert_sha256={}\r\n",
        cfg.server, cfg.ip, cfg.port, cfg.cert
    );
    // The first version left its files without any permissions: they cannot be overwritten, only
    // deleted (the folder allows that)
    let _ = fs::remove_file(&script);
    let _ = fs::remove_file(dir.join("site.ini"));
    let written = fs::create_dir_all(&dir)
        .and_then(|_| fs::write(&script, include_str!("../../printsrv-agent.ps1")))
        .and_then(|_| fs::write(dir.join("site.ini"), ini));
    if let Err(e) = written {
        r.warn(format!("not installed: {e}"));
        return false;
    }
    let res = win::run(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", &script.to_string_lossy(), "-Install"],
        90,
    );
    for line in res.output.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.contains("FAILED") { r.warn(line) } else { r.log_only(line) }
    }
    let ok = res.code == Some(0) && !res.output.contains("FAILED");
    if ok {
        r.ok("installed: Start menu > printsrv > \"Printing problem - send report to IT\", desktop \"Scan (printsrv)\"");
    } else if res.code != Some(0) {
        r.warn(format!("not fully installed (exit {:?}) - see the log", res.code));
    }
    ok
}

fn active_setup(id: &str, title: &str, stub: &str) -> std::io::Result<()> {
    let (k, _) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey(format!(r"SOFTWARE\Microsoft\Active Setup\Installed Components\{id}"))?;
    k.set_value("", &title)?;
    k.set_value("StubPath", &stub)?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // Version must grow with every run so the step runs again for users who already had it
    k.set_value("Version", &format!("{},{},{},0", 2026, (secs / 86400) % 100000, (secs % 86400) / 60))?;
    Ok(())
}

/// Creates the user (if asked) and saves the typed login, or checks the saved one.
/// false = refused, and the window was told to ask again.
fn log_in(cfg: &Config, target: &str, login: &Option<Login>, r: &mut Reporter) -> bool {
    if let Some(l) = login {
        if let Some((du, dp)) = &l.create {
            if let Err(why) = crate::admin::create_print_user(cfg, target, du, dp, &l.user, &l.pass, r) {
                r.fail(why.clone()); // stays in the log box and the log file, not only in the red line
                r.send(Msg::LoginRefused(why));
                return false;
            }
        }
        if let Err(why) = save_typed_login(cfg, target, l, r) {
            r.send(Msg::LoginRefused(why));
            return false;
        }
    } else if !login_works(target) {
        r.send(Msg::LoginRefused("the login does not work any more - type it again".into()));
        return false;
    }
    true
}

/// "Scanner setup / fix", for a PC that already has the printsrv printers: drive S:, the Scan icon
/// and the new-scan notice are set up again and checked. The printers, their drivers and the print
/// spooler are not touched. Ends with Msg::ScannerDone(number of problems).
pub fn run_scanner_setup(cfg: &Config, checks: &Checks, login: Option<Login>, r: &mut Reporter) {
    let target = checks.target.as_str();
    if !log_in(cfg, target, &login, r) {
        return;
    }
    set_scan_drive(cfg, target, r);
    if !install_agent(cfg, r) {
        r.fail("the Scan icon and the new-scan notice are not (fully) installed - see the line above");
        r.info("   What to do: start this program again; still there? Send the log to the IT person.");
    }

    r.step("Checking the scanner setup");
    let d = &cfg.scan_drive;
    if !d.is_empty() {
        match crate::scan::remembered(d) {
            Some(p) if p.to_lowercase().ends_with(r"\scan") => r.ok(format!("drive {d}: = {p}")),
            Some(p) => {
                r.fail(format!("drive {d}: is used for {p} on this PC"));
                r.info(format!("   What to do: disconnect {d}: in File Explorer, then click this button again."));
            }
            None => {
                r.fail(format!("drive {d}: is not connected"));
                r.info("   What to do: sign out of Windows and in again, then click this button again.");
            }
        }
    }
    let share = format!(r"\\{target}\scan");
    match fs::read_dir(&share) {
        Ok(_) => r.ok(format!("{share} opens with this PC's login")),
        Err(e) => {
            r.fail(format!("{share} does not open: {e}"));
            r.info("   What to do: IT person: is this user a print user (dashboard > Users)?");
        }
    }
    if port_open(if cfg.ip.is_empty() { target } else { &cfg.ip }, cfg.port) {
        r.ok("the scan page answers");
    } else {
        r.fail(format!("the scan page does not answer (port {})", cfg.port));
        r.info("   What to do: IT person: on the server run  sudo systemctl restart vcl-printdash");
    }

    let failures = r.failures;
    if failures == 0 {
        r.ok("SUCCESS - scanning is set up on this PC.");
    } else {
        r.fail(format!("FINISHED WITH {failures} PROBLEM(S). Log: {LOG_DIR}"));
    }
    r.send(Msg::ScannerDone(failures));
}

/// The whole setup. `login` = typed in the window (None: this Windows user's login works).
pub fn run_setup(
    cfg: &Config,
    checks: &Checks,
    login: Option<Login>,
    clean: bool,
    remove_direct: bool,
    reset_prefs: bool,
    r: &mut Reporter,
) {
    let target = checks.target.as_str();
    let flag = Path::new(LOG_DIR).join("setup-unfinished.flag");
    let _ = fs::create_dir_all(LOG_DIR);
    let _ = fs::write(&flag, "running");

    if !log_in(cfg, target, &login, r) {
        let _ = fs::remove_file(&flag);
        return;
    }

    // Drivers: now with the login
    r.step("Checking the printer drivers on the server");
    let mut skip = vec![];
    if let Ok(list) = win::server_drivers_timeout(target, 20) {
        for p in cfg.smb() {
            if !p.driver.is_empty() && !list.iter().any(|d| d.eq_ignore_ascii_case(&p.driver)) {
                skip.push(p.name.clone());
            }
        }
    }
    check_drivers(cfg, target, r, true);

    if clean {
        clean_old_setup(cfg, r);
    }
    ensure_spooler_starts(r);
    set_policy(cfg, r);
    remove_stale(cfg, r);
    restart_spooler(r, false);
    if clean || spooler_has_ghosts() {
        repair_spooler(r);
    }
    let fallback = add_smb_printers(cfg, target, &skip, r);
    if reset_prefs {
        reset_preferences(cfg, r);
    }
    add_ipp_printers(cfg, target, &fallback, r);
    set_default(cfg, target, r);
    set_scan_drive(cfg, target, r);
    if remove_direct {
        remove_direct_printers(cfg, target, &checks.direct, r);
    }

    vendor_status(cfg, target, r);
    install_agent(cfg, r);

    let _ = fs::remove_file(&flag);
    let failures = r.failures;
    if failures == 0 {
        r.ok("SUCCESS - all printers are set up.");
    } else {
        r.fail(format!("FINISHED WITH {failures} PROBLEM(S). Log: {LOG_DIR}"));
        r.failures = failures; // the line above is not a printer problem
    }
    r.send(Msg::Finished(failures));
}

#[cfg(test)]
mod tests {
    use super::is_printsrv;

    #[test]
    fn matches_only_printsrv() {
        let h = vec!["printsrv".to_string(), "printsrv.local".to_string(), "10.0.0.5".to_string()];
        assert!(is_printsrv(r"\\printsrv\RICOH-2014D", &h));
        assert!(is_printsrv(r"\\PRINTSRV", &h));
        assert!(is_printsrv("http://10.0.0.5:631/printers/EPSON-L805", &h));
        assert!(is_printsrv("EPSON-L805 (printsrv)", &h));
        assert!(!is_printsrv(r"\\printsrv2\X", &h));
        assert!(!is_printsrv("http://10.0.0.55:631/", &h));
        assert!(!is_printsrv("Microsoft Print to PDF", &h));
        assert!(!is_printsrv("PORTPROMPT:", &h));
    }
}
