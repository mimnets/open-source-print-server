"""printeradm.py - printer operations of the dashboard helper (imported by useradm.py, runs as root).

Printers added on the dashboard are stored in /etc/vcl-printsrv/printers.local.yaml and created
by server/apply-printers.sh (the same code install.sh uses), so a later install.sh keeps them.
Printers from config/printers.yaml are never changed or removed here.
"""
import fcntl
import os
import re
import shutil
import subprocess
import tempfile

import yaml

REPO = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
REPO_PRINTERS = os.path.join(REPO, "config", "printers.yaml")
LOCAL = "/etc/vcl-printsrv/printers.local.yaml"
LOCK = "/run/vcl-printeradm.lock"
DRIVER_KEY = r"HKLM\SYSTEM\CurrentControlSet\Control\Print\Environments\Windows x64\Drivers\Version-3"

VALID_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,47}$")
VALID_URI = re.compile(r"^(socket|ipp|ipps|lpd|http|https)://[A-Za-z0-9.-]+(:\d{1,5})?(/[A-Za-z0-9._~/%-]*)?$")
VALID_OID = re.compile(r"^[0-9]+(\.[0-9]+){3,40}$")


def _run(cmd, timeout=150):
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    return r.returncode, (r.stdout + r.stderr)


def _clean(text, n=80):
    return re.sub(r"[\x00-\x1f\x7f]", " ", str(text or "")).strip()[:n]


def _tail(out, n=6):
    lines = [re.sub(r"\x1b\[[0-9;]*m", "", l).strip() for l in out.splitlines() if l.strip()]
    return " | ".join(lines[-n:])


def _repo_names():
    with open(REPO_PRINTERS, encoding="utf-8") as f:
        return {str(p["name"]) for p in (yaml.safe_load(f) or {}).get("printers") or []}


def _load_local():
    try:
        with open(LOCAL, encoding="utf-8") as f:
            return list((yaml.safe_load(f) or {}).get("printers") or [])
    except FileNotFoundError:
        return []


def _save_local(printers):
    os.makedirs(os.path.dirname(LOCAL), exist_ok=True)
    tmp = LOCAL + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write("# Printers added on the dashboard (Printers > Add printer). Managed by the dashboard;\n"
                "# server/apply-printers.sh creates them. config/printers.yaml wins on a name clash.\n")
        yaml.safe_dump({"printers": printers}, f, sort_keys=False, allow_unicode=True)
    os.chmod(tmp, 0o644)
    os.replace(tmp, LOCAL)


def windows_drivers():
    code, out = _run(["net", "registry", "enumerate", DRIVER_KEY], timeout=20)
    return sorted(m.group(1).strip() for m in re.finditer(r"^Keyname\s*=\s*(.+)$", out, re.M))


def op_windrivers(_req):
    return {"drivers": windows_drivers()}


def op_models(req):
    words = [w.lower() for w in re.findall(r"[A-Za-z0-9.+-]+", str(req.get("query", "")))][:6]
    code, out = _run(["lpinfo", "-m"], timeout=60)
    lines = [l for l in out.splitlines() if " " in l and not l.startswith("driverless:")]

    def search(ws, limit=60):
        hits = []
        for line in lines:
            low = line.lower()
            if all(w in low for w in ws):
                model, desc = line.split(" ", 1)
                hits.append([model, desc.strip()])
                if len(hits) >= limit:
                    break
        return hits

    found = search(words) if words else []    # no words: only the generic drivers below
    if not found and len(words) > 1:          # full model unknown: show the brand's drivers
        found = search(words[:1])
    # Generic drivers that work with most office printers (PCL 6, PCL 5, PostScript)
    for line in lines:
        model, desc = line.split(" ", 1)
        if model in GENERIC_MODELS and [model, desc.strip()] not in found:
            found.append([model, desc.strip()])
    return {"models": found}


GENERIC_MODELS = (
    "foomatic-db-compressed-ppds:0/ppd/foomatic-ppd/Generic-PCL_6_PCL_XL_Printer-pxlmono.ppd",
    "drv:///sample.drv/generpcl.ppd",
    "foomatic-db-compressed-ppds:0/ppd/foomatic-ppd/Generic-PostScript_Printer-Postscript.ppd",
)

# Free driver packages from Ubuntu that the dashboard may install (Printers > Edit). A fixed list:
# the dashboard can never install anything else.
DRIVER_PACKS = (
    ("openprinting-ppds", "PostScript drivers from the makers (Ricoh, Kyocera, Sharp, Xerox, Konica Minolta, "
                          "Toshiba …) for printers with PostScript"),
    ("printer-driver-hpcups", "HP: most HP printers (hplip)"),
    ("printer-driver-splix", "Samsung, Xerox and Dell lasers that speak SPL/QPDL"),
    ("printer-driver-brlaser", "Brother lasers, including many without PCL/PostScript"),
    ("printer-driver-foo2zjs", "Many small lasers without PCL/PostScript: HP LaserJet 1000/1018/1020/P1005 …, "
                               "some Konica Minolta, Samsung, Xerox, Oki"),
    ("printer-driver-gutenprint", "Inkjets and photo printers: Canon, Epson, HP and many more"),
    ("printer-driver-escpr", "Epson inkjets (ESC/P-R)"),
    ("printer-driver-oki", "Oki"),
    ("printer-driver-fujixerox", "Fuji Xerox DocuPrint"),
    ("printer-driver-sag-gdi", "Ricoh Aficio SP 1000S / SP 1100S"),
    ("printer-driver-min12xxw", "Konica Minolta PagePro 1200W-1500W"),
    ("printer-driver-pxljr", "HP Color LaserJet 3500/3550/3600"),
    ("printer-driver-c2esp", "Kodak ESP inkjets"),
    ("printer-driver-ptouch", "Brother P-touch label printers"),
    ("printer-driver-dymo", "DYMO label printers"),
)


def op_driverpacks(_req):
    names = [n for n, _d in DRIVER_PACKS]
    code, out = _run(["dpkg-query", "-W", "-f", "${Package} ${db:Status-Abbrev}\n", *names], timeout=20)
    installed = {l.split()[0] for l in out.splitlines() if len(l.split()) > 1 and l.split()[1].startswith("ii")}
    return {"packs": [(n, d, n in installed) for n, d in DRIVER_PACKS]}


def op_driverpack_install(req):
    name = str(req.get("package", ""))
    if name not in {n for n, _d in DRIVER_PACKS}:
        raise ValueError("Not one of the driver packages offered here.")
    env = {**os.environ, "DEBIAN_FRONTEND": "noninteractive"}
    apt = ["apt-get", "-o", "DPkg::Lock::Timeout=60", "-q", "-y"]
    with open(LOCK, "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        subprocess.run(apt + ["update"], capture_output=True, timeout=70, env=env)
        r = subprocess.run(apt + ["install", "--no-install-recommends", name],
                           capture_output=True, text=True, timeout=110, env=env)
    if r.returncode != 0:
        raise RuntimeError(f"Could not install {name} (does the server have internet?): " + _tail(r.stdout + r.stderr, 3))
    return {"message": f"{name} installed. Search for your printer model under Mac/Linux driver."}


VALID_GLOB = re.compile(r"^[A-Za-z0-9*?._+-]{1,60}$")


def op_printer_macdriver(req):
    """For a raw (Windows-only) printer: file name pattern of the maker's Mac driver (PPD), used by
    the Mac setup script. Empty = Macs skip this printer."""
    name = str(req.get("name", "")).strip()
    pattern = str(req.get("pattern", "")).strip()
    if pattern and (not VALID_GLOB.match(pattern) or not re.search(r"[A-Za-z0-9]", pattern)):
        raise ValueError("Pattern: letters, digits and * ? . _ + - only, no spaces, e.g. *MP*2014*")
    with open(LOCK, "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        local = _load_local()
        entry = _own_entry(local, name)
        if (entry.get("drivers") or ["raw"]) != ["raw"]:
            raise ValueError("Only for printers with the Mac/Linux driver 'raw'; the others print without a Mac driver.")
        if pattern:
            entry["mac_ppd_glob"] = pattern
        else:
            entry.pop("mac_ppd_glob", None)
        _save_local(local)
    return {"message": f"{name}: Macs use the maker's Mac driver matching '{pattern}'. Run the Mac setup again on the Macs."
            if pattern else f"{name}: Macs skip this printer."}


def _model_exists(model):
    if model in ("raw", "everywhere"):
        return True
    code, out = _run(["lpinfo", "-m"], timeout=60)
    return any(line.split(" ", 1)[0] == model for line in out.splitlines())


def _reload_samba():
    _run(["smbcontrol", "smbd", "reload-printers"], timeout=20)


def op_printer_add(req):
    name = str(req.get("name", "")).strip()
    uri = str(req.get("uri", "")).strip()
    model = str(req.get("model", "")).strip()
    win_mode = str(req.get("windows_mode", "ipp"))
    win_driver = _clean(req.get("windows_driver"), 120)
    counter_oid = str(req.get("counter_oid", "") or "").strip()

    if not VALID_NAME.match(name):
        raise ValueError("Name: letters, digits, - and _ only (no spaces), up to 48 characters.")
    if not VALID_URI.match(uri):
        raise ValueError("Address not valid, e.g. socket://192.168.1.30:9100 or ipp://192.168.1.30/ipp/print")
    if win_mode not in ("smb", "ipp", "none"):
        raise ValueError("Windows mode must be smb, ipp or none.")
    if model == "everywhere" and not uri.startswith(("ipp://", "ipps://")):
        raise ValueError("Driverless (IPP Everywhere) needs an ipp:// address.")
    if win_mode == "ipp" and model == "raw":
        raise ValueError("Windows' built-in IPP driver needs a Mac/Linux driver on the server (not 'raw').")
    if win_mode == "smb" and win_driver not in windows_drivers():
        raise ValueError("Choose a Windows driver that is registered on the server.")
    if counter_oid and not VALID_OID.match(counter_oid):
        raise ValueError("Counter OID: digits and dots only.")
    if not _model_exists(model):
        raise ValueError(f"Driver '{model}' not found on the server.")

    with open(LOCK, "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        local = _load_local()
        code, _ = _run(["lpstat", "-p", name], timeout=20)
        if code == 0 or name in _repo_names() or any(str(p.get("name")) == name and not p.get("override")
                                                     for p in local):
            raise ValueError(f"A printer named {name} already exists.")
        entry = {
            "name": name,
            "description": _clean(req.get("description")) or name,
            "location": _clean(req.get("location")),
            "uri": uri,
            "drivers": [model],
            "accounting": bool(req.get("accounting")),
            "windows_mode": win_mode,
        }
        if counter_oid:
            entry["counter_oid"] = counter_oid
        if win_mode == "smb":
            entry["windows_driver"] = win_driver
        if model != "raw":
            entry["options"] = {"PageSize": "A4"}
        entry["added_by"] = _clean(req.get("by"), 40)
        local.append(entry)
        _save_local(local)

        code, out = _run([os.path.join(REPO, "server", "apply-printers.sh")], timeout=170)
        if code != 0:
            # roll back: the entry must not break the next install.sh
            _save_local([p for p in local if p is not entry])
            _run(["lpadmin", "-x", name], timeout=20)
            raise RuntimeError("Could not create the printer: " + _tail(out))
        warn = ""
        if win_mode == "smb":
            code, out = _run([os.path.join(REPO, "server", "register-drivers.sh"), "--bind-only"], timeout=120)
            if f"{name}  ->" not in out:
                warn = " Windows driver not attached yet: " + _tail(out, 3)
        _reload_samba()
    return {"message": f"Printer {name} added.{warn} PCs get it the next time they run the Windows setup."}


def op_printer_windows(req):
    """Change how Windows PCs connect to a printer: smb (vendor driver from the server) or ipp."""
    name = str(req.get("name", "")).strip()
    win_mode = str(req.get("windows_mode", ""))
    win_driver = _clean(req.get("windows_driver"), 120)
    if win_mode not in ("smb", "ipp", "none"):
        raise ValueError("Windows mode must be smb, ipp or none.")
    if win_mode == "smb" and win_driver not in windows_drivers():
        raise ValueError(f"Windows driver '{win_driver}' is not registered on the server yet.")
    with open(LOCK, "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        local = _load_local()
        own = [p for p in local if str(p.get("name")) == name and not p.get("override")]
        if own:
            entry = own[0]
        elif name in _repo_names():
            # printer of config/printers.yaml: keep that file as it is, store an override
            entry = next((p for p in local if str(p.get("name")) == name and p.get("override")), None)
            if entry is None:
                entry = {"name": name, "override": True}
                local.append(entry)
        else:
            raise ValueError(f"No printer named {name}.")
        entry["windows_mode"] = win_mode
        if win_mode == "smb":
            entry["windows_driver"] = win_driver
        else:
            entry.pop("windows_driver", None)
        _save_local(local)
        msg = f"{name}: Windows PCs now use " + (f"the driver '{win_driver}' from the server." if win_mode == "smb"
                                                  else "Windows' own IPP driver." if win_mode == "ipp" else "nothing.")
        if win_mode == "smb":
            code, out = _run([os.path.join(REPO, "server", "register-drivers.sh"), "--bind-only"], timeout=120)
            if f"{name}  ->" not in out:
                raise RuntimeError("Saved, but the driver could not be attached: " + _tail(out, 3))
        _reload_samba()
    return {"message": msg + " PCs get it the next time they run the setup."}


def op_printer_backup(req):
    """Backup printer on the PCs while this server is down (docs/backup-printer.md): on or off."""
    name = str(req.get("name", "")).strip()
    on = req.get("on") is True
    with open(LOCK, "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        local = _load_local()
        entry = next((p for p in local if str(p.get("name")) == name), None)
        if entry is None:
            if name not in _repo_names():
                raise ValueError(f"No printer named {name}.")
            entry = {"name": name, "override": True}
            local.append(entry)
        if on:
            entry["pc_backup"] = True
        else:
            entry.pop("pc_backup", None)
        _save_local(local)
    return {"message": f"{name}: backup printer on the PCs is {'on' if on else 'off'}. PCs learn it within an hour."}


def op_printer_remove(req):
    name = str(req.get("name", "")).strip()
    with open(LOCK, "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        local = _load_local()
        if not any(str(p.get("name")) == name and not p.get("override") for p in local) or name in _repo_names():
            raise ValueError(f"{name} was not added on the dashboard; it can only be changed in config/printers.yaml.")
        _save_local([p for p in local if str(p.get("name")) != name])
        _run(["lpadmin", "-x", name], timeout=30)
        _reload_samba()
    return {"message": f"Printer {name} removed. Run the Windows setup (or check-printers) on PCs to clean it up there."}


def op_drivers_register(_req):
    code, out = _run([os.path.join(REPO, "server", "register-drivers.sh"), "--no-bind"], timeout=150)
    if code != 0:
        raise RuntimeError(_tail(out))
    return {"message": "Uploaded drivers registered: " + ", ".join(windows_drivers())}


UPLOAD_DIR = "/var/lib/vcl-printdash/uploads"      # the dashboard's own state folder
VALID_UPLOAD = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,119}$")
MAX_UPLOAD = 64 * 1024 * 1024


def op_linuxdriver_install(req):
    """Install a printer maker's Linux driver uploaded on the dashboard (server/linuxdrivers.py)."""
    import linuxdrivers
    fname = str(req.get("file", ""))
    if not VALID_UPLOAD.match(fname):
        raise ValueError("Bad file name.")
    path = os.path.join(UPLOAD_DIR, fname)
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    except OSError:
        raise ValueError("Uploaded file not found.")
    try:
        st = os.fstat(fd)
        if not (st.st_mode & 0o170000 == 0o100000) or st.st_size > MAX_UPLOAD:
            raise ValueError("Not a regular file, or larger than 64 MB.")
        with tempfile.NamedTemporaryFile(dir="/run") as tmp, os.fdopen(fd, "rb", closefd=False) as src:
            shutil.copyfileobj(src, tmp)
            tmp.flush()
            stored = fname.split("-", 1)[1] if "-" in fname else fname   # drop the upload token
            with open(LOCK, "w") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                r = linuxdrivers.store_and_install(tmp.name, stored)
    finally:
        os.close(fd)
        os.remove(path)
    names = ", ".join(n for _m, n in r["models"][:8]) + (" …" if len(r["models"]) > 8 else "")
    msg = f"Linux driver installed: {names}. Choose it under Mac/Linux driver."
    if r["warnings"]:
        msg += " Warnings: " + "; ".join(r["warnings"][:5])
    return {"message": msg, "models": r["models"]}


def _queue_options(name):
    """Default settings of a queue's driver: [(key, label, [choices], default)] from lpoptions -l."""
    code, out = _run(["lpoptions", "-p", name, "-l"], timeout=20)
    opts = []
    for line in out.splitlines():
        m = re.match(r"^([^/:\s]+)/?([^:]*):\s*(.*)$", line)
        if not m:
            continue
        choices, default = [], ""
        for c in m.group(3).split():
            if c.startswith("Custom."):
                continue
            if c.startswith("*"):
                c = c[1:]
                default = c
            choices.append(c)
        if choices:
            opts.append((m.group(1), m.group(2) or m.group(1), choices, default))
    return opts


def _own_entry(local, name):
    """The dashboard entry of a printer; printers of config/printers.yaml are changed in that file."""
    if name in _repo_names():
        raise ValueError(f"{name} is set in config/printers.yaml; change it there.")
    for p in local:
        if str(p.get("name")) == name and not p.get("override"):
            return p
    raise ValueError(f"No printer named {name}.")


def _set_options(name, options):
    if options:
        args = ["lpadmin", "-p", name]
        for k, v in options.items():
            args += ["-o", f"{k}={v}"]
        code, out = _run(args, timeout=30)
        if code != 0:
            raise RuntimeError("Could not save the settings: " + _tail(out, 3))


def op_printer_options(req):
    return {"options": _queue_options(str(req.get("name", "")).strip())}


def op_printer_driver(req):
    """Change a printer's Mac/Linux driver. Windows PCs are not affected (their jobs arrive raw)."""
    name = str(req.get("name", "")).strip()
    model = str(req.get("model", "")).strip()
    if not _model_exists(model):
        raise ValueError(f"Driver '{model}' not found on the server.")
    with open(LOCK, "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        local = _load_local()
        entry = _own_entry(local, name)
        uri = str(entry.get("uri", ""))
        if model == "everywhere" and not uri.startswith(("ipp://", "ipps://")):
            raise ValueError("Driverless (IPP Everywhere) needs an ipp:// address.")
        if model == "raw" and entry.get("windows_mode") == "ipp":
            raise ValueError("Windows' built-in IPP driver needs a Mac/Linux driver on the server (not 'raw').")
        code, out = _run(["lpstat", "-v", name], timeout=20)
        device_uri = out.split(": ", 1)[1].strip() if code == 0 and ": " in out else uri
        if model == "everywhere":        # driverless asks the printer itself: needs the real address
            code, out = _run(["lpadmin", "-p", name, "-v", uri, "-m", model], timeout=120)
            _run(["lpadmin", "-p", name, "-v", device_uri], timeout=20)
        else:
            code, out = _run(["lpadmin", "-p", name, "-m", model], timeout=60)
        if code != 0:
            raise RuntimeError("Could not change the driver: " + _tail(out, 3))
        # keep the saved settings the new driver also has (e.g. PageSize A4), drop the others
        valid = {k: set(ch) for k, _l, ch, _d in _queue_options(name)}
        kept = {k: v for k, v in (entry.get("options") or {}).items() if str(v) in valid.get(k, ())}
        _set_options(name, kept)
        entry["drivers"] = [model]
        if kept:
            entry["options"] = kept
        else:
            entry.pop("options", None)
        entry.pop("mac_ppd_glob", None)
        _save_local(local)
    return {"message": f"{name}: Mac/Linux driver changed. Check its default settings below. "
                       "Windows PCs are not affected."}


def op_printer_settings(req):
    """Save a printer's default settings (tray, paper feed, duplex …) for Mac/Linux jobs."""
    name = str(req.get("name", "")).strip()
    wanted = req.get("options") or {}
    if not isinstance(wanted, dict):
        raise ValueError("Bad settings.")
    with open(LOCK, "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        local = _load_local()
        entry = _own_entry(local, name)
        current = {k: (set(ch), d) for k, _l, ch, d in _queue_options(name)}
        changed = {}
        for k, v in wanted.items():
            k, v = str(k), str(v)
            if k not in current or v not in current[k][0]:
                raise ValueError(f"Setting {k}={v} is not offered by this printer's driver.")
            if v != current[k][1]:
                changed[k] = v
        _set_options(name, changed)
        opts = dict(entry.get("options") or {})
        opts.update(changed)
        if opts:
            entry["options"] = opts
        _save_local(local)
    return {"message": f"{name}: {len(changed)} setting(s) saved." if changed else f"{name}: nothing changed."}


OPS = {"windrivers": op_windrivers, "models": op_models, "printer_add": op_printer_add,
       "printer_remove": op_printer_remove, "drivers_register": op_drivers_register,
       "printer_windows": op_printer_windows, "printer_backup": op_printer_backup, "linuxdriver_install": op_linuxdriver_install,
       "printer_options": op_printer_options, "printer_driver": op_printer_driver,
       "printer_settings": op_printer_settings, "driverpacks": op_driverpacks,
       "driverpack_install": op_driverpack_install, "printer_macdriver": op_printer_macdriver}
