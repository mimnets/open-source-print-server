//! "Printer drivers" tab (for the IT person): dashboard login, then for one printer:
//! install the vendor driver on this PC (optional, from its .inf), upload it to \\server\print$
//! with the print-admin login, register it on the server and link it to the printer.
//! Afterwards every PC gets that driver with "Set up this PC".

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::json;

use crate::drivers;
use crate::http::Api;
use crate::setup::{Config, Msg, Reporter};
use crate::win;

pub type SharedApi = Arc<Mutex<Option<Api>>>;

pub enum DriverChoice {
    Local(String),
    Inf(PathBuf, String), // .inf file, model
}

/// A printer as the server sees it: name, windows_mode, windows_driver.
struct ServerPrinter {
    name: String,
    mode: String,
    driver: String,
}

fn label(p: &ServerPrinter) -> String {
    let now = match p.mode.as_str() {
        "smb" if !p.driver.is_empty() => format!("driver from server: {}", p.driver),
        "smb" => "driver from server: (none set)".to_string(),
        "ipp" => "Windows' own IPP driver".to_string(),
        _ => "not for Windows".to_string(),
    };
    format!("{}   -   now: {now}", p.name)
}

fn server_printers(api: &mut Api) -> Result<(Vec<ServerPrinter>, Vec<String>), String> {
    let reply = api.get("/api/printers")?;
    let j = reply.json();
    if reply.status == 401 {
        return Err("the dashboard login has expired - log in again".into());
    }
    let list = j["printers"].as_array().ok_or(format!("unexpected answer (HTTP {})", reply.status))?;
    let server_drivers: Vec<String> =
        j["drivers"].as_array().map(|a| a.iter().filter_map(|d| d.as_str().map(String::from)).collect()).unwrap_or_default();
    let printers = list
        .iter()
        .filter_map(|p| {
            Some(ServerPrinter {
                name: p["name"].as_str()?.to_string(),
                mode: p["windows_mode"].as_str().unwrap_or("").to_string(),
                driver: p["windows_driver"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect();
    Ok((printers, server_drivers))
}

pub fn login(cfg: &Config, host: &str, user: &str, pass: &str, shared: &SharedApi, r: &mut Reporter) {
    r.step(format!("Dashboard login as {user}"));
    let mut api = match Api::new(host, cfg.port, &cfg.cert) {
        Ok(a) => a,
        Err(e) => {
            r.fail(e);
            r.send(Msg::AdminDone(false));
            return;
        }
    };
    // 1st request carries no password: it proves that this is the real server (certificate)
    if let Err(e) = api.get("/api/pc-setup") {
        r.fail(format!("dashboard https://{host}:{}: {e}", cfg.port));
        r.send(Msg::AdminDone(false));
        return;
    }
    if cfg.cert.is_empty() {
        r.warn("no certificate fingerprint in site.ini (old ZIP) - trusting this server for now");
    } else {
        r.ok("server certificate checked");
    }
    match api.post("/api/login", &json!({"username": user, "password": pass})) {
        Ok(rep) if rep.json()["ok"].as_bool() == Some(true) => r.ok("logged in"),
        Ok(rep) if rep.status == 400 => {
            r.fail("the server is too old for this program: run  sudo /opt/printsrv/server/update.sh");
            r.send(Msg::AdminDone(false));
            return;
        }
        Ok(rep) => {
            r.fail(rep.json()["error"].as_str().unwrap_or("login refused").to_string());
            r.info("This is the dashboard login (the one for https://printsrv:8631), e.g. 'admin'.");
            r.send(Msg::AdminDone(false));
            return;
        }
        Err(e) => {
            r.fail(e);
            r.send(Msg::AdminDone(false));
            return;
        }
    }
    match server_printers(&mut api) {
        Ok((list, server_drivers)) => {
            let local: Vec<String> = drivers::local_drivers().into_iter().map(|d| d.name).collect();
            report_status(&list, &server_drivers, &local, r);
            let printers: Vec<(String, String)> = list.iter().map(|p| (p.name.clone(), label(p))).collect();
            r.step("Next");
            r.info("2. choose the printer   3. choose its driver (installed on this PC, or");
            r.info("   'Install from .inf' with the vendor's driver folder)   4. print-admin login");
            r.info("   5. click 'Upload and link'.");
            *shared.lock().unwrap() = Some(api);
            r.send(Msg::AdminReady(printers, local));
        }
        Err(e) => {
            r.fail(e);
            r.send(Msg::AdminDone(false));
        }
    }
}

/// One line per printer: does it give PCs the vendor driver (with its preference tabs)?
/// For the ones that do not, names the matching driver installed on this PC, if any.
fn report_status(printers: &[ServerPrinter], server_drivers: &[String], local: &[String], r: &mut Reporter) {
    r.step("Printer drivers - status");
    let mut todo = 0;
    for p in printers {
        let (name, d) = (&p.name, &p.driver);
        match p.mode.as_str() {
            "smb" if !d.is_empty() && server_drivers.iter().any(|s| s.eq_ignore_ascii_case(d)) => {
                r.ok(format!("{name}: vendor driver \"{d}\" - PCs get its printing preferences"));
                continue;
            }
            "smb" if !d.is_empty() => r.fail(format!("{name}: linked to \"{d}\", but that driver is not on the server")),
            "smb" | "ipp" => r.warn(format!("{name}: Windows' basic driver only - no vendor printing preferences")),
            _ => {
                r.info(format!("{name}: not for Windows PCs"));
                continue;
            }
        }
        todo += 1;
        match drivers::matching(name, local) {
            Some(i) => r.info(format!("     this PC has \"{}\": choose {name} in step 2, then 'Upload and link'", local[i])),
            None => r.info(format!(
                "     no matching driver on this PC: 'Install from .inf' with the vendor's 64-bit driver for {name}"
            )),
        }
    }
    if todo == 0 && !printers.is_empty() {
        r.ok("all printers give PCs their vendor driver - nothing to do");
    }
}

fn api_ok(rep: Result<crate::http::Reply, String>) -> Result<String, String> {
    let rep = rep?;
    let j = rep.json();
    if j["ok"].as_bool() == Some(true) {
        Ok(j["message"].as_str().unwrap_or("done").to_string())
    } else if rep.status == 401 {
        Err("the dashboard login has expired - log in again".into())
    } else {
        Err(j["error"].as_str().map(String::from).unwrap_or(format!("HTTP {}", rep.status)))
    }
}

#[allow(clippy::too_many_arguments)]
pub fn upload_and_link(
    cfg: &Config,
    target: &str,
    printer: &str,
    choice: DriverChoice,
    pa_user: &str,
    pa_pass: &str,
    a4: bool,
    shared: &SharedApi,
    r: &mut Reporter,
) {
    let ok = upload_inner(cfg, target, printer, choice, pa_user, pa_pass, a4, shared, r);
    match &ok {
        Ok(()) => {
            r.ok(format!("DONE - {printer} now gets this driver from the server."));
            r.step("What to do now");
            r.info("On every PC: run printsrv-setup.exe > 'Set up this PC' (this PC too: tab 1,");
            r.info("click Retry, then Set up printers). PCs that had the printer get the new driver.");
        }
        Err(e) => {
            r.fail(e.clone());
        }
    }
    r.send(Msg::AdminDone(ok.is_ok()));
}

#[allow(clippy::too_many_arguments)]
fn upload_inner(
    cfg: &Config,
    target: &str,
    printer: &str,
    choice: DriverChoice,
    pa_user: &str,
    pa_pass: &str,
    a4: bool,
    shared: &SharedApi,
    r: &mut Reporter,
) -> Result<(), String> {
    // 1. Driver on this PC
    let name = match choice {
        DriverChoice::Local(n) => n,
        DriverChoice::Inf(inf, model) => {
            r.step(format!("Installing \"{model}\" on this PC"));
            r.info("from ".to_string() + &inf.display().to_string() + " (can take a few minutes) ...");
            drivers::install_from_inf(&inf, &model).map_err(|e| format!("install failed: {e}"))?;
            r.ok("installed");
            model
        }
    };
    let local = drivers::local_drivers()
        .into_iter()
        .find(|d| d.name.eq_ignore_ascii_case(&name))
        .ok_or(format!("\"{name}\" is not installed on this PC as a 64-bit Type 3 driver (Type 4 / V4 drivers cannot be shared)"))?;

    let mut guard = shared.lock().unwrap();
    let api = guard.as_mut().ok_or("log in to the dashboard first (step 1)")?;
    let (_, server_drivers) = server_printers(api)?;

    let hosts = server_hosts(cfg, target);

    // 2. Upload (skipped when the server already has it)
    if server_drivers.iter().any(|d| d.eq_ignore_ascii_case(&local.name)) {
        r.step("Upload");
        r.ok(format!("\"{}\" is already on the server - no upload needed", local.name));
    } else {
        r.step("Uploading the driver to the server (print-admin login)");
        let share = drivers::open_print_share(&hosts, &cfg.server, pa_user, pa_pass).map_err(|e| {
            if pa_user.is_empty() { format!("{e} - type the print-admin login (step 4)") } else { e }
        })?;
        r.ok(format!("connected to {share}"));
        let (n, warnings) = drivers::upload(&local, &share)?;
        for w in warnings {
            r.warn(w);
        }
        r.ok(format!("{n} file(s) copied"));

        r.step("Registering the driver on the server");
        let msg = api_ok(api.post("/api/drivers/register", &json!({})))?;
        r.ok(msg);
    }

    // 3. Link it to the printer
    r.step(format!("Linking \"{}\" to {printer}", local.name));
    let msg = api_ok(api.post(
        &format!("/api/printers/{printer}/windows"),
        &json!({"windows_mode": "smb", "windows_driver": local.name}),
    ))?;
    r.ok(msg);
    drop(guard);

    // 4. Default paper on the server (PCs that connect get it); failing here is not fatal
    if a4 {
        set_a4(&hosts, &cfg.server, printer, pa_user, pa_pass, r);
    }
    Ok(())
}

/// Sets A4 as the server's default paper for the printer. Changing the server's printer
/// settings needs a print-admin login: the session to \\HOST\print$ opened with it is used.
fn set_a4(hosts: &[String], server: &str, printer: &str, pa_user: &str, pa_pass: &str, r: &mut Reporter) {
    r.step(format!("Default paper A4 for {printer} (print-admin login)"));
    let share = match drivers::open_print_share(hosts, server, pa_user, pa_pass) {
        Ok(s) => s,
        Err(e) => {
            r.warn(format!("A4 not set: {e}"));
            r.info("   Type the print-admin login (step 4) and click 'Upload and link' again,");
            r.info("   or each user chooses A4 in Printing preferences.");
            return;
        }
    };
    let host = share.trim_start_matches('\\').split('\\').next().unwrap_or_default();
    let unc = format!(r"\\{host}\{printer}").replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n\
         try {{ Set-PrintConfiguration -PrinterName '{unc}' -PaperSize A4 }} catch {{ 'ERR ' + $_.Exception.Message }}\n\
         try {{ 'PAPER ' + (Get-PrintConfiguration -PrinterName '{unc}').PaperSize }} catch {{ 'ERR ' + $_.Exception.Message }}"
    );
    let res = win::powershell(&script, 90);
    if res.output.lines().any(|l| l.trim() == "PAPER A4") {
        r.ok("A4 is the default paper on the server - PCs get it when they add the printer");
    } else {
        let why = res.output.lines().find_map(|l| l.strip_prefix("ERR ")).unwrap_or("no answer").to_string();
        r.warn(format!("A4 not set: {why}"));
        r.info("   Each user can choose A4 in Printing preferences. If it says 'Access was denied',");
        r.info("   the login in step 4 is not a print admin (dashboard > Users, badge 'print admin').");
    }
}

/// Addresses of the server, IP first: the server name is often already used for printing with
/// another login, and Windows allows only one login per name (error 1219).
fn server_hosts(cfg: &Config, target: &str) -> Vec<String> {
    let mut hosts = vec![];
    if !cfg.ip.is_empty() {
        hosts.push(cfg.ip.clone());
    }
    for h in [target.to_string(), cfg.server.clone()] {
        if !h.is_empty() && !hosts.contains(&h) {
            hosts.push(h);
        }
    }
    hosts
}

/// Opens the vendor's properties of the printer ON THE SERVER with the print-admin login.
/// What is set under Advanced > Printing Defaults is stored on the server, and every PC that
/// adds the printer starts with it (paper, duplex, colour, finishing, department code ...).
pub fn printing_defaults(
    cfg: &Config,
    target: &str,
    printer: &str,
    pa_user: &str,
    pa_pass: &str,
    shared: &SharedApi,
    r: &mut Reporter,
) {
    r.step(format!("Printing defaults of {printer} on the server (print-admin login)"));
    let res = (|| -> Result<(), String> {
        let driver = {
            let mut guard = shared.lock().unwrap();
            let api = guard.as_mut().ok_or("log in to the dashboard first (step 1)")?;
            let (list, _) = server_printers(api)?;
            list.into_iter()
                .find(|p| p.name == printer && p.mode == "smb")
                .map(|p| p.driver)
                .unwrap_or_default()
        };
        if driver.is_empty() {
            return Err(format!("{printer} has no vendor driver yet - 'Upload and link' it first"));
        }
        if !drivers::local_drivers().iter().any(|d| d.name.eq_ignore_ascii_case(&driver)) {
            return Err(format!("the driver \"{driver}\" is not installed on this PC - its settings window needs it. Install it here (step 3, or 'Set up this PC'), then try again"));
        }
        let share = drivers::open_print_share(&server_hosts(cfg, target), &cfg.server, pa_user, pa_pass)
            .map_err(|e| if pa_user.is_empty() { format!("{e} - type the print-admin login (step 4)") } else { e })?;
        let host = share.trim_start_matches('\\').split('\\').next().unwrap_or_default();
        let unc = format!(r"\\{host}\{printer}");
        std::process::Command::new("rundll32.exe")
            .args(["printui.dll,PrintUIEntry", "/p", "/n", &unc])
            .spawn()
            .map_err(|e| format!("cannot open the printer window: {e}"))?;
        r.ok(format!("opened the server's printer {unc}"));
        Ok(())
    })();
    match res {
        Ok(()) => {
            r.step("In the window that opened");
            r.info("1. Tab 'Advanced' > button 'Printing Defaults...'  (NOT 'Printing Preferences':");
            r.info("   that one changes only your own Windows user).");
            r.info("2. Set paper, duplex, colour, stapling, department/user code ... > OK > OK.");
            r.info("3. PCs that add the printer from now on start with these settings. PCs that");
            r.info("   already have it: 'Set up this PC' with 'Reset printing preferences' ticked.");
            r.info("If 'Printing Defaults' is greyed out or the change is not saved, the login in");
            r.info("step 4 is not a print admin (dashboard > Users, badge 'print admin').");
        }
        Err(e) => r.fail(e),
    }
    r.send(Msg::AdminDone(false));
}

/// Use Windows' own IPP driver for a printer (no vendor driver needed).
pub fn use_ipp(printer: &str, shared: &SharedApi, r: &mut Reporter) {
    r.step(format!("{printer}: use Windows' own IPP driver"));
    let res = (|| {
        let mut guard = shared.lock().unwrap();
        let api = guard.as_mut().ok_or("log in to the dashboard first (step 1)")?;
        api_ok(api.post(&format!("/api/printers/{printer}/windows"), &json!({"windows_mode": "ipp"})))
    })();
    match &res {
        Ok(m) => {
            r.ok(m.clone());
            r.info("On every PC: run printsrv-setup.exe > 'Set up this PC'.");
        }
        Err(e) => r.fail(e.clone()),
    }
    r.send(Msg::AdminDone(res.is_ok()));
}

/// Reloads the printer list after a change (shows the new state in the tab).
pub fn refresh(shared: &SharedApi, r: &mut Reporter) {
    let res = {
        let mut guard = shared.lock().unwrap();
        match guard.as_mut() {
            Some(api) => server_printers(api),
            None => Err("not logged in".into()),
        }
    };
    match res {
        Ok((list, server_drivers)) => {
            let local: Vec<String> = drivers::local_drivers().into_iter().map(|d| d.name).collect();
            report_status(&list, &server_drivers, &local, r);
            let printers = list.iter().map(|p| (p.name.clone(), label(p))).collect();
            r.send(Msg::AdminReady(printers, local));
        }
        Err(e) => {
            r.warn(e);
            r.send(Msg::AdminDone(false));
        }
    }
}

/// Creates a printsrv (printing) user on the server, or gives an existing one this new password.
/// Uses the dashboard login once; the password goes only to the real server (certificate check).
pub fn create_print_user(
    cfg: &Config,
    host: &str,
    dash_user: &str,
    dash_pass: &str,
    user: &str,
    pass: &str,
    r: &mut Reporter,
) -> Result<(), String> {
    r.step(format!("Creating the printsrv user {user} (dashboard login {dash_user})"));
    let valid = user.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && user.len() <= 32
        && user.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.-".contains(c));
    if !valid {
        return Err("Username: lowercase letters, digits, . _ - and starting with a letter (e.g. rahim)".into());
    }
    let mut api = Api::new(host, cfg.port, &cfg.cert)?;
    api.get("/api/pc-setup").map_err(|e| format!("dashboard: {e}"))?; // proves the server first
    match api.post("/api/login", &json!({"username": dash_user, "password": dash_pass})) {
        Ok(rep) if rep.json()["ok"].as_bool() == Some(true) => r.ok("dashboard login ok"),
        Ok(rep) if rep.status == 400 => {
            return Err("The server is too old for this: run  sudo /opt/printsrv/server/update.sh".into())
        }
        Ok(_) => {
            return Err(format!(
                "Wrong dashboard login '{dash_user}' - use the login of the dashboard website (usually 'admin') and its password"
            ))
        }
        Err(e) => return Err(format!("dashboard: {e}")),
    }
    let full = std::env::var("USERNAME").unwrap_or_default();
    let msg = api_ok(api.post("/api/users", &json!({"username": user, "password": pass, "full_name": full})))?;
    r.ok(msg);
    Ok(())
}
