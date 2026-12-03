"""printeradm.py - printer operations of the dashboard helper (imported by useradm.py, runs as root).

Printers added on the dashboard are stored in /etc/vcl-printsrv/printers.local.yaml and created
by server/apply-printers.sh (the same code install.sh uses), so a later install.sh keeps them.
Printers from config/printers.yaml are never changed or removed here.
"""
import fcntl
import os
import re
import subprocess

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
    if not words:
        return {"models": []}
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

    found = search(words)
    if not found and len(words) > 1:          # full model unknown: show the brand's drivers
        found = search(words[:1])
    # Generic drivers that work with most office printers
    for ws in (["generic pcl 6"], ["generic pcl 5e"], ["generic postscript"]):
        found += [h for h in search(ws, 1) if h not in found]
    return {"models": found}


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


OPS = {"windrivers": op_windrivers, "models": op_models, "printer_add": op_printer_add,
       "printer_remove": op_printer_remove, "drivers_register": op_drivers_register,
       "printer_windows": op_printer_windows}
