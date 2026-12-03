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

pub type SharedApi = Arc<Mutex<Option<Api>>>;

pub enum DriverChoice {
    Local(String),
    Inf(PathBuf, String), // .inf file, model
}

fn printers_and_drivers(api: &mut Api) -> Result<(Vec<(String, String)>, Vec<String>), String> {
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
            let name = p["name"].as_str()?.to_string();
            let mode = p["windows_mode"].as_str().unwrap_or("");
            let drv = p["windows_driver"].as_str().unwrap_or("");
            let now = match mode {
                "smb" if !drv.is_empty() => format!("driver from server: {drv}"),
                "smb" => "driver from server: (none set)".to_string(),
                "ipp" => "Windows' own IPP driver".to_string(),
                _ => "not for Windows".to_string(),
            };
            Some((name.clone(), format!("{name}   -   now: {now}")))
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
    match printers_and_drivers(&mut api) {
        Ok((printers, server_drivers)) => {
            r.step("Printers on the server");
            for (_, t) in &printers {
                r.info(t.clone());
            }
            if !server_drivers.is_empty() {
                r.info(format!("Windows drivers already on the server: {}", server_drivers.join(", ")));
            }
            let local: Vec<String> = drivers::local_drivers().into_iter().map(|d| d.name).collect();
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
    shared: &SharedApi,
    r: &mut Reporter,
) {
    let ok = upload_inner(cfg, target, printer, choice, pa_user, pa_pass, shared, r);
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
    let (_, server_drivers) = printers_and_drivers(api)?;

    // 2. Upload (skipped when the server already has it)
    if server_drivers.iter().any(|d| d.eq_ignore_ascii_case(&local.name)) {
        r.step("Upload");
        r.ok(format!("\"{}\" is already on the server - no upload needed", local.name));
    } else {
        r.step("Uploading the driver to the server (print-admin login)");
        // IP first: the server name is often already used for printing with another login (1219)
        let mut hosts = vec![];
        if !cfg.ip.is_empty() {
            hosts.push(cfg.ip.clone());
        }
        for h in [target.to_string(), cfg.server.clone()] {
            if !hosts.contains(&h) {
                hosts.push(h);
            }
        }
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
    Ok(())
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
            Some(api) => printers_and_drivers(api),
            None => Err("not logged in".into()),
        }
    };
    match res {
        Ok((printers, _)) => {
            let local: Vec<String> = drivers::local_drivers().into_iter().map(|d| d.name).collect();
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
        Ok(_) => return Err("Wrong dashboard login (the one for the dashboard website, e.g. admin)".into()),
        Err(e) => return Err(format!("dashboard: {e}")),
    }
    let full = std::env::var("USERNAME").unwrap_or_default();
    let msg = api_ok(api.post("/api/users", &json!({"username": user, "password": pass, "full_name": full})))?;
    r.ok(msg);
    Ok(())
}
