//! Thin wrappers around the Windows APIs the setup needs (network login, saved logins, printers)
//! and a helper to run Windows tools hidden, without a keyboard and with a time limit.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GetLastError, FILETIME, HANDLE};
use windows_sys::Win32::Graphics::Printing::*;
use windows_sys::Win32::NetworkManagement::WNet::*;
use windows_sys::Win32::Security::Credentials::*;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// UTF-16, zero-terminated.
pub fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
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

/// Readable text for a Windows error code, e.g. "Access is denied. (5)".
pub fn err_text(code: u32) -> String {
    let msg = std::io::Error::from_raw_os_error(code as i32).to_string();
    let msg = msg.split(" (os error").next().unwrap_or(&msg).trim().to_string();
    format!("{msg} (error {code}, 0x{code:X})")
}

fn last_error() -> u32 {
    unsafe { GetLastError() }
}

// ---------------------------------------------------------------- network login

/// Connects to \\host\IPC$ with the given login (None = this Windows user or a saved login).
/// Never asks anything on screen. Returns 0 on success, else the Windows error code.
pub fn connect_ipc(host: &str, user: Option<&str>, pass: Option<&str>) -> u32 {
    let remote = w(&format!(r"\\{host}\IPC$"));
    let user_w = user.map(w);
    let pass_w = pass.map(w);
    unsafe {
        let mut nr: NETRESOURCEW = std::mem::zeroed();
        nr.dwType = RESOURCETYPE_ANY;
        nr.lpRemoteName = remote.as_ptr() as *mut u16;
        WNetAddConnection2W(
            &nr,
            pass_w.as_ref().map_or(null(), |v| v.as_ptr()),
            user_w.as_ref().map_or(null(), |v| v.as_ptr()),
            CONNECT_TEMPORARY,
        )
    }
}

/// Drops the connection to \\host\IPC$ (ignored when there is none).
pub fn disconnect_ipc(host: &str) {
    let remote = w(&format!(r"\\{host}\IPC$"));
    unsafe {
        WNetCancelConnection2W(remote.as_ptr(), 0, 1);
    }
}

/// Saves a login for `target` in Windows Credential Manager (what `cmdkey /add` does).
pub fn save_login(target: &str, user: &str, pass: &str) -> Result<(), u32> {
    let mut target_w = w(target);
    let mut user_w = w(user);
    let mut blob: Vec<u8> = pass.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    unsafe {
        let mut c: CREDENTIALW = std::mem::zeroed();
        c.Type = CRED_TYPE_DOMAIN_PASSWORD;
        c.TargetName = target_w.as_mut_ptr();
        c.UserName = user_w.as_mut_ptr();
        c.CredentialBlobSize = blob.len() as u32;
        c.CredentialBlob = blob.as_mut_ptr();
        c.Persist = CRED_PERSIST_ENTERPRISE;
        c.LastWritten = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let ok = CredWriteW(&c, 0);
        blob.iter_mut().for_each(|b| *b = 0);
        if ok != 0 { Ok(()) } else { Err(last_error()) }
    }
}

pub fn delete_login(target: &str) -> bool {
    let t = w(target);
    unsafe { CredDeleteW(t.as_ptr(), CRED_TYPE_DOMAIN_PASSWORD, 0) != 0 }
}

// ---------------------------------------------------------------- printers

/// Runs `f` on its own thread and gives up after `secs` (None). Windows calls to a server that
/// does not answer properly (RPC, network logins) can block for minutes; the window must not.
pub fn with_timeout<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(secs)).ok()
}

/// server_drivers with a time limit (error 1460 = timeout).
pub fn server_drivers_timeout(host: &str, secs: u64) -> Result<Vec<String>, u32> {
    let h = host.to_string();
    with_timeout(secs, move || server_drivers(&h)).unwrap_or(Err(1460))
}

/// Names of the Windows x64 printer drivers installed on a print server (`\\host`).
pub fn server_drivers(host: &str) -> Result<Vec<String>, u32> {
    let name = w(&format!(r"\\{host}"));
    let env = w("Windows x64");
    unsafe {
        let (mut need, mut count) = (0u32, 0u32);
        EnumPrinterDriversW(name.as_ptr(), env.as_ptr(), 1, null_mut(), 0, &mut need, &mut count);
        if need == 0 {
            let e = last_error();
            return if e == 0 { Ok(vec![]) } else { Err(e) };
        }
        let mut buf = vec![0u8; need as usize];
        if EnumPrinterDriversW(name.as_ptr(), env.as_ptr(), 1, buf.as_mut_ptr(), need, &mut need, &mut count) == 0 {
            return Err(last_error());
        }
        let items = std::slice::from_raw_parts(buf.as_ptr() as *const DRIVER_INFO_1W, count as usize);
        Ok(items.iter().map(|d| from_w(d.pName)).collect())
    }
}

pub struct PrinterInfo {
    pub name: String,
    pub port: String,
    pub server: String,
    pub driver: String,
}

/// Printers of this PC: local ones and this user's connections.
pub fn list_printers() -> Vec<PrinterInfo> {
    unsafe {
        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let (mut need, mut count) = (0u32, 0u32);
        EnumPrintersW(flags, null(), 2, null_mut(), 0, &mut need, &mut count);
        if need == 0 {
            return vec![];
        }
        let mut buf = vec![0u8; need as usize];
        if EnumPrintersW(flags, null(), 2, buf.as_mut_ptr(), need, &mut need, &mut count) == 0 {
            return vec![];
        }
        let items = std::slice::from_raw_parts(buf.as_ptr() as *const PRINTER_INFO_2W, count as usize);
        items
            .iter()
            .map(|p| PrinterInfo {
                name: from_w(p.pPrinterName),
                port: from_w(p.pPortName),
                server: from_w(p.pServerName),
                driver: from_w(p.pDriverName),
            })
            .collect()
    }
}

/// Driver name of a printer (local name or \\server\queue).
pub fn printer_driver(name: &str) -> Result<String, u32> {
    let n = w(name);
    unsafe {
        let mut h: HANDLE = std::mem::zeroed();
        if OpenPrinterW(n.as_ptr(), &mut h, null()) == 0 {
            return Err(last_error());
        }
        let mut need = 0u32;
        GetPrinterW(h, 2, null_mut(), 0, &mut need);
        let mut res = Err(last_error());
        if need > 0 {
            let mut buf = vec![0u8; need as usize];
            if GetPrinterW(h, 2, buf.as_mut_ptr(), need, &mut need) != 0 {
                let p = &*(buf.as_ptr() as *const PRINTER_INFO_2W);
                res = Ok(from_w(p.pDriverName));
            } else {
                res = Err(last_error());
            }
        }
        ClosePrinter(h);
        res
    }
}

/// Connects \\server\queue for the current user (downloads the driver from the server).
pub fn add_connection(unc: &str) -> Result<(), u32> {
    let n = w(unc);
    unsafe {
        if AddPrinterConnectionW(n.as_ptr()) != 0 { Ok(()) } else { Err(last_error()) }
    }
}

/// Removes a printer: a connection (\\server\queue) or a local printer.
pub fn remove_printer(name: &str) -> Result<(), u32> {
    let n = w(name);
    unsafe {
        if name.starts_with(r"\\") {
            // Only ever the connection on this PC. Never DeletePrinter on a \\server\queue
            // name: with a print-admin login that deletes the printer ON THE SERVER (Samba
            // then makes it again from CUPS, without its vendor driver -> error 87 on PCs).
            return if DeletePrinterConnectionW(n.as_ptr()) != 0 { Ok(()) } else { Err(last_error()) };
        }
        let mut h: HANDLE = std::mem::zeroed();
        let mut def: PRINTER_DEFAULTSW = std::mem::zeroed();
        def.DesiredAccess = PRINTER_ALL_ACCESS;
        if OpenPrinterW(n.as_ptr(), &mut h, &def) == 0 {
            return Err(last_error());
        }
        let ok = DeletePrinter(h);
        let e = last_error();
        ClosePrinter(h);
        if ok != 0 { Ok(()) } else { Err(e) }
    }
}

pub fn set_default_printer(name: &str) -> Result<(), u32> {
    let n = w(name);
    unsafe {
        if SetDefaultPrinterW(n.as_ptr()) != 0 { Ok(()) } else { Err(last_error()) }
    }
}

// ---------------------------------------------------------------- hidden commands

pub struct CmdResult {
    pub code: Option<i32>, // None = did not finish in time (killed) or could not start
    pub output: String,
}

/// Runs a Windows tool hidden, with no keyboard (it can never wait for an invisible question)
/// and a time limit.
pub fn run(program: &str, args: &[&str], secs: u64) -> CmdResult {
    let child = Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return CmdResult { code: None, output: e.to_string() },
    };
    // Read output on threads so a full pipe never blocks the tool.
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let t1 = std::thread::spawn(move || { let mut s = String::new(); let _ = so.read_to_string(&mut s); s });
    let t2 = std::thread::spawn(move || { let mut s = String::new(); let _ = se.read_to_string(&mut s); s });
    let start = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) if start.elapsed() < Duration::from_secs(secs) => std::thread::sleep(Duration::from_millis(200)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let mut output = t1.join().unwrap_or_default();
    output.push_str(&t2.join().unwrap_or_default());
    CmdResult { code, output: output.trim().to_string() }
}

/// Runs a PowerShell script hidden (passed encoded, so no quoting problems).
pub fn powershell(script: &str, secs: u64) -> CmdResult {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    let enc = base64(&bytes);
    run(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &enc],
        secs,
    )
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_works() {
        assert_eq!(super::base64(b"Man"), "TWFu");
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"M"), "TQ==");
    }
}
