"""VCL print dashboard — live jobs, printer status, usage reports.

Runs on printsrv under gunicorn (see vcl-printdash.service).
Config: /etc/vcl-printdash/config.ini  (secret key + login users, made by install.sh)
"""
import configparser
import csv
import datetime as dt
import functools
import io
import json
import os
import re
import secrets
import socket
import subprocess
import time
import zipfile
from urllib.parse import urlsplit

import cups
from flask import (Flask, Response, abort, flash, redirect, render_template,
                   request, session, url_for)
from itsdangerous import BadSignature, URLSafeSerializer
from werkzeug.security import check_password_hash

import printer_status
import usage

CONFIG_PATH = os.environ.get("VCL_DASH_CONFIG", "/etc/vcl-printdash/config.ini")
SNMP_COMMUNITY = "public"
OID_COUNTER = "1.3.6.1.2.1.43.10.2.1.4.1.1"


def read_config():
    cfg = configparser.ConfigParser()
    cfg.read(CONFIG_PATH)
    return cfg


_cfg = read_config()
app = Flask(__name__)
app.secret_key = _cfg.get("dashboard", "secret_key", fallback=None) or secrets.token_hex(32)
app.config.update(
    # Own cookie name: browsers share cookies across ports of one host, and a "session" cookie
    # with path /printers (from another service on printsrv) made /printers ask for login again.
    SESSION_COOKIE_NAME="vcl_dash_session",
    SESSION_COOKIE_HTTPONLY=True,
    SESSION_COOKIE_SAMESITE="Strict",
    SESSION_COOKIE_SECURE=_cfg.getboolean("dashboard", "https", fallback=True),
    PERMANENT_SESSION_LIFETIME=dt.timedelta(hours=8),
    MAX_CONTENT_LENGTH=64 * 1024 * 1024,   # Linux driver upload (Printers > Edit)
)

JOB_STATES = {3: "pending", 4: "held", 5: "printing", 6: "stopped",
              7: "canceled", 8: "aborted", 9: "completed"}
PRINTER_STATES = {3: "idle", 4: "printing", 5: "stopped"}


# ---------------------------------------------------------------- helpers
def login_required(view):
    @functools.wraps(view)
    def wrapper(*args, **kwargs):
        if not session.get("user"):
            return redirect(url_for("login", next=request.path))
        return view(*args, **kwargs)
    return wrapper


def csrf_token():
    if "csrf" not in session:
        session["csrf"] = secrets.token_hex(16)
    return session["csrf"]


def check_csrf():
    if not secrets.compare_digest(request.form.get("csrf", ""), session.get("csrf", "")):
        abort(400, "Bad form token, reload the page.")


app.jinja_env.globals["csrf_token"] = csrf_token


def conn():
    return cups.Connection()


def real_uri(device_uri):
    return device_uri[len("acct:/"):] if device_uri.startswith("acct:/") else device_uri


def reachable(device_uri):
    parts = urlsplit(real_uri(device_uri))
    if not parts.hostname:
        return None
    port = parts.port or {"socket": 9100, "lpd": 515, "ipp": 631, "ipps": 631, "http": 80}.get(parts.scheme, 9100)
    try:
        with socket.create_connection((parts.hostname, port), timeout=1.5):
            return True
    except ConnectionRefusedError:
        # The device is there but refuses the print port: a copier in deep sleep (it is woken
        # automatically before each job, see server/cups/acct) - not offline.
        return "asleep"
    except OSError:
        return False


def counter_oids():
    """Printer-only counters per queue from /etc/vcl-printsrv/counters.conf."""
    oids = {}
    try:
        with open("/etc/vcl-printsrv/counters.conf", encoding="utf-8") as f:
            for line in f:
                parts = line.split()
                if len(parts) >= 2 and not parts[0].startswith("#"):
                    oids[parts[0]] = parts[1]
    except OSError:
        pass
    return oids


def page_counter(device_uri, oid=OID_COUNTER):
    host = urlsplit(real_uri(device_uri)).hostname
    if not host or not re.fullmatch(r"[0-9.]+", oid):
        return None
    try:
        out = subprocess.run(["snmpget", "-v1", "-c", SNMP_COMMUNITY, "-Oqv", "-t", "1", "-r", "0", host, oid],
                             capture_output=True, text=True, timeout=4).stdout.strip()
        value = int(re.search(r"(\d+)\s*$", out).group(1))
        return value or None
    except (OSError, subprocess.TimeoutExpired, AttributeError, ValueError):
        return None


def parse_range():
    """Return (start, end, label, args) from ?period=today|month|custom&from=&to=."""
    now = dt.datetime.now().astimezone()
    today = now.replace(hour=0, minute=0, second=0, microsecond=0)
    period = request.args.get("period", "today")
    if period == "month":
        start = today.replace(day=1)
        end = today + dt.timedelta(days=1)
        label = start.strftime("%B %Y")
    elif period == "custom":
        try:
            d1 = dt.date.fromisoformat(request.args.get("from", ""))
            d2 = dt.date.fromisoformat(request.args.get("to", ""))
        except ValueError:
            d1 = d2 = today.date()
        if d2 < d1:
            d1, d2 = d2, d1
        tz = now.tzinfo
        start = dt.datetime.combine(d1, dt.time(), tz)
        end = dt.datetime.combine(d2 + dt.timedelta(days=1), dt.time(), tz)
        label = f"{d1} to {d2}"
    else:
        period = "today"
        start, end = today, today + dt.timedelta(days=1)
        label = "Today " + today.strftime("%d %b %Y")
    args = {"period": period, "from": start.date().isoformat(),
            "to": (end - dt.timedelta(days=1)).date().isoformat()}
    return start, end, label, args


# ---------------------------------------------------------------- auth
@app.route("/login", methods=["GET", "POST"])
def login():
    if request.method == "POST":
        user = request.form.get("username", "").strip()
        password = request.form.get("password", "")
        cfg = read_config()        # re-read so set-password.sh needs no restart
        stored = cfg.get("users", user, fallback=None) if user else None
        if stored and check_password_hash(stored, password):
            session.clear()
            session.permanent = True
            session["user"] = user
            nxt = request.args.get("next", "")
            return redirect(nxt if nxt.startswith("/") and not nxt.startswith("//") else url_for("jobs"))
        time.sleep(1)
        flash("Wrong username or password.", "error")
    return render_template("login.html")


@app.route("/logout", methods=["POST"])
def logout():
    session.clear()
    return redirect(url_for("login"))


# ---------------------------------------------------------------- pages
@app.route("/")
@login_required
def jobs():
    c = conn()
    attrs = ["job-id", "job-name", "job-originating-user-name", "job-printer-uri", "job-state",
             "job-state-reasons", "job-media-sheets-completed", "job-impressions-completed",
             "time-at-creation", "job-k-octets", "job-originating-host-name"]
    raw = c.getJobs(which_jobs="not-completed", my_jobs=False, requested_attributes=attrs)
    messages = {n: p.get("printer-state-message", "") for n, p in c.getPrinters().items()}
    rows = []
    for jid, a in sorted(raw.items()):
        printer = a.get("job-printer-uri", "").rsplit("/", 1)[-1]
        state = JOB_STATES.get(a.get("job-state"), str(a.get("job-state")))
        rows.append({
            "id": jid,
            "printer": printer,
            "detail": messages.get(printer, "") if state == "printing" else "",
            "user": a.get("job-originating-user-name", "-"),
            "host": a.get("job-originating-host-name", ""),
            "title": usage.clean_title(a.get("job-name", "")),
            "pages": a.get("job-impressions-completed") or a.get("job-media-sheets-completed") or 0,
            "size_kb": a.get("job-k-octets", 0),
            "state": state,
            "reasons": a.get("job-state-reasons", ""),
            "created": dt.datetime.fromtimestamp(a.get("time-at-creation", 0)).strftime("%d %b %H:%M:%S"),
        })
    return render_template("jobs.html", rows=rows, page="jobs")


@app.route("/cancel/<int:job_id>", methods=["POST"])
@login_required
def cancel(job_id):
    check_csrf()
    try:
        conn().cancelJob(job_id)
        flash(f"Job {job_id} canceled.", "ok")
    except cups.IPPError as e:
        flash(f"Could not cancel job {job_id}: {e}", "error")
    return redirect(url_for("jobs"))


@app.route("/printers")
@login_required
def printers():
    c = conn()
    queued = {}
    for a in c.getJobs(which_jobs="not-completed", my_jobs=False,
                       requested_attributes=["job-printer-uri"]).values():
        name = a.get("job-printer-uri", "").rsplit("/", 1)[-1]
        queued[name] = queued.get(name, 0) + 1
    default = c.getDefault()
    oids = counter_oids()
    rows = []
    for name, a in sorted(c.getPrinters().items()):
        uri = a.get("device-uri", "")
        health = printer_status.status(urlsplit(real_uri(uri)).hostname)
        rows.append({
            "health": health,
            "name": name,
            "info": a.get("printer-info", ""),
            "uri": real_uri(uri),
            "accounting": uri.startswith("acct:/"),
            "state": PRINTER_STATES.get(a.get("printer-state"), "?"),
            "message": a.get("printer-state-message", ""),
            "accepting": c.getPrinterAttributes(
                name, requested_attributes=["printer-is-accepting-jobs"]).get("printer-is-accepting-jobs", True),
            "online": reachable(uri),
            "queued": queued.get(name, 0),
            "counter": page_counter(uri, oids.get(name, OID_COUNTER)),
            "counter_kind": "printed pages" if name in oids else "total incl. copies",
            "default": name == default,
        })
    dash_names = {str(p["name"]) for p in all_printers() if p.get("dashboard")}
    basic, missing = windows_driver_problems()
    return render_template("printers.html", rows=rows, page="printers", dash_names=dash_names,
                           basic=basic, missing=missing)


def windows_driver_problems():
    """Printers whose Windows PCs do not get the vendor driver (no vendor printing preferences):
    basic = names on Windows' built-in driver; missing = (name, driver) linked to a driver that is
    not registered on the server (PCs then fall back to the built-in driver).
    Empty lists when the driver list cannot be read (no false alarm)."""
    res = useradm("windrivers")
    if not res.get("ok"):
        return [], []
    registered = {str(d).lower() for d in res.get("drivers", [])}
    basic, missing = [], []
    for p in windows_printer_list():
        mode, drv = p["windows_mode"], p["windows_driver"]
        if mode == "ipp" or (mode == "smb" and not drv):
            basic.append(p["name"])
        elif mode == "smb" and drv.lower() not in registered:
            missing.append((p["name"], drv))
    return basic, missing


CUPS_ERROR_LOG = "/var/log/cups/error_log"
LOG_LINE_RE = re.compile(r"^([EWIDX]) \[([^\]]+)\] (.*)$")


@app.route("/printers/<name>/log")
@login_required
def printer_log(name):
    c = conn()
    printers = c.getPrinters()
    if name not in printers:
        abort(404)
    a = printers[name]
    uri = a.get("device-uri", "")
    health = printer_status.status(urlsplit(real_uri(uri)).hostname)

    # Job ids of this printer (recent), to pick its "[Job N]" lines from the CUPS log
    job_ids = set()
    for jid, ja in c.getJobs(which_jobs="all", my_jobs=False, limit=300,
                             requested_attributes=["job-id", "job-printer-uri"]).items():
        if ja.get("job-printer-uri", "").rsplit("/", 1)[-1] == name:
            job_ids.add(str(jid))
    job_re = re.compile(r"\[Job (\d+)\]")

    events = []
    for path in (CUPS_ERROR_LOG + ".O", CUPS_ERROR_LOG):
        try:
            with open(path, encoding="utf-8", errors="replace") as f:
                for line in f:
                    m = LOG_LINE_RE.match(line.rstrip("\n"))
                    if not m:
                        continue
                    level, when, text = m.groups()
                    jm = job_re.search(text)
                    mine = name in text or (jm and jm.group(1) in job_ids)
                    important = level in "EW" or "acct:" in text or "STATE:" in text or "printer-state" in text
                    if mine and (important or level == "I"):
                        events.append({"level": level, "time": when.split(" ")[0], "text": text[:300]})
        except OSError:
            continue
    events = events[-200:][::-1]

    now = dt.datetime.now().astimezone()
    recent = [j for j in usage.load_jobs(now - dt.timedelta(days=7), now + dt.timedelta(minutes=1))
              if j["printer"] == name][:50]
    return render_template("printer_log.html", page="printers", name=name, info=a.get("printer-info", ""),
                           uri=real_uri(uri), state=PRINTER_STATES.get(a.get("printer-state"), "?"),
                           message=a.get("printer-state-message", ""), health=health,
                           events=events, recent=recent)


@app.route("/usage")
@login_required
def usage_report():
    start, end, label, args = parse_range()
    job_list = usage.load_jobs(start, end)
    by_user, by_printer, printer_names = usage.summarize(job_list)
    return render_template(
        "usage.html", page="usage", label=label, args=args,
        by_user=sorted(by_user.items(), key=lambda kv: -kv[1]["total"]),
        by_printer=sorted(by_printer.items()), printers=printer_names,
        jobs=job_list[:500], job_count=len(job_list), names=usage.full_names(),
        total=sum(p["pages"] for p in by_printer.values()),
    )


@app.route("/usage.csv")
@login_required
def usage_csv():
    start, end, label, args = parse_range()
    job_list = usage.load_jobs(start, end)
    kind = request.args.get("kind", "users")
    buf = io.StringIO()
    w = csv.writer(buf)
    if kind == "jobs":
        w.writerow(["time", "printer", "job_id", "user", "pages", "source", "computer", "document"])
        for j in job_list:
            w.writerow([j["time"].strftime("%Y-%m-%d %H:%M:%S"), j["printer"], j["job_id"], j["user"],
                        j["pages"], j["source"], j["host"], j["title"]])
    else:
        by_user, _by_printer, printer_names = usage.summarize(job_list)
        names = usage.full_names()
        w.writerow(["username", "full_name", *printer_names, "total_pages", "jobs"])
        for user, u in sorted(by_user.items()):
            w.writerow([user, names.get(user, ""), *[u[p] for p in printer_names], u["total"], u["jobs"]])
    filename = f"print-usage-{kind}-{args['from']}_{args['to']}.csv"
    return Response(buf.getvalue(), mimetype="text/csv",
                    headers={"Content-Disposition": f"attachment; filename={filename}"})


# ---------------------------------------------------------------- setup + downloads
REPO_DIR = os.environ.get("VCL_REPO", "/opt/vcl-printer")
STATE_DIR = os.environ.get("STATE_DIRECTORY", "/var/lib/vcl-printdash")
CHECKLIST_FILE = os.path.join(STATE_DIR, "checklist.json")
USERADM_SOCKET = "/run/vcl-useradm.sock"
WINDOWS_FILES = ["setup-printers.bat", "setup-printers.ps1", "reset-printers.bat", "save-login.bat",
                 "check-printers.bat", "check-printers.ps1", "printsrv-agent.ps1"]
WINDOWS_EXE = "printsrv-setup.exe"

# Rollout steps. auto: checked live by the dashboard; manual: ticked by the admin.
# One "scan_<folder>" step per copier folder (SCAN_SUBDIRS) is added in front, see checklist().
CHECKLIST = [
    ("router", "Router: DHCP reservation for the print server", "manual"),
    ("users", "Staff accounts created (Users page)", "manual"),
    ("pcs", "All Windows PCs set up (setup-printers.bat)", "manual"),
    ("mac", "Mac test: a test page to each printer", "manual"),
    ("fallback", "One week with the old print system as fallback, then switch it off", "manual"),
    ("sudo", "Remove the temporary passwordless sudo on the server", "auto"),
    ("maxjobtime", "Optional: shorter CUPS MaxJobTime for forgotten jobs", "manual"),
]


def checklist(conf):
    scans = [(f"scan_{d.lower()}", f"{d} scan-to-folder", "auto") for d in conf.get("SCAN_SUBDIRS", "").split()]
    return scans + CHECKLIST


@app.context_processor
def site_names():
    """Office name for the page header (ORG_NAME in config/server.conf)."""
    conf = server_conf()
    return {"org_name": conf.get("ORG_NAME", ""), "server_name": conf.get("SERVER_NAME", "printsrv"),
            "server_ip": conf.get("SERVER_IP", "")}


def server_conf():
    """Key=value settings from config/server.conf (no passwords in there)."""
    vals = {}
    try:
        with open(os.path.join(REPO_DIR, "config", "server.conf"), encoding="utf-8") as f:
            for line in f:
                m = re.match(r"^\s*([A-Z_][A-Z0-9_]*)\s*=\s*(.*?)\s*$", line)
                if m:
                    vals[m.group(1)] = m.group(2).strip("\"'")
    except OSError:
        pass
    return vals


def load_checklist():
    try:
        with open(CHECKLIST_FILE, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return {}


def save_checklist(data):
    tmp = CHECKLIST_FILE + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=1)
    os.replace(tmp, CHECKLIST_FILE)


def latest_file(folder):
    """(name, datetime) of the newest file in folder, or None."""
    best = None
    try:
        for e in os.scandir(folder):
            if e.is_file():
                t = e.stat().st_mtime
                if not best or t > best[1]:
                    best = (e.name, t)
    except OSError:
        return None
    return (best[0], dt.datetime.fromtimestamp(best[1])) if best else None


def server_mac(ip):
    """MAC address of the network card (for the router reservation)."""
    try:
        for nic in sorted(os.listdir("/sys/class/net")):
            if nic == "lo":
                continue
            with open(f"/sys/class/net/{nic}/address", encoding="ascii") as f:
                return f.read().strip()
    except OSError:
        pass
    return "?"


def all_printers():
    """config/printers.yaml + printers added on the dashboard (server/lib/printers.py)."""
    import sys
    lib = os.path.join(REPO_DIR, "server", "lib")
    if lib not in sys.path:
        sys.path.insert(0, lib)
    import printers as printers_cfg
    try:
        return printers_cfg.load_all(os.path.join(REPO_DIR, "config", "printers.yaml"))
    except (OSError, ValueError) as e:
        app.logger.warning("printers.yaml: %s", e)
        return []


# ---------------------------------------------------------------- add printer
PRINTER_PORTS = (9100, 631, 515)


def _port_open(ip, port, timeout=0.6):
    try:
        with socket.create_connection((ip, port), timeout=timeout):
            return True
    except OSError:
        return False


# Generic Mac/Linux drivers by printer language, best first (same list as server/printeradm.py)
GENERIC_BY_LANG = (
    ("PCL 6", "foomatic-db-compressed-ppds:0/ppd/foomatic-ppd/Generic-PCL_6_PCL_XL_Printer-pxlmono.ppd"),
    ("PostScript", "foomatic-db-compressed-ppds:0/ppd/foomatic-ppd/Generic-PostScript_Printer-Postscript.ppd"),
    ("PCL 5", "drv:///sample.drv/generpcl.ppd"),
)


def printer_languages(ip):
    """Page languages the printer says it understands (SNMP Printer-MIB prtInterpreterDescription),
    e.g. ["PCL 6", "PCL 5", "PostScript"]. [] = it did not say (SNMP off) or only its own (GDI) language."""
    try:
        # -t 2 -r 1: a copier waking from sleep answers SNMP late
        out = subprocess.run(["snmpwalk", "-v1", "-c", SNMP_COMMUNITY, "-Oqv", "-t", "2", "-r", "1", ip,
                              "1.3.6.1.2.1.43.15.1.1.5"], capture_output=True, text=True, timeout=15).stdout
    except (OSError, subprocess.TimeoutExpired):
        return []
    text = out.upper().replace(" ", "")
    langs = []
    if "PCL6" in text or "PCLXL" in text:
        langs.append("PCL 6")
    if "POSTSCRIPT" in text or re.search(r"\bPS\d?\b", out.upper()) or "BR-SCRIPT" in text or "KPDL" in text:
        langs.append("PostScript")
    if re.search(r"PCL5|PCL\b", text):
        langs.append("PCL 5")
    if "PDF" in text:
        langs.append("PDF")
    return langs


def recommended_model(langs, models, model_text="", ipp=False):
    """The Mac/Linux driver to preselect: driverless if the printer offers IPP, else a driver for
    this exact model, else the generic driver for a language the printer understands."""
    if ipp:
        return "everywhere"
    exact = matching_windows_driver(model_text, [d for _m, d in models])
    if exact:
        return next(m for m, d in models if d == exact)
    available = {m for m, _d in models}
    for lang, model in GENERIC_BY_LANG:
        if lang in langs and model in available:
            return model
    return ""


def _snmp_descr(ip):
    """Model text from the printer (SNMP sysDescr / hrDeviceDescr)."""
    for oid in ("1.3.6.1.2.1.25.3.2.1.3.1", "1.3.6.1.2.1.1.1.0"):
        try:
            out = subprocess.run(["snmpget", "-v1", "-c", SNMP_COMMUNITY, "-Oqv", "-t", "1", "-r", "0", ip, oid],
                                 capture_output=True, text=True, timeout=4).stdout.strip().strip('"')
        except (OSError, subprocess.TimeoutExpired):
            out = ""
        if out and "No Such" not in out and "Timeout" not in out:
            return re.sub(r"[\x00-\x1f]", " ", out)[:120]
    return ""


WEB_PORTS = (80, 443)
OID_DEVICE_TYPE = "1.3.6.1.2.1.25.3.2.1.2.1"      # hrDeviceType of device 1
HR_DEVICE_PRINTER = "1.3.6.1.2.1.25.3.1.5"         # ... is "printer"
PRINTER_BRANDS = re.compile(r"ricoh|aficio|canon|kyocera|toshiba|e-studio|sharp|konica|bizhub|xerox|"
                            r"brother|epson|lexmark|oki|samsung|hp |hewlett|laserjet|officejet|pantum|"
                            r"develop|nashuatec|gestetner|lanier|savin|olivetti|triumph|utax", re.I)


def _port_state(ip, port, timeout=1.5):
    """'open'; 'refused' (device there, nothing listening = switched off); 'none' (no answer)."""
    try:
        with socket.create_connection((ip, port), timeout=timeout):
            return "open"
    except ConnectionRefusedError:
        return "refused"
    except OSError:
        return "none"


def _host_alive(ip):
    """Something answers at this IP: ping, or (ping blocked) its MAC address is known on the LAN."""
    try:
        if subprocess.run(["ping", "-c", "1", "-W", "1", ip], capture_output=True, timeout=4).returncode == 0:
            return True
        out = subprocess.run(["ip", "neigh", "show", ip], capture_output=True, text=True, timeout=4).stdout
        return "lladdr" in out
    except (OSError, subprocess.TimeoutExpired):
        return False


def _is_printer_snmp(ip):
    try:
        out = subprocess.run(["snmpget", "-v1", "-c", SNMP_COMMUNITY, "-Oqvn", "-t", "1", "-r", "0", ip,
                              OID_DEVICE_TYPE], capture_output=True, text=True, timeout=4).stdout.strip()
    except (OSError, subprocess.TimeoutExpired):
        return False
    return out.endswith(HR_DEVICE_PRINTER)


def _ipp_uri(ip, scheme="ipp", port=631, paths=("/ipp/print", "/ipp", "/ipp/printer", "/")):
    """First IPP address the printer answers on (for driverless printing), or None."""
    for path in paths:
        uri = f"{scheme}://{ip}:{port}{path}"
        try:
            r = subprocess.run(["ipptool", "-q", "-T", "3", uri, "get-printer-attributes.test"],
                               capture_output=True, timeout=8)
        except (OSError, subprocess.TimeoutExpired):
            return None
        if r.returncode == 0:
            return uri
    return None


# Where the printing protocols are switched on, per brand (shown when a printer does not answer)
BRAND_HINTS = [
    (r"ricoh|aficio|nashuatec|gestetner|lanier|savin",
     "Ricoh (Web Image Monitor): log in as admin → Device Management → Configuration → "
     "Network Security (or Network → Interface) → set RAW Printing (port 9100), LPR and IPP to Enable → OK."),
    (r"canon", "Canon (Remote UI): Settings/Registration → Network Settings → TCP/IP Settings → "
     "RAW / LPD / IPP Print Settings → On."),
    (r"kyocera|utax|triumph", "Kyocera (Command Center): Network Settings → Protocol → Raw Port, LPD, IPP → On, "
     "then restart the printer."),
    (r"toshiba|e-studio", "Toshiba (TopAccess): Administration → Setup → Print Service → Enable Raw TCP, LPD, IPP → Save. "
     "Printer goes offline when idle? Administration → Setup → General → Energy Save: raise Sleep Mode."),
    (r"sharp", "Sharp: System Settings → Network Settings → Print Port Settings → RAW, LPD, IPP → Enable."),
    (r"konica|bizhub|develop", "Konica Minolta (Web Connection): Network → TCP/IP Setting → RAW Port, LPD, "
     "IPP → ON."),
    (r"hp |hewlett|laserjet|officejet", "HP (Embedded Web Server): Networking → Advanced / Protocols → "
     "enable 9100 Printing, LPD and IPP."),
    (r"brother", "Brother: Network → Network → Protocol → tick Raw Port, LPD, IPP → Submit."),
    (r"epson", "Epson (Web Config): Network Settings → Protocol → enable RAW (Port 9100), LPR, IPP."),
    (r"xerox", "Xerox: Properties → Connectivity → Protocols → enable Raw TCP/IP (port 9100), LPR, IPP."),
]


def diagnose_printer(ip, states, model):
    """Plain-language reason why nothing printable answers at ip, and what to do."""
    web = next((f"{'https' if p == 443 else 'http'}://{ip}" for p in WEB_PORTS if states.get(p) == "open"), None)
    alive = web is not None or any(s == "refused" for s in states.values()) or _host_alive(ip)
    hint = next((text for pat, text in BRAND_HINTS if re.search(pat, model or "", re.I)), None)
    if not alive:
        return {"title": f"Nothing answers at {ip}.", "web": None, "steps": [
            "Is the printer switched on and its network cable plugged in?",
            "Check the IP on the printer's own panel (network / TCP-IP settings). It must be in the same "
            "network as this server, with subnet mask 255.255.255.0 and the office router as gateway.",
            "Then click Check this printer again."]}
    server_ip = server_conf().get("SERVER_IP", "") or "this server's IP"
    if not web and not model:
        # No web page, no SNMP, no printing port: almost always a PC, phone, camera, NAS... not a printer.
        return {"title": f"The device at {ip} does not look like a printer.", "web": None, "steps": [
            "It answers on the network, but has no printer web page, does not report a printer model and "
            "refuses printing. It is probably a PC, phone, camera or other device.",
            "Check the IP on the printer's own panel (Menu → Network / TCP-IP) and type that IP above.",
            "If it really is this printer: switch on its web page (HTTP), SNMP and RAW / Port 9100 on the "
            "printer's panel, then click Check this printer again."]}
    if states.get(631) == "open":
        title = f"The printer at {ip} has its IPP port open, but did not answer a print request."
        steps = [hint or "On the printer's web page, switch on IPP printing, and RAW / Port 9100 as well.",
                 "Restart the printer after changing network settings."]
    elif any(states.get(p) == "refused" for p in PRINTER_PORTS):
        title = (f"The printer at {ip} is on the network, but refuses printing: its printing protocols are "
                 "switched off, or it is in deep sleep and did not wake up.")
        steps = ["Press any button on the printer's panel to wake it, then click Check this printer again.",
                 hint or "Still refused? On the printer's web page (log in as admin), find the network protocol "
                 "settings and switch on RAW / Port 9100 (also called \"Direct printing\" or \"Raw TCP\"), "
                 "and LPD or IPP."]
    else:
        title = (f"The printer at {ip} is on the network, but it does not let this server print "
                 "(the printing ports do not answer at all).")
        steps = ["The printer probably has an IP access list / IP filter: on its web page, allow "
                 f"{server_ip} (this server), or switch the filter off.",
                 hint or "Also check that RAW / Port 9100, LPD or IPP are switched on."]
    steps.append("Then click Check this printer again — nothing else to do here.")
    return {"title": title, "web": web, "steps": steps}


def probe_printer(ip):
    from concurrent.futures import ThreadPoolExecutor
    all_ports = PRINTER_PORTS + WEB_PORTS
    with ThreadPoolExecutor(max_workers=len(all_ports) + 1) as pool:
        model_f = pool.submit(_snmp_descr, ip)
        states = dict(zip(all_ports, pool.map(lambda p: _port_state(ip, p), all_ports)))
        model = model_f.result()
    woke = False
    if not any(states[p] == "open" for p in PRINTER_PORTS) and \
            (any(states[p] == "refused" for p in PRINTER_PORTS) or states[80] == "open" or model):
        # Copiers in deep sleep answer the web page / SNMP but refuse printing until woken;
        # SNMP wakes them. Poke and re-check for up to ~30 s.
        for _ in range(6):
            _snmp_descr(ip)
            time.sleep(5)
            states.update({p: _port_state(ip, p) for p in PRINTER_PORTS})
            if any(states[p] == "open" for p in PRINTER_PORTS):
                woke = True
                model = model or _snmp_descr(ip)
                break
    ports = [p for p in PRINTER_PORTS if states[p] == "open"]
    info = {"ip": ip, "ports": ports, "model": model, "uris": [], "states": states, "woke": woke}
    if 631 in ports:
        uri = _ipp_uri(ip)
        if uri:
            info["ipp"] = uri
            info["uris"].append((uri, "IPP — needed for driverless printing"))
    if 9100 in ports:
        info["uris"].insert(0, (f"socket://{ip}:9100", "Raw port 9100 — most reliable (recommended)"))
    if 515 in ports:
        info["uris"].append((f"lpd://{ip}/lp", "LPD"))
    if not info["uris"]:
        # Printing ports off: many printers also accept IPP on their web port. Use that if it works.
        for port, scheme in ((80, "ipp"), (443, "ipps")):
            if states[port] == "open":
                uri = _ipp_uri(ip, scheme, port, paths=("/ipp/print", "/ipp", "/ipp/printer"))
                if uri:
                    info["ipp"] = uri
                    info["ports"] = ports + [port]
                    info["uris"].append((uri, f"IPP over the printer's web port {port} "
                                         "(found automatically; 9100/631 are switched off on the printer)"))
                    break
    if not info["uris"]:
        info["ports"] = []
        info["diag"] = diagnose_printer(ip, states, model)
    return info


def scan_network(cidr_ip):
    """Hosts in the server's /24 with a printer port open."""
    from concurrent.futures import ThreadPoolExecutor
    base = ".".join(cidr_ip.split(".")[:3])
    hosts = [f"{base}.{i}" for i in range(1, 255) if f"{base}.{i}" != cidr_ip]   # not printsrv itself

    def check(ip):
        if any(_port_open(ip, p, 0.5) for p in PRINTER_PORTS):
            return ip, True
        # Printing switched off, but a web page: list it when it says it is a printer.
        if any(_port_open(ip, p, 0.5) for p in WEB_PORTS) and \
                (_is_printer_snmp(ip) or PRINTER_BRANDS.search(_snmp_descr(ip))):
            return ip, False
        return None

    with ThreadPoolExecutor(max_workers=64) as pool:
        found = [r for r in pool.map(check, hosts) if r]
    with ThreadPoolExecutor(max_workers=16) as pool:
        models = list(pool.map(_snmp_descr, [ip for ip, _ in found]))
    in_use = {}
    for name, a in conn().getPrinters().items():
        h = urlsplit(real_uri(a.get("device-uri", ""))).hostname
        if h:
            in_use[h] = name
    return [{"ip": ip, "model": m, "queue": in_use.get(ip), "printing": printing}
            for (ip, printing), m in zip(found, models)]


def model_query(descr):
    """Search words for the driver list from the printer's model text."""
    words = [w for w in re.findall(r"[A-Za-z]*\d[A-Za-z0-9-]*|[A-Za-z]{3,}", descr or "")
             if w.lower() not in ("network", "printer", "series", "model", "version", "corporation", "inc")]
    return " ".join(words[:2])


@app.route("/printers/add", methods=["GET"])
@login_required
def printer_add_form():
    conf = server_conf()
    ip = request.args.get("ip", "").strip()
    found = scan_network(conf.get("SERVER_IP", "")) if request.args.get("scan") else None
    probe = None
    if ip:
        if not re.fullmatch(r"\d{1,3}(\.\d{1,3}){3}", ip):
            flash("Type an IP address like 192.168.1.30", "error")
            ip = ""
        else:
            probe = probe_printer(ip)   # no printing port: probe["diag"] explains why (template)
    query = request.args.get("q", "") or (model_query(probe["model"]) if probe else "")
    models = useradm("models", timeout=90, query=query).get("models", []) if query or probe else []
    drivers = useradm("windrivers").get("drivers", []) if probe else []
    suggested = re.sub(r"[^A-Za-z0-9]+", "-", model_query(probe["model"]) if probe else "").strip("-").upper()
    win_driver = matching_windows_driver(probe["model"] if probe else "", drivers)
    langs = printer_languages(ip) if probe else []
    chosen = recommended_model(langs, models, probe["model"], bool(probe.get("ipp"))) if probe else ""
    return render_template("printer_add.html", page="printers", ip=ip, found=found, probe=probe,
                           query=query, models=models, drivers=drivers, suggested=suggested[:40],
                           win_driver=win_driver, langs=langs, chosen=chosen)


def matching_windows_driver(model, drivers):
    """The registered Windows vendor driver for this printer model, or "" (then Windows' built-in
    driver is the default). Needs the model number to match, e.g. "2014D" or "L805", not only
    the brand, so a Ricoh never gets another Ricoh's driver by default."""
    words = [w for w in re.split(r"[^a-z0-9]+", model.lower()) if len(w) >= 3]
    numbered = [w for w in words if any(c.isdigit() for c in w)]
    if not numbered:
        return ""
    best, score = "", 0
    for d in drivers:
        dl = d.lower()
        if not any(w in dl for w in numbered):
            continue
        s = sum(10 for w in words if w in dl) + (2 if "pcl6" in dl or "pcl 6" in dl else 0)
        if s > score:
            best, score = d, s
    return best


@app.route("/printers/add", methods=["POST"])
@login_required
def printer_add():
    check_csrf()
    f = request.form
    res = useradm("printer_add", timeout=190, name=f.get("name", ""), description=f.get("description", ""),
                  location=f.get("location", ""), uri=f.get("uri", ""), model=f.get("model", ""),
                  windows_mode=f.get("windows_mode", ""), windows_driver=f.get("windows_driver", ""),
                  accounting=f.get("accounting") == "1", counter_oid=f.get("counter_oid", ""))
    if res.get("ok"):
        flash(res["message"], "ok")
        return redirect(url_for("printers"))
    flash(res.get("error", "error"), "error")
    return redirect(url_for("printer_add_form", ip=f.get("ip", "")))


@app.route("/printers/<name>/remove", methods=["POST"])
@login_required
def printer_remove(name):
    check_csrf()
    if request.form.get("confirm") != "yes":
        flash(f"Tick 'sure' to remove {name}.", "error")
        return redirect(url_for("printers"))
    res = useradm("printer_remove", timeout=60, name=name)
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("printers"))


@app.route("/drivers/register", methods=["POST"])
@login_required
def drivers_register():
    check_csrf()
    res = useradm("drivers_register", timeout=170)
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(request.form.get("back") or url_for("printers"))


def local_back(default):
    back = request.form.get("back", "")
    return back if back.startswith("/") and not back.startswith("//") else default


@app.route("/drivers/linux", methods=["POST"])
@login_required
def linux_driver_upload():
    """Printer maker's Linux driver (.deb, .ppd, or an archive with one): the root helper installs
    its driver files (server/linuxdrivers.py)."""
    check_csrf()
    back = local_back(url_for("printers"))
    f = request.files.get("file")
    if not f or not f.filename:
        flash("Choose the driver file first.", "error")
        return redirect(back)
    safe = re.sub(r"[^A-Za-z0-9._-]+", "_", os.path.basename(f.filename)).lstrip("._")[:100] or "driver"
    fname = f"{secrets.token_hex(6)}-{safe}"
    updir = os.path.join(STATE_DIR, "uploads")
    os.makedirs(updir, mode=0o750, exist_ok=True)
    f.save(os.path.join(updir, fname))
    res = useradm("linuxdriver_install", timeout=170, file=fname)
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(back)


def dashboard_printer(name):
    p = next((p for p in all_printers() if str(p["name"]) == name), None)
    if p is None:
        abort(404)
    return p


@app.route("/printers/<name>/edit")
@login_required
def printer_edit(name):
    p = dashboard_printer(name)
    attrs = conn().getPrinters().get(name, {})
    query = request.args.get("q", "") or model_query(str(p.get("description") or name))
    models = useradm("models", timeout=90, query=query).get("models", [])
    res = useradm("printer_options", name=name)
    host = urlsplit(str(p.get("uri", ""))).hostname or ""
    langs = printer_languages(host) if host else []
    current_model = (p.get("drivers") or [""])[0]
    chosen = current_model if any(m == current_model for m, _d in models) else \
        recommended_model(langs, models, str(p.get("description") or ""))
    return render_template("printer_edit.html", page="printers", p=p, query=query, models=models,
                           current=attrs.get("printer-make-and-model", "?"), langs=langs, chosen=chosen,
                           packs=useradm("driverpacks").get("packs", []), can_backup=can_backup(p),
                           options=res.get("options", []) if res.get("ok") else [])


@app.route("/printers/<name>/driverpack", methods=["POST"])
@login_required
def printer_driverpack(name):
    check_csrf()
    res = useradm("driverpack_install", timeout=190, package=request.form.get("package", ""))
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("printer_edit", name=name))


@app.route("/printers/<name>/macdriver", methods=["POST"])
@login_required
def printer_macdriver(name):
    check_csrf()
    res = useradm("printer_macdriver", name=name, pattern=request.form.get("pattern", ""))
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("printer_edit", name=name))


@app.route("/printers/<name>/driver", methods=["POST"])
@login_required
def printer_driver(name):
    check_csrf()
    res = useradm("printer_driver", timeout=170, name=name, model=request.form.get("model", ""))
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("printer_edit", name=name))


@app.route("/printers/<name>/backup", methods=["POST"])
@login_required
def printer_backup(name):
    check_csrf()
    res = useradm("printer_backup", name=name, on=request.form.get("on") == "1")
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("printer_edit", name=name))


@app.route("/printers/<name>/settings", methods=["POST"])
@login_required
def printer_settings(name):
    check_csrf()
    options = {k[4:]: v for k, v in request.form.items() if k.startswith("opt_") and v}
    res = useradm("printer_settings", timeout=60, name=name, options=options)
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("printer_edit", name=name))


# ---------------------------------------------------------------- API for printsrv-setup.exe
# JSON only. Every call must carry the header X-Printsrv-Client: 1 - a browser page from
# another site cannot send that header (CORS), so the login cookie cannot be misused (no CSRF).
API_HEADER = "X-Printsrv-Client"


def api_client_only():
    if request.headers.get(API_HEADER) != "1":
        abort(400, "printsrv-setup.exe API")


def api_login_required(view):
    @functools.wraps(view)
    def wrapper(*args, **kwargs):
        api_client_only()
        if not session.get("user"):
            return {"ok": False, "error": "Not logged in to the dashboard."}, 401
        return view(*args, **kwargs)
    return wrapper


def tls_fingerprint():
    """SHA-256 of the dashboard's HTTPS certificate (printsrv-setup.exe checks it)."""
    import base64
    import hashlib
    try:
        with open(os.path.join(os.path.dirname(CONFIG_PATH), "tls.crt"), encoding="ascii") as f:
            pem = f.read()
        der = base64.b64decode("".join(l for l in pem.splitlines() if l and not l.startswith("-----")))
        return hashlib.sha256(der).hexdigest()
    except (OSError, ValueError):
        return ""


def can_backup(p):
    """A PC can print straight to it while the server is down: vendor driver on the PC, raw port."""
    return str(p.get("windows_mode") or "smb") == "smb" and bool(p.get("windows_driver")) \
        and str(p.get("uri") or "").startswith("socket://")


def windows_printer_list():
    # Device address and model let printsrv-setup.exe find old printers on a PC that print
    # straight to the same device (past the server) and remove them.
    try:
        cups_info = conn().getPrinters()
    except Exception:  # noqa: BLE001 - CUPS down: the list still works without models
        cups_info = {}
    rows = []
    for p in all_printers():
        mode = str(p.get("windows_mode") or "smb")
        name = str(p["name"])
        uri = urlsplit(real_uri(str(p.get("uri") or "")))
        rows.append({"name": name, "windows_mode": mode,
                     "windows_driver": str(p.get("windows_driver") or "") if mode == "smb" else "",
                     "default": bool(p.get("default")),
                     "description": str(p.get("description") or name),
                     "device_host": uri.hostname or "",
                     "device_port": (uri.port or 9100) if uri.scheme == "socket" else 0,
                     "backup": bool(p.get("pc_backup")) and can_backup(p),
                     "model": str(cups_info.get(name, {}).get("printer-make-and-model", ""))})
    return rows


@app.route("/api/pc-setup")
def api_pc_setup():
    """Public, like the Windows setup ZIP: server name/IP and the printers for Windows."""
    api_client_only()
    conf = server_conf()
    return {"ok": True, "server": conf.get("SERVER_NAME", "printsrv"), "ip": conf.get("SERVER_IP", ""),
            "printers": [p for p in windows_printer_list() if p["windows_mode"] != "none"],
            # scan to folder: share "scan", one folder per copier, the copiers' login name
            "scan_folders": conf.get("SCAN_SUBDIRS", "").split(),
            "scan_account": conf.get("SCAN_ACCOUNT", "scanner"),
            "smb1": conf.get("ENABLE_SMB1", "no").lower() in ("yes", "1", "true")}


@app.route("/api/login", methods=["POST"])
def api_login():
    api_client_only()
    data = request.get_json(silent=True) or {}
    user = str(data.get("username", "")).strip()
    password = str(data.get("password", ""))
    stored = read_config().get("users", user, fallback=None) if user else None
    if stored and check_password_hash(stored, password):
        session.clear()
        session["user"] = user
        return {"ok": True, "user": user}
    time.sleep(1)
    return {"ok": False, "error": "Wrong dashboard username or password."}, 401


@app.route("/api/printers")
@api_login_required
def api_printers():
    return {"ok": True, "printers": windows_printer_list(),
            "drivers": useradm("windrivers").get("drivers", [])}


@app.route("/api/drivers/register", methods=["POST"])
@api_login_required
def api_drivers_register():
    return useradm("drivers_register", timeout=170)


@app.route("/api/printers/<name>/windows", methods=["POST"])
@api_login_required
def api_printer_windows(name):
    data = request.get_json(silent=True) or {}
    return useradm("printer_windows", timeout=150, name=name, windows_mode=str(data.get("windows_mode", "")),
                   windows_driver=str(data.get("windows_driver", "")))


@app.route("/api/users", methods=["POST"])
@api_login_required
def api_user_add():
    """Create a print user (or give an existing print user this new password)."""
    data = request.get_json(silent=True) or {}
    user = str(data.get("username", "")).strip().lower()
    password = str(data.get("password", ""))
    res = useradm("add", username=user, full_name=str(data.get("full_name", "")), password=password)
    if not res.get("ok") and "already exists" in str(res.get("error", "")):
        res = useradm("passwd", username=user, password=password)
        if res.get("ok"):
            res["message"] = f"User {user} already existed - it now has the new password."
    return res


# ---------------------------------------------------------------- PC reports (windows/printsrv-agent.ps1)
REPORT_DIR = os.path.join(STATE_DIR, "pc-reports")
REPORT_MAX = 512 * 1024
REPORT_KEEP = 1000
REPORT_ID = re.compile(r"^\d{8}-\d{6}-[0-9a-f]{6}$")
_last_report = {}   # IP -> time of its last report (per gunicorn worker: enough to stop a flood)


def _short(value, n):
    return re.sub(r"[\x00-\x1f\x7f]", " ", str(value or "")).strip()[:n]


@app.route("/api/pc-report", methods=["POST"])
def api_pc_report():
    """Public (office network, like /api/pc-setup): a PC sends its printing report.
    Only the dashboard login can read the reports (page PC reports)."""
    api_client_only()
    if (request.content_length or 0) > REPORT_MAX:
        return {"ok": False, "error": "report too big"}, 413
    ip = request.remote_addr or "?"
    now = time.time()
    if now - _last_report.get(ip, 0) < 20:
        return {"ok": False, "error": "too many reports from this PC - try again in a minute"}, 429
    data = request.get_json(silent=True)
    if not isinstance(data, dict):
        return {"ok": False, "error": "no report"}, 400
    _last_report[ip] = now
    problems = data.get("problems") or []
    problems = [problems] if isinstance(problems, str) else list(problems)
    rid = dt.datetime.now().strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(3)
    rep = {"id": rid, "time": dt.datetime.now().strftime("%Y-%m-%d %H:%M:%S"), "ip": ip,
           "pc": _short(data.get("pc"), 64), "user": _short(data.get("user"), 120),
           "upn": _short(data.get("upn"), 120), "joined": _short(data.get("joined"), 120),
           "mdm": bool(data.get("mdm")), "mode": _short(data.get("mode"), 40),
           "problems": [_short(p, 300) for p in problems[:30]],
           "text": str(data.get("text") or "")[:REPORT_MAX]}
    os.makedirs(REPORT_DIR, exist_ok=True)
    with open(os.path.join(REPORT_DIR, rid + ".json"), "w", encoding="utf-8") as f:
        json.dump(rep, f)
    for old in sorted(os.listdir(REPORT_DIR), reverse=True)[REPORT_KEEP:]:
        try:
            os.remove(os.path.join(REPORT_DIR, old))
        except OSError:
            pass
    return {"ok": True, "id": rid}


BACKUP_ID = re.compile(r"^[A-Za-z0-9._-]{1,120}$")


@app.route("/api/backup-jobs", methods=["POST"])
def api_backup_jobs():
    """Public like /api/pc-report: jobs a PC printed on its backup printer while this server was
    down (docs/backup-printer.md). The usage report shows them as "PC (server was down)"."""
    import fcntl
    api_client_only()
    if (request.content_length or 0) > REPORT_MAX:
        return {"ok": False, "error": "too big"}, 413
    data = request.get_json(silent=True)
    if not isinstance(data, dict) or not isinstance(data.get("jobs"), list):
        return {"ok": False, "error": "no jobs"}, 400
    known = {str(p["name"]) for p in all_printers() if can_backup(p)}
    now = dt.datetime.now().astimezone()
    rows = []
    for j in data["jobs"][:1000]:
        try:
            t = dt.datetime.fromisoformat(str(j["time"])).astimezone()
            pages, job_id = int(j["pages"]), int(j["job_id"])
            printer, uid = str(j["printer"]), str(j["id"])
        except (KeyError, TypeError, ValueError):
            continue
        if printer not in known or not BACKUP_ID.match(uid) or not 0 <= pages <= 5000 \
                or not now - dt.timedelta(days=60) < t < now + dt.timedelta(hours=1):
            continue
        rows.append((uid, [uid, t.isoformat(timespec="seconds"), printer, job_id, _short(j.get("user"), 64) or "-",
                           pages, request.remote_addr or "-", _short(j.get("title"), 200)]))
    with open(usage.BACKUP_LOG, "a+", encoding="utf-8") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        f.seek(0)
        have = {line.split("\t", 1)[0] for line in f}   # a PC sends again when the answer got lost
        for uid, row in rows:
            if uid not in have:
                have.add(uid)
                f.write("\t".join(str(v) for v in row) + "\n")
    return {"ok": True, "jobs": len(rows)}


def load_report(rid):
    if not REPORT_ID.match(rid):
        abort(404)
    try:
        with open(os.path.join(REPORT_DIR, rid + ".json"), encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        abort(404)


@app.route("/reports")
@login_required
def reports():
    rows = []
    try:
        names = sorted((n for n in os.listdir(REPORT_DIR) if n.endswith(".json")), reverse=True)[:300]
    except OSError:
        names = []
    for n in names:
        try:
            with open(os.path.join(REPORT_DIR, n), encoding="utf-8") as f:
                r = json.load(f)
            r.pop("text", None)
            rows.append(r)
        except (OSError, ValueError):
            continue
    pc = request.args.get("pc", "")
    if pc:
        rows = [r for r in rows if r.get("pc") == pc]
    return render_template("reports.html", page="reports", rows=rows, pc=pc,
                           orphans=samba_orphan_jobs())


SAMBA_SPOOL = "/var/spool/samba"
SAMBA_LOG_DIR = "/var/log/samba"
SAMBA_INTERESTING = re.compile(r"NT_STATUS|auth|denied|fail|refus|error|spoolss|print", re.I)


def samba_orphan_jobs(min_age_minutes=10):
    """Jobs Samba received from a PC but never handed to CUPS (the PC shows them as pending,
    the server queue is empty). Usually a transfer that broke off."""
    import pwd
    out = []
    try:
        entries = list(os.scandir(SAMBA_SPOOL))
    except OSError:
        return out
    now = time.time()
    for e in entries:
        try:
            st = e.stat()
        except OSError:
            continue
        if e.is_file() and now - st.st_mtime > min_age_minutes * 60:
            try:
                owner = pwd.getpwuid(st.st_uid).pw_name
            except KeyError:
                owner = str(st.st_uid)
            out.append({"name": e.name, "owner": owner, "size": st.st_size,
                        "time": dt.datetime.fromtimestamp(st.st_mtime).strftime("%Y-%m-%d %H:%M")})
    return sorted(out, key=lambda o: o["time"], reverse=True)


def samba_log_lines(names, n=60):
    """Interesting lines of Samba's per-PC logs (log.<ip>, log.<pc name>), newest last."""
    lines = []
    for name in names:
        name = name.lower()
        if not name or not re.fullmatch(r"[a-z0-9._-]+", name):
            continue
        path = os.path.join(SAMBA_LOG_DIR, "log." + name)
        try:
            with open(path, encoding="utf-8", errors="replace") as f:
                text = f.read()[-400000:]
        except OSError:
            continue
        # Samba writes "[time, level] source" then the message on the next line(s)
        for block in re.split(r"\n(?=\[\d{4}/)", text):
            if SAMBA_INTERESTING.search(block) and "process_usershare_file" not in block:
                lines.append(f"log.{name}: " + " ".join(block.split()))
    return lines[-n:]


@app.route("/reports/<rid>")
@login_required
def report_view(rid):
    rep = load_report(rid)
    t = dt.datetime.strptime(rep["time"], "%Y-%m-%d %H:%M:%S").astimezone()
    jobs = [j for j in usage.load_jobs(t - dt.timedelta(days=2), t + dt.timedelta(hours=1))
            if j.get("host") == rep["ip"]][:40]
    owner_hint = rep.get("user", "").split("\\")[-1].lower()
    return render_template("report_view.html", page="reports", rep=rep, jobs=jobs,
                           samba=samba_log_lines([rep["ip"], rep.get("pc", "")]),
                           orphans=samba_orphan_jobs(), owner_hint=owner_hint)


# ---------------------------------------------------------------- PC updates (docs/pc-updates.md)
AGENT_SRC = os.path.join(REPO_DIR, "windows", "printsrv-agent.ps1")   # newest: test PCs get it
AGENT_DIR = os.path.join(STATE_DIR, "pc-updates")
AGENT_RELEASED = os.path.join(AGENT_DIR, "released.ps1")               # all other PCs get it
AGENT_PCS = os.path.join(AGENT_DIR, "pcs.json")
SHA256 = re.compile(r"^[0-9a-f]{64}$")


def agent_version(path):
    """{sha, text, time} of an agent script. Line endings do not count: Windows copies have CRLF."""
    import hashlib
    try:
        with open(path, encoding="utf-8", newline="") as f:
            text = f.read().replace("\r", "")
        return {"sha": hashlib.sha256(text.encode()).hexdigest(), "text": text,
                "time": dt.datetime.fromtimestamp(os.path.getmtime(path)).strftime("%Y-%m-%d %H:%M")}
    except OSError:
        return {"sha": "", "text": "", "time": ""}


def load_pcs():
    try:
        with open(AGENT_PCS, encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        return {}


def recent_jobs_with_ip():
    """Jobs of the last 30 days sent from a PC, newest first."""
    now = dt.datetime.now().astimezone()
    return [j for j in usage.load_jobs(now - dt.timedelta(days=30), now + dt.timedelta(minutes=1))
            if j["host"] not in ("-", "localhost")]


def change_pc(name, **values):
    """Save values for one PC and return its entry (several gunicorn workers: locked)."""
    import fcntl
    os.makedirs(AGENT_DIR, exist_ok=True)
    with open(AGENT_PCS + ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        pcs = load_pcs()
        if name not in pcs and len(pcs) >= 2000:
            abort(429)
        pcs.setdefault(name, {}).update(values)
        with open(AGENT_PCS + ".tmp", "w", encoding="utf-8") as f:
            json.dump(pcs, f, indent=1)
        os.replace(AGENT_PCS + ".tmp", AGENT_PCS)
        return pcs[name]


@app.route("/api/agent-checkin", methods=["POST"])
def api_agent_checkin():
    """Public like /api/pc-setup: a PC says which agent version it runs and learns which to get."""
    api_client_only()
    data = request.get_json(silent=True)
    data = data if isinstance(data, dict) else {}
    pc, sha, failed = (str(data.get(k) or "") for k in ("pc", "sha", "failed"))
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,63}", pc) or not SHA256.match(sha):
        return {"ok": False, "error": "bad request"}, 400
    entry = change_pc(pc.upper(), sha=sha, failed=failed if SHA256.match(failed) else "", ip=request.remote_addr or "",
                      seen=dt.datetime.now().strftime("%Y-%m-%d %H:%M"))
    new = agent_version(AGENT_SRC)["sha"]
    want = new if entry.get("test") else agent_version(AGENT_RELEASED)["sha"]
    # A PC set up by hand with the newest version keeps it
    return {"ok": True, "update": "" if sha in (want, new) else want}


@app.route("/api/agent-file/<sha>")
def api_agent_file(sha):
    api_client_only()
    for path in (AGENT_SRC, AGENT_RELEASED):
        v = agent_version(path)
        if v["sha"] and v["sha"] == sha:
            return {"ok": True, "text": v["text"]}
    return {"ok": False, "error": "no such version"}, 404


@app.route("/pcs")
@login_required
def pcs():
    new, rows = agent_version(AGENT_SRC), load_pcs()
    # Who uses the PC: the last person who printed from its address
    users = {}
    for j in recent_jobs_with_ip():
        users.setdefault(j["host"], j["user"])
    return render_template("pcs.html", page="pcs", new=new, released=agent_version(AGENT_RELEASED),
                           users=users, names=usage.full_names(),
                           pcs=[(n, p) for n, p in sorted(rows.items()) if p.get("sha")],
                           tested=sum(1 for p in rows.values() if p.get("test") and p.get("sha") == new["sha"]))


@app.route("/pcs/release", methods=["POST"])
@login_required
def pcs_release():
    check_csrf()
    new = agent_version(AGENT_SRC)
    if new["sha"] != request.form.get("sha"):
        flash("The version on the server changed meanwhile. Check again.", "error")
        return redirect(url_for("pcs"))
    os.makedirs(AGENT_DIR, exist_ok=True)
    with open(AGENT_RELEASED + ".tmp", "w", encoding="utf-8", newline="") as f:
        f.write(new["text"])
    os.replace(AGENT_RELEASED + ".tmp", AGENT_RELEASED)
    flash(f"Version {new['sha'][:8]} is released. PCs get it within an hour, or when they are switched on.", "ok")
    return redirect(url_for("pcs"))


@app.route("/pcs/<name>/test", methods=["POST"])
@login_required
def pcs_test(name):
    check_csrf()
    if name not in load_pcs():
        abort(404)
    change_pc(name, test=request.form.get("on") == "1")
    return redirect(url_for("pcs"))


@app.route("/pcs/<name>/label", methods=["POST"])
@login_required
def pcs_label(name):
    check_csrf()
    if name not in load_pcs():
        abort(404)
    change_pc(name, label=" ".join(request.form.get("label", "").split())[:60])
    return redirect(url_for("pcs"))


# ---------------------------------------------------------------- scan from the PC (server/scanadm.py)
@app.route("/scanners")
@login_required
def scan_admin(checks=None):
    res = useradm("scan_list")
    if not res.get("ok"):
        flash(res.get("error", "error"), "error")
    copiers = []
    for p in all_printers():
        host = urlsplit(real_uri(str(p.get("uri") or ""))).hostname or ""
        if re.fullmatch(r"[0-9.]+", host) and host not in [c["ip"] for c in copiers]:
            copiers.append({"name": str(p["name"]), "ip": host})
    return render_template("scanners.html", page="scanners", scanners=res.get("scanners", []),
                           copiers=copiers, checks=checks)


@app.route("/scanners/check", methods=["POST"])
@login_required
def scan_admin_check():
    check_csrf()
    checks = {}
    for ip in request.form.getlist("ip")[:10]:
        res = useradm("scan_probe", timeout=30, ip=ip)
        checks[ip] = res.get("probe") if res.get("ok") else {"error": res.get("error")}
    return scan_admin(checks=checks)


@app.route("/scanners/add", methods=["POST"])
@login_required
def scan_admin_add():
    check_csrf()
    res = useradm("scan_add", timeout=120, name=request.form.get("name", ""), ip=request.form.get("ip", ""))
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("scan_admin"))


@app.route("/scanners/<name>/remove", methods=["POST"])
@login_required
def scan_admin_remove(name):
    check_csrf()
    res = useradm("scan_remove", name=name)
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("scan_admin"))


SCAN_SIZES = ["A4", "A3", "A5", "Letter", "Legal", "full"]
# Staff stay signed in until "Sign out": an own signed cookie, because the session cookie (admin
# login) ends after hours. 400 days is the browsers' maximum; every visit starts it again.
# The root helper checks on every call that the print user still exists.
SCAN_COOKIE = "vcl_scan_login"
SCAN_COOKIE_DAYS = 400
scan_signer = URLSafeSerializer(app.secret_key, salt="scan-login")


def scan_user():
    try:
        return scan_signer.loads(request.cookies.get(SCAN_COOKIE, ""))
    except BadSignature:
        return None


def keep_scan_login(resp, user):
    resp.set_cookie(SCAN_COOKIE, scan_signer.dumps(user), max_age=SCAN_COOKIE_DAYS * 86400, httponly=True,
                    secure=app.config["SESSION_COOKIE_SECURE"], samesite="Strict")
    return resp


@app.route("/scan")
def scan_page():
    """Public page: staff sign in with their printsrv login (the same as for printing)."""
    user = scan_user()
    if not user:
        return render_template("scan_login.html", page="scan")
    scanners = useradm("scan_list").get("scanners", [])
    pending = useradm("scan_pending", username=user).get("pages", [])
    files = useradm("scan_files", username=user)
    if not files.get("ok"):
        flash(files.get("error", "error"), "error")
    page = render_template("scan.html", page="scan", user=user, scanners=scanners, pending=pending,
                           files=files.get("files", []), folder=files.get("folder", ""),
                           sizes=SCAN_SIZES, opts=session.get("scan_opts", {}), last=session.get("scan_last", []))
    return keep_scan_login(app.make_response(page), user)


@app.route("/scan/login", methods=["POST"])
def scan_login():
    check_csrf()
    res = useradm("scan_login", username=request.form.get("username", ""),
                  password=request.form.get("password", ""))
    if res.get("ok"):
        return keep_scan_login(redirect(url_for("scan_page")), res["user"])
    time.sleep(1)
    flash("Wrong printsrv username or password (the same login as for printing).", "error")
    return redirect(url_for("scan_page"))


@app.route("/scan/logout", methods=["POST"])
def scan_logout():
    check_csrf()
    session.pop("scan_last", None)
    resp = redirect(url_for("scan_page"))
    resp.delete_cookie(SCAN_COOKIE, httponly=True, secure=app.config["SESSION_COOKIE_SECURE"], samesite="Strict")
    return resp


def scan_user_required():
    check_csrf()
    user = scan_user()
    if not user:
        abort(redirect(url_for("scan_page")))
    return user


@app.route("/scan/page", methods=["POST"])
def scan_do_page():
    user = scan_user_required()
    opts = {k: request.form.get(k, "") for k in ("scanner", "mode", "resolution", "source", "size")}
    session["scan_opts"] = opts
    res = useradm("scan_page", timeout=190, username=user, **opts)
    if res.get("ok"):
        flash(f"Scanned {res['new']} page(s). Put the next page on the copier and scan again, "
              f"or save.", "ok")
    else:
        flash(res.get("error", "error"), "error")
    return redirect(url_for("scan_page"))


@app.route("/scan/finish", methods=["POST"])
def scan_do_finish():
    user = scan_user_required()
    res = useradm("scan_finish", timeout=130, username=user, format=request.form.get("format", "pdf"))
    if res.get("ok"):
        flash(f"Saved {res['pages']} page(s).", "ok")
        session["scan_last"] = res["files"][:30]
    else:
        flash(res.get("error", "error"), "error")
    return redirect(url_for("scan_page"))


@app.route("/scan/merge", methods=["POST"])
def scan_do_merge():
    user = scan_user_required()
    res = useradm("scan_merge", timeout=190, username=user, files=request.form.getlist("file")[:30])
    if res.get("ok"):
        flash(f"Merged {res['merged']} files into one PDF.", "ok")
        session["scan_last"] = res["files"]
    else:
        flash(res.get("error", "error"), "error")
    return redirect(url_for("scan_page"))


@app.route("/scan/preview/<name>")
def scan_preview(name):
    user = scan_user()
    if not user:
        return redirect(url_for("scan_page"))
    res = useradm("scan_page_get", username=user, page=name)
    if not res.get("ok"):
        abort(404)
    import base64
    return Response(base64.b64decode(res["data"]), mimetype="image/jpeg",
                    headers={"Cache-Control": "private, max-age=3600"})


@app.route("/scan/preview/<name>/remove", methods=["POST"])
def scan_preview_remove(name):
    user = scan_user_required()
    res = useradm("scan_page_remove", username=user, page=name)
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("scan_page"))


@app.route("/scan/discard", methods=["POST"])
def scan_do_discard():
    user = scan_user_required()
    res = useradm("scan_discard", username=user)
    flash(res.get("message") if res.get("ok") else res.get("error", "error"), "ok" if res.get("ok") else "error")
    return redirect(url_for("scan_page"))


@app.route("/scan/file/<name>")
def scan_file(name):
    user = scan_user()
    if not user:
        return redirect(url_for("scan_page"))
    res = useradm("scan_get", username=user, file=name)
    if not res.get("ok"):
        abort(404)
    import base64
    how = "attachment" if request.args.get("download") else "inline"
    return Response(base64.b64decode(res["data"]),
                    mimetype="image/jpeg" if name.endswith(".jpg") else "application/pdf",
                    headers={"Content-Disposition": f'{how}; filename="{name}"'})


@app.route("/download/driver-upload.zip")
@login_required
def download_driver_upload():
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for name in ("upload-driver.bat", "upload-driver.ps1", "export-drivers.ps1"):
            z.write(os.path.join(REPO_DIR, "windows", name), f"printsrv-driver-upload/{name}")
    return Response(buf.getvalue(), mimetype="application/zip",
                    headers={"Content-Disposition": "attachment; filename=printsrv-driver-upload.zip"})


@app.route("/pc-setup")
def pc_setup():
    """Public: download page for setting up a PC (no passwords in these files)."""
    try:  # for "Add a printer by hand" (CUPS may be stopped: the page still works)
        printers = [p for p in windows_printer_list() if p["windows_mode"] != "none"]
    except Exception:  # noqa: BLE001
        printers = []
    # Mac: one Terminal command. request.host is the address this browser reached the server on.
    mac_cmd = f'sudo bash -c "$(curl -fsSk https://{request.host}{url_for("download_mac")})"'
    return render_template("pc_setup.html", page="pc-setup", conf=server_conf(), printers=printers,
                           mac_cmd=mac_cmd)


@app.route("/download/windows-setup.zip")
def download_windows():
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for name in WINDOWS_FILES:
            z.write(os.path.join(REPO_DIR, "windows", name), f"printsrv-setup/{name}")
        # The setup program (built from windows/installer, see its README)
        exe = os.path.join(REPO_DIR, "windows", WINDOWS_EXE)
        if os.path.isfile(exe):
            z.write(exe, f"printsrv-setup/{WINDOWS_EXE}")
        # Current printer list, so setup/check also know printers added on the dashboard.
        # windows_driver: the Windows driver the server must have (the setup program checks it).
        lines = ["name,windows_mode,default,windows_driver"]
        for p in all_printers():
            mode = str(p.get("windows_mode") or "smb")
            if mode != "none":
                drv = str(p.get("windows_driver") or "").replace(",", " ") if mode == "smb" else ""
                lines.append(f"{p['name']},{mode},{'1' if p.get('default') else '0'},{drv}")
        z.writestr("printsrv-setup/printers.csv", "\r\n".join(lines) + "\r\n")
        conf = server_conf()
        z.writestr("printsrv-setup/site.ini", f"server={conf.get('SERVER_NAME', 'printsrv')}\r\n"
                                              f"ip={conf.get('SERVER_IP', '')}\r\n"
                                              f"dashboard_port={conf.get('DASHBOARD_PORT', '8631')}\r\n"
                                              f"cert_sha256={tls_fingerprint()}\r\n")
        z.writestr("printsrv-setup/READ-ME.txt", (
            "Before you start: the person using this PC needs a printsrv account\r\n"
            "(dashboard > Users). Setup asks for it only if their Windows login differs.\r\n"
            "\r\n"
            "1. Extract this ZIP (right-click > Extract All).\r\n"
            "2. Double-click printsrv-setup.exe and click Yes (administrator).\r\n"
            "   It checks the server and the drivers, asks for the printsrv login if needed,\r\n"
            "   sets up the printers and tells you what to do next.\r\n"
            "   (Without the .exe: right-click setup-printers.bat > Run as administrator.)\r\n"
            "   If Windows says 'Windows protected your PC': More info > Run anyway.\r\n"
            "3. Wait for SUCCESS, then print a test page.\r\n"
            "4. People who sign in with a Microsoft/Entra account or a PIN: they double-click\r\n"
            "   save-login.bat themselves (NOT as administrator) and type their print login.\r\n"
            "5. Sign out and in again: drive S: shows the scan folder.\r\n"
            "6. Printing problem? Start menu > printsrv > 'Printing problem - send report to IT'.\r\n"
            "   Scanning from the PC: desktop icon 'Scan (printsrv)'.\r\n"
            "\r\n"
            "Guides (server install, PCs, drivers, troubleshooting):\r\n"
            "https://github.com/mimnets/open-source-print-server#readme\r\n"
            "\r\n"
            "Check a PC any time: double-click check-printers.bat (no administrator needed).\r\n"
            "It shows ALL OK or what is missing, and can run the setup for you.\r\n"
            "Running setup-printers.bat again is safe: it never adds a printer twice.\r\n"
            "Stuck or broken? Right-click reset-printers.bat > Run as administrator:\r\n"
            "it removes the old printsrv printers, stuck jobs and saved logins, then sets up fresh.\r\n"))
    return Response(buf.getvalue(), mimetype="application/zip",
                    headers={"Content-Disposition": "attachment; filename=printsrv-windows-setup.zip"})


@app.route("/download/setup-mac.sh")
def download_mac():
    with open(os.path.join(REPO_DIR, "mac", "setup-mac.sh"), encoding="utf-8") as f:
        script = f.read()
    # Fill in this office's server and printers (block between the @@SITE markers)
    conf = server_conf()
    queues, raw, default = [], [], ""
    for p in all_printers():
        drivers = p.get("drivers") or ["raw"]
        drivers = [drivers] if isinstance(drivers, str) else drivers
        name = str(p["name"])
        if drivers == ["raw"]:      # Windows-only on the server: Mac needs the vendor's Mac driver
            if p.get("mac_ppd_glob"):
                raw.append(f"{name}|{p['mac_ppd_glob']}")
            continue
        queues.append(name)
        if p.get("default"):
            default = name
    q = lambda items: " ".join('"' + re.sub(r'["$`\\]', "", i) + '"' for i in items)
    site = (f'SERVER="{conf.get("SERVER_NAME", "printsrv")}.local"\n'
            f'SERVER_IP="{conf.get("SERVER_IP", "")}"\n'
            f"QUEUES=({q(queues)})\n"
            f"VENDOR_QUEUES=({q(raw)})\n"
            f'DEFAULT="{default or (queues[0] if queues else "")}"\n')
    script = re.sub(r"(# @@SITE-BEGIN[^\n]*\n).*?(# @@SITE-END)", lambda m: m.group(1) + site + m.group(2),
                    script, flags=re.S)
    data = script.encode("utf-8")
    return Response(data, mimetype="text/x-shellscript",
                    headers={"Content-Disposition": "attachment; filename=setup-mac.sh"})


@app.route("/setup")
@login_required
def setup():
    conf = server_conf()
    scan_dir = conf.get("SCAN_DIR", "/srv/scan")
    folders = [{"name": d, "latest": latest_file(os.path.join(scan_dir, d))}
               for d in conf.get("SCAN_SUBDIRS", "").split()]
    try:
        with open("/etc/samba/smb.conf", encoding="utf-8") as f:
            smb1 = bool(re.search(r"^\s*server min protocol\s*=\s*NT1", f.read(), re.M | re.I))
    except OSError:
        smb1 = None

    # Which Windows PCs printed recently (= set up and working)
    now = dt.datetime.now().astimezone()
    pcs = {}
    for j in usage.load_jobs(now - dt.timedelta(days=30), now + dt.timedelta(minutes=1)):
        h = (j.get("host") or "").strip()
        if h and h not in ("-", "localhost") and h not in pcs:
            pcs[h] = j["time"]

    state = load_checklist()
    auto = {f"scan_{f['name'].lower()}": bool(f["latest"]) for f in folders}
    auto["sudo"] = not os.path.exists("/etc/sudoers.d/90-setup")
    items = []
    for key, title, kind in checklist(conf):
        s = state.get(key, {})
        items.append({"key": key, "title": title, "kind": kind,
                      "done": auto[key] if kind == "auto" else bool(s.get("done")),
                      "by": s.get("by"), "at": s.get("at")})
    return render_template("setup.html", page="setup", conf=conf, folders=folders, smb1=smb1,
                           pcs=sorted(pcs.items(), key=lambda kv: kv[1], reverse=True),
                           items=items, mac=server_mac(conf.get("SERVER_IP")))


@app.route("/setup/check/<key>", methods=["POST"])
@login_required
def setup_check(key):
    check_csrf()
    if key not in {k for k, _t, kind in checklist(server_conf()) if kind == "manual"}:
        abort(404)
    state = load_checklist()
    if request.form.get("done") == "1":
        state[key] = {"done": True, "by": session["user"],
                      "at": dt.datetime.now().strftime("%Y-%m-%d %H:%M")}
    else:
        state.pop(key, None)
    try:
        save_checklist(state)
    except OSError as e:
        flash(f"Could not save: {e}", "error")
    return redirect(url_for("setup") + "#checklist")


# ---------------------------------------------------------------- users
def useradm(op, timeout=45, **kw):
    """Ask the root helper (server/useradm.py via vcl-useradm.socket)."""
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(timeout)
            s.connect(USERADM_SOCKET)
            s.sendall((json.dumps({"op": op, "by": session.get("user"), **kw}) + "\n").encode())
            s.shutdown(socket.SHUT_WR)
            data = b""
            while chunk := s.recv(65536):
                data += chunk
        return json.loads(data.decode() or "{}")
    except (OSError, ValueError) as e:
        return {"ok": False, "error": f"user helper not reachable ({e}); re-run install.sh"}


@app.route("/users")
@login_required
def users():
    res = useradm("list")
    accounts = res.get("users", []) if res.get("ok") else []
    if not res.get("ok"):
        flash(res.get("error", "error"), "error")
    existing = {u["username"] for u in accounts}
    names = usage.full_names()
    # People in users.csv without an account yet
    missing = [(u, full) for u, full in usage.staff_list() if u not in existing]
    # Where each user printed last
    last = {}
    for j in recent_jobs_with_ip():
        last.setdefault(j["user"], j)
    pcs = {p.get("ip"): p.get("label") or n for n, p in load_pcs().items()}
    return render_template("users.html", page="users", accounts=accounts, names=names, missing=missing,
                           last=last, pcs=pcs,
                           new_user=request.args.get("new", ""), new_name=request.args.get("name", ""))


def users_action(op, **kw):
    check_csrf()
    res = useradm(op, **kw)
    flash(res.get("message") if res.get("ok") else res.get("error", "error"),
          "ok" if res.get("ok") else "error")
    return redirect(url_for("users"))


@app.route("/users/add", methods=["POST"])
@login_required
def users_add():
    if request.form.get("password", "") != request.form.get("password2", ""):
        flash("The two passwords are not the same.", "error")
        return redirect(url_for("users", new=request.form.get("username", ""),
                                name=request.form.get("full_name", "")))
    return users_action("add", username=request.form.get("username", ""),
                        full_name=request.form.get("full_name", ""),
                        password=request.form.get("password", ""))


@app.route("/users/<name>/<action>", methods=["POST"])
@login_required
def users_change(name, action):
    if action == "password":
        if request.form.get("password", "") != request.form.get("password2", ""):
            check_csrf()
            flash("The two passwords are not the same.", "error")
            return redirect(url_for("users"))
        return users_action("passwd", username=name, password=request.form.get("password", ""))
    if action == "remove" and request.form.get("confirm") != "yes":
        check_csrf()
        flash(f"Tick 'sure' to remove {name}.", "error")
        return redirect(url_for("users"))
    if action not in ("disable", "enable", "remove"):
        abort(404)
    return users_action(action, username=name)


@app.after_request
def security_headers(resp):
    resp.headers["X-Frame-Options"] = "DENY"
    resp.headers["X-Content-Type-Options"] = "nosniff"
    resp.headers["Content-Security-Policy"] = "default-src 'self'; style-src 'self'; script-src 'self'"
    return resp


if __name__ == "__main__":   # local testing only
    app.run(host="127.0.0.1", port=8631, debug=True)
