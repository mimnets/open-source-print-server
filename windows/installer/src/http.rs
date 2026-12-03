//! HTTPS to the printsrv dashboard with Windows' own WinHTTP (no extra libraries).
//!
//! The dashboard has its own (self-signed) certificate, so Windows cannot check it the usual way.
//! Instead its SHA-256 fingerprint comes in site.ini (dashboard ZIP) and is compared on every
//! answer: a password is only ever sent after the first request has proved it is the real server.
//! Cookies (the dashboard login) are kept by WinHTTP for the life of the `Api`.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::Security::Cryptography::*;

use crate::win::{err_text, w};

pub struct Api {
    session: *mut core::ffi::c_void,
    connect: *mut core::ffi::c_void,
    pin: String, // lower-case hex SHA-256 of the certificate; empty = not known (old ZIP)
    pub verified: bool,
}

// The handles are only used from the thread that owns the Api.
unsafe impl Send for Api {}

impl Drop for Api {
    fn drop(&mut self) {
        unsafe {
            if !self.connect.is_null() {
                WinHttpCloseHandle(self.connect);
            }
            if !self.session.is_null() {
                WinHttpCloseHandle(self.session);
            }
        }
    }
}

fn ipv4_of(host: &str) -> String {
    use std::net::ToSocketAddrs;
    (host, 0)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.find(|x| x.is_ipv4()))
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|| host.to_string())
}

pub struct Reply {
    pub status: u32,
    pub body: String,
}

impl Reply {
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

fn last() -> u32 {
    unsafe { windows_sys::Win32::Foundation::GetLastError() }
}

impl Api {
    pub fn new(host: &str, port: u16, pin: &str) -> Result<Api, String> {
        unsafe {
            let agent = w("printsrv-setup/1.0");
            let session = WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, null(), null(), 0);
            if session.is_null() {
                return Err(err_text(last()));
            }
            WinHttpSetTimeouts(session, 5000, 5000, 30000, 200_000);
            // IPv4 address: a name can resolve to an IPv6 address first, which the dashboard does
            // not listen on (browsers fall back to IPv4 by themselves, WinHTTP does not)
            let h = w(&ipv4_of(host));
            let connect = WinHttpConnect(session, h.as_ptr(), port, 0);
            if connect.is_null() {
                let e = last();
                WinHttpCloseHandle(session);
                return Err(err_text(e));
            }
            Ok(Api { session, connect, pin: pin.trim().to_lowercase(), verified: false })
        }
    }

    pub fn get(&mut self, path: &str) -> Result<Reply, String> {
        self.request("GET", path, None)
    }

    pub fn post(&mut self, path: &str, body: &serde_json::Value) -> Result<Reply, String> {
        let data = serde_json::to_vec(body).unwrap_or_default();
        self.request("POST", path, Some(&data))
    }

    fn request(&mut self, verb: &str, path: &str, body: Option<&[u8]>) -> Result<Reply, String> {
        unsafe {
            let v = w(verb);
            let p = w(path);
            let req = WinHttpOpenRequest(self.connect, v.as_ptr(), p.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE);
            if req.is_null() {
                return Err(err_text(last()));
            }
            let res = self.send(req, body);
            WinHttpCloseHandle(req);
            res
        }
    }

    unsafe fn send(&mut self, req: *mut core::ffi::c_void, body: Option<&[u8]>) -> Result<Reply, String> {
        // Self-signed certificate: let WinHTTP accept it, then compare the fingerprint ourselves.
        let flags: u32 = SECURITY_FLAG_IGNORE_UNKNOWN_CA
            | SECURITY_FLAG_IGNORE_CERT_CN_INVALID
            | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID
            | SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE;
        WinHttpSetOption(req, WINHTTP_OPTION_SECURITY_FLAGS, &flags as *const u32 as *const _, 4);

        let headers = w("Content-Type: application/json\r\nX-Printsrv-Client: 1\r\n");
        let (ptr, len) = match body {
            Some(b) => (b.as_ptr() as *const core::ffi::c_void, b.len() as u32),
            None => (null(), 0),
        };
        if WinHttpSendRequest(req, headers.as_ptr(), u32::MAX, ptr, len, len, 0) == 0
            || WinHttpReceiveResponse(req, null_mut()) == 0
        {
            let e = last();
            return Err(match e {
                12029 | 12002 => format!("the dashboard does not answer (port closed or server off; {})", err_text(e)),
                _ => err_text(e),
            });
        }
        self.check_certificate(req)?;

        let mut status: u32 = 0;
        let mut size = 4u32;
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            &mut status as *mut u32 as *mut _,
            &mut size,
            null_mut(),
        );
        let mut data = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req, &mut avail) == 0 || avail == 0 {
                break;
            }
            let start = data.len();
            data.resize(start + avail as usize, 0);
            let mut read = 0u32;
            if WinHttpReadData(req, data[start..].as_mut_ptr() as *mut _, avail, &mut read) == 0 {
                break;
            }
            data.truncate(start + read as usize);
        }
        Ok(Reply { status, body: String::from_utf8_lossy(&data).to_string() })
    }

    unsafe fn check_certificate(&mut self, req: *mut core::ffi::c_void) -> Result<(), String> {
        let mut ctx: *const CERT_CONTEXT = null();
        let mut size = std::mem::size_of::<*const CERT_CONTEXT>() as u32;
        if WinHttpQueryOption(req, WINHTTP_OPTION_SERVER_CERT_CONTEXT, &mut ctx as *mut _ as *mut _, &mut size) == 0
            || ctx.is_null()
        {
            return Err("could not read the dashboard's certificate".into());
        }
        let mut hash = [0u8; 32];
        let mut len = 32u32;
        let ok = CertGetCertificateContextProperty(ctx, CERT_SHA256_HASH_PROP_ID, hash.as_mut_ptr() as *mut _, &mut len);
        CertFreeCertificateContext(ctx);
        if ok == 0 {
            return Err("could not check the dashboard's certificate".into());
        }
        let hex: String = hash[..len as usize].iter().map(|b| format!("{b:02x}")).collect();
        if self.pin.is_empty() {
            self.pin = hex; // old ZIP without fingerprint: trust this server for this run
        } else if self.pin != hex {
            return Err("the server's certificate does not match this setup (site.ini). \
                        Download a fresh setup ZIP from the dashboard - or someone is pretending to be the server."
                .into());
        }
        self.verified = true;
        Ok(())
    }
}
