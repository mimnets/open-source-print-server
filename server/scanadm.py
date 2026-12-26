r"""scanadm.py - "scan from the PC" operations of the dashboard helper (imported by useradm.py, root).

The server starts the scan on the copier over the network (eSCL/AirScan or WSD, via SANE's
sane-airscan backend), so no PC needs a scanner driver. The person puts the paper on the copier,
clicks Scan on the dashboard's /scan page and gets a PDF or JPG in \\server\scan\users\<name> (drive S:).

Scanners:  /etc/vcl-printsrv/scanners.json (added on the dashboard, Scanners page)
SANE:      /etc/sane.d/airscan.d/printsrv.conf (written from scanners.json; install.sh rewrites it)
Pages:     /var/lib/vcl-scan/<user>/page-NNN.jpg until saved as PDF (img2pdf) or JPG
"""
import base64
import datetime as dt
import fcntl
import grp
import json
import os
import pwd
import re
import shutil
import socket
import ssl
import subprocess
import tempfile
import urllib.request
import uuid

SCANNERS = "/etc/vcl-printsrv/scanners.json"
AIRSCAN_CONF = "/etc/sane.d/airscan.d/printsrv.conf"
PENDING = "/var/lib/vcl-scan"
SERVER_CONF = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "config", "server.conf")
VALID_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$")
VALID_IP = re.compile(r"^\d{1,3}(\.\d{1,3}){3}$")
VALID_USER = re.compile(r"^[a-z_][a-z0-9_.-]{0,31}$")
VALID_FILE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9 _.()-]{0,120}\.(pdf|jpg)$")
VALID_PAGE = re.compile(r"^page-\d{3,6}\.jpg$")
SIZES = {"A4": (210, 297), "A3": (297, 420), "A5": (148, 210), "Letter": (215.9, 279.4),
         "Legal": (215.9, 355.6), "full": None}


def _conf_value(key, default=""):
    try:
        with open(SERVER_CONF, encoding="utf-8") as f:
            for line in f:
                m = re.match(r"^\s*" + key + r"\s*=\s*(.*?)\s*$", line)
                if m:
                    return m.group(1).strip("\"'")
    except OSError:
        pass
    return default


def scan_dir():
    return _conf_value("SCAN_DIR", "/srv/scan")


def _load():
    try:
        with open(SCANNERS, encoding="utf-8") as f:
            return list(json.load(f).get("scanners") or [])
    except (OSError, ValueError):
        return []


def _save(scanners):
    os.makedirs(os.path.dirname(SCANNERS), exist_ok=True)
    tmp = SCANNERS + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump({"scanners": scanners}, f, indent=1)
    os.chmod(tmp, 0o644)
    os.replace(tmp, SCANNERS)
    write_airscan_conf(scanners)


def write_airscan_conf(scanners=None):
    """SANE's airscan config for the scanners from the dashboard (install.sh calls this too)."""
    scanners = _load() if scanners is None else scanners
    if not os.path.isdir("/etc/sane.d"):
        return
    os.makedirs(os.path.dirname(AIRSCAN_CONF), exist_ok=True)
    lines = ["# Written by printsrv (dashboard > Scanners). Local edits are overwritten.",
             "[devices]"]
    for s in scanners:
        lines.append(f'"printsrv-{s["name"]}" = {s["url"]}, {"WSD" if s["proto"] == "wsd" else "eSCL"}')
    # Only the copiers above: no network search, so every scan starts at once
    lines += ["", "[options]", "discovery = disable", ""]
    with open(AIRSCAN_CONF, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))


# ---------------------------------------------------------------- finding a copier's scan service
def probe(ip):
    """{"escl": url or "", "wsd": url or "", "wsd_scan": bool} - what the copier at ip offers."""
    res = {"escl": "", "wsd": "", "wsd_scan": False}
    for base in (f"http://{ip}/eSCL", f"https://{ip}/eSCL", f"http://{ip}:8080/eSCL"):
        try:
            ctx = ssl._create_unverified_context() if base.startswith("https") else None   # copiers: self-signed
            with urllib.request.urlopen(base + "/ScannerCapabilities", timeout=4, context=ctx) as r:
                body = r.read(20000).decode("utf-8", "replace")
            if "ScannerCapabilities" in body:
                res["escl"] = base
                break
        except Exception:  # noqa: BLE001 - not there / refused / timeout
            continue
    # WS-Discovery Probe sent straight to the copier (no multicast: the firewall would drop it)
    msg = ('<?xml version="1.0" encoding="utf-8"?><soap:Envelope xmlns:soap="http://www.w3.org/2003/05/soap-envelope" '
           'xmlns:wsa="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:wsd="http://schemas.xmlsoap.org/ws/2005/04/discovery">'
           '<soap:Header><wsa:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</wsa:To>'
           '<wsa:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</wsa:Action>'
           f'<wsa:MessageID>urn:uuid:{uuid.uuid4()}</wsa:MessageID></soap:Header><soap:Body><wsd:Probe/></soap:Body></soap:Envelope>')
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.settimeout(3)
        try:
            s.sendto(msg.encode(), (ip, 3702))
            while True:
                data, addr = s.recvfrom(65535)
                if addr[0] != ip:
                    continue
                text = data.decode("utf-8", "replace")
                types = " ".join(re.findall(r"<[^>]*Types>([^<]*)<", text))
                xaddrs = " ".join(re.findall(r"<[^>]*XAddrs>([^<]*)<", text)).split()
                if "ScanDeviceType" in types:
                    res["wsd_scan"] = True
                url = next((x for x in xaddrs if x.startswith("http://")), "")
                if url and res["wsd_scan"]:
                    res["wsd"] = url
                    break
        except OSError:
            pass
    return res


def _run(cmd, timeout=60):
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout + r.stderr


def _device(name):
    """SANE device name of a printsrv scanner (airscan:w0:printsrv-NAME)."""
    code, out = _run(["scanimage", "-f", "%d%n"], timeout=40)
    for line in out.splitlines():
        if line.strip().endswith(":printsrv-" + name):
            return line.strip()
    raise RuntimeError(f"the scanner software does not see {name} - is the copier on? (dashboard > Scanners > check)")


def _options(dev):
    code, out = _run(["scanimage", "-d", dev, "-A"], timeout=60)
    def values(opt):
        m = re.search(r"--" + opt + r" ([^\[\n]+)", out)
        return [re.sub(r"dpi$", "", v.strip()) for v in m.group(1).split("|")] if m else []
    return {"resolutions": [v for v in values("resolution") if v.isdigit()] or ["150", "300"],
            "modes": values("mode") or ["Color", "Gray"], "sources": values("source") or ["Flatbed"]}


def _scanner(name):
    s = next((s for s in _load() if s["name"] == name), None)
    if not s:
        raise ValueError(f"no scanner '{name}'")
    return s


# ---------------------------------------------------------------- dashboard: Scanners page
def op_scan_list(_req):
    return {"scanners": _load()}


def op_scan_probe(req):
    ip = str(req.get("ip", "")).strip()
    if not VALID_IP.match(ip):
        raise ValueError("not an IP address")
    return {"probe": probe(ip)}


def op_scan_add(req):
    name = str(req.get("name", "")).strip()
    ip = str(req.get("ip", "")).strip()
    if not VALID_NAME.match(name):
        raise ValueError("Name: letters, digits, - and _ (e.g. Toshiba).")
    if not VALID_IP.match(ip):
        raise ValueError("IP address of the copier, e.g. 192.168.1.26.")
    p = probe(ip)
    if p["escl"]:
        proto, url = "escl", p["escl"]
    elif p["wsd"]:
        proto, url = "wsd", p["wsd"]
    else:
        raise ValueError(f"{ip} offers no network scanning (eSCL/AirScan or WSD). Turn on 'WSD scan' or "
                         "'AirPrint/eSCL' in the copier's web settings, or use scan to folder.")
    scanners = [s for s in _load() if s["name"] != name]
    entry = {"name": name, "ip": ip, "proto": proto, "url": url}
    _save(scanners + [entry])
    try:
        entry.update(_options(_device(name)))
    except (RuntimeError, subprocess.TimeoutExpired) as e:
        _save(scanners)
        raise ValueError(f"found {proto.upper()} at {url}, but could not read its settings: {e}")
    _save(scanners + [entry])
    return {"message": f"Scanner {name} added ({proto.upper()}): {', '.join(entry['sources'])}; "
                       f"{', '.join(entry['modes'])}; {entry['resolutions'][0]}-{entry['resolutions'][-1]} dpi."}


def op_scan_remove(req):
    name = str(req.get("name", ""))
    _save([s for s in _load() if s["name"] != name])
    return {"message": f"Scanner {name} removed."}


# ---------------------------------------------------------------- the person's scan page
def _print_user(req):
    user = str(req.get("username", "")).strip().lower()
    try:
        p = pwd.getpwnam(user)
        ok = VALID_USER.match(user) and p.pw_uid >= 1000 and (
            p.pw_gid == grp.getgrnam("printusers").gr_gid or user in grp.getgrnam("printusers").gr_mem)
    except KeyError:
        ok = False
    if not ok:
        raise ValueError("not a printsrv user")
    return user


def user_folder(user):
    """\\server\\scan\\users\\<user>: made for every print user (copier address book + scan page)."""
    base = os.path.join(scan_dir(), "users")
    gid = grp.getgrnam("printusers").gr_gid
    for d in (base, os.path.join(base, user)):
        if not os.path.isdir(d):
            os.makedirs(d, exist_ok=True)
            os.chown(d, 0, gid)
            os.chmod(d, 0o2775)
    return os.path.join(base, user)


def op_scan_login(req):
    """Checks a printsrv username/password (the same login as printing) against Samba."""
    user = _print_user(req)
    password = str(req.get("password", ""))
    if not password or "\n" in password:
        raise ValueError("wrong username or password")
    with tempfile.NamedTemporaryFile("w", delete=False) as f:
        os.chmod(f.name, 0o600)
        f.write(f"username = {user}\npassword = {password}\ndomain = WORKGROUP\n")
        auth = f.name
    try:
        code, out = _run(["smbclient", "-A", auth, "//127.0.0.1/scan", "-c", "exit"], timeout=20)
    finally:
        os.remove(auth)
    if code != 0:
        raise ValueError("wrong username or password")
    user_folder(user)
    return {"user": user}


def _pending(user):
    d = os.path.join(PENDING, user)
    os.makedirs(d, mode=0o700, exist_ok=True)
    return d


def _pages(user):
    d = os.path.join(PENDING, user)
    return sorted(f for f in os.listdir(d) if f.endswith(".jpg")) if os.path.isdir(d) else []


def op_scan_page(req):
    user = _print_user(req)
    s = _scanner(str(req.get("scanner", "")))
    mode = str(req.get("mode", "Color"))
    res = str(req.get("resolution", "200"))
    source = str(req.get("source", "Flatbed"))
    size = SIZES.get(str(req.get("size", "A4")), SIZES["A4"])
    # A setting this copier does not offer (the page showed another copier's list): its default
    modes, dpis, sources = s.get("modes") or ["Gray"], s.get("resolutions") or ["200"], s.get("sources") or ["Flatbed"]
    mode = mode if mode in modes else ("Color" if "Color" in modes else modes[0])
    res = res if res in dpis else ("200" if "200" in dpis else dpis[0])
    source = source if source in sources else sources[0]
    os.makedirs("/run/vcl-scan", exist_ok=True)
    with open(f"/run/vcl-scan/{s['name']}.lock", "w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise ValueError(f"{s['name']} is scanning for someone else right now - try again in a minute")
        d = _pending(user)
        before = _pages(user)
        start = int(before[-1][5:-4]) + 1 if before else 1   # not the count: a page may have been removed
        cmd = ["scanimage", "-d", _device(s["name"]), "--mode", mode, "--resolution", res,
               "--source", source, "--format=jpeg"]
        if size:
            cmd += ["-x", str(size[0]), "-y", str(size[1])]
        if source == "Flatbed":
            cmd += ["-o", os.path.join(d, f"page-{start:03d}.jpg")]
        else:   # document feeder: every sheet in it
            cmd += [f"--batch={os.path.join(d, 'page-%03d.jpg')}", f"--batch-start={start}"]
        try:
            code, out = _run(cmd, timeout=180)   # the dashboard waits up to 190 s (gunicorn: 200)
        except subprocess.TimeoutExpired:
            out = "no answer from the copier within 3 minutes"
        for p in _pages(user):   # scanimage leaves an empty file when the scan failed
            if os.path.getsize(os.path.join(d, p)) < 1024:
                os.remove(os.path.join(d, p))
    new = len(_pages(user)) - len(before)
    if new <= 0:
        last = " ".join(out.split())[-200:]
        if "out of documents" in out.lower() or "no more documents" in out.lower():
            raise ValueError("the document feeder is empty")
        raise ValueError(f"the copier did not scan ({last or 'no answer'})")
    return {"pages": len(_pages(user)), "new": new}


def op_scan_pending(req):
    user = _print_user(req)
    return {"pages": [{"name": p, "v": int(os.path.getmtime(os.path.join(PENDING, user, p)))} for p in _pages(user)]}


def _page_path(req):
    user = _print_user(req)
    name = str(req.get("page", ""))
    path = os.path.join(PENDING, user, name)
    if not VALID_PAGE.match(name) or not os.path.isfile(path):
        raise ValueError("no such page")
    return path


def op_scan_page_get(req):
    with open(_page_path(req), "rb") as f:
        return {"data": base64.b64encode(f.read()).decode()}


def op_scan_page_remove(req):
    os.remove(_page_path(req))
    return {"message": "Page removed."}


def op_scan_discard(req):
    user = _print_user(req)
    shutil.rmtree(os.path.join(PENDING, user), ignore_errors=True)
    return {"message": "Pages discarded."}


def _give(path, user):
    os.chown(path, pwd.getpwnam(user).pw_uid, grp.getgrnam("printusers").gr_gid)
    os.chmod(path, 0o664)


def _to_pdf(images, out):
    code, msg = _run(["img2pdf", "-o", out] + images, timeout=120)
    if code != 0 or not os.path.isfile(out):
        raise RuntimeError(f"could not make the PDF: {' '.join(msg.split())[-200:]}")


def op_scan_finish(req):
    """Saves the scanned pages: one PDF with all of them, or one JPG per page."""
    user = _print_user(req)
    pages = _pages(user)
    if not pages:
        raise ValueError("no pages scanned yet")
    folder = user_folder(user)
    base = "scan-" + dt.datetime.now().strftime("%Y-%m-%d_%H%M%S")
    d = os.path.join(PENDING, user)
    if req.get("format") == "jpg":
        names = [base + (f"-{i}" if len(pages) > 1 else "") + ".jpg" for i in range(1, len(pages) + 1)]
        for p, name in zip(pages, names):
            shutil.copyfile(os.path.join(d, p), os.path.join(folder, name))
    else:
        names = [base + ".pdf"]
        _to_pdf([os.path.join(d, p) for p in pages], os.path.join(folder, names[0]))
    for name in names:
        _give(os.path.join(folder, name), user)
    shutil.rmtree(d, ignore_errors=True)
    return {"files": names, "pages": len(pages)}


def op_scan_merge(req):
    """One new PDF from saved scans (PDF or JPG), oldest first. The originals stay."""
    user = _print_user(req)
    folder = user_folder(user)
    names = {str(n) for n in req.get("files") or []}
    paths = [os.path.join(folder, n) for n in names if VALID_FILE.match(n)]
    if len(paths) < 2 or len(paths) != len(names) or not all(os.path.isfile(p) for p in paths):
        raise ValueError("tick two or more files to merge")
    paths.sort(key=lambda p: (os.path.getmtime(p), p))
    name = "scan-" + dt.datetime.now().strftime("%Y-%m-%d_%H%M%S") + "-merged.pdf"
    out = os.path.join(folder, name)
    with tempfile.TemporaryDirectory() as tmp:
        parts = []
        for i, p in enumerate(paths):
            if p.endswith(".jpg"):
                _to_pdf([p], os.path.join(tmp, f"{i}.pdf"))
                p = os.path.join(tmp, f"{i}.pdf")
            parts.append(p)
        merged = os.path.join(tmp, "merged.pdf")
        code, msg = _run(["qpdf", "--empty", "--pages"] + parts + ["--", merged], timeout=120)
        if code not in (0, 3):   # 3 = done, with warnings
            raise RuntimeError(f"could not merge the files: {' '.join(msg.split())[-200:]}")
        shutil.copyfile(merged, out)
    _give(out, user)
    return {"files": [name], "merged": len(paths)}


def op_scan_files(req):
    user = _print_user(req)
    folder = os.path.join(scan_dir(), "users", user)
    files = []
    if os.path.isdir(folder):
        for e in os.scandir(folder):
            if e.is_file() and VALID_FILE.match(e.name):
                st = e.stat()
                files.append({"name": e.name, "size": st.st_size, "mtime": st.st_mtime,
                              "time": dt.datetime.fromtimestamp(st.st_mtime).strftime("%Y-%m-%d %H:%M")})
    files.sort(key=lambda f: f["mtime"], reverse=True)
    return {"files": files[:30], "folder": f"scan\\users\\{user}"}


def op_scan_get(req):
    user = _print_user(req)
    name = str(req.get("file", ""))
    if not VALID_FILE.match(name):
        raise ValueError("no such file")
    path = os.path.join(scan_dir(), "users", user, name)
    if not os.path.isfile(path) or os.path.getsize(path) > 60 * 1024 * 1024:
        raise ValueError("no such file")
    with open(path, "rb") as f:
        return {"data": base64.b64encode(f.read()).decode()}


OPS = {"scan_list": op_scan_list, "scan_probe": op_scan_probe, "scan_add": op_scan_add,
       "scan_remove": op_scan_remove, "scan_login": op_scan_login, "scan_page": op_scan_page,
       "scan_pending": op_scan_pending, "scan_discard": op_scan_discard, "scan_finish": op_scan_finish,
       "scan_files": op_scan_files, "scan_get": op_scan_get, "scan_page_get": op_scan_page_get,
       "scan_page_remove": op_scan_page_remove, "scan_merge": op_scan_merge}

if __name__ == "__main__":   # install.sh: rewrite the SANE config and the users' scan folders
    import sys
    write_airscan_conf()
    for name in sys.argv[1:]:
        if VALID_USER.match(name):
            user_folder(name)
