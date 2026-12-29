"""Read print usage from CUPS logs.

Two sources, merged per (printer, job id):
  /var/log/cups/accounting.log*  written by the "acct" backend; exact pages from the
                                 printer's SNMP counter (method "snmp")
  /var/log/cups/page_log*        written by CUPS; correct for jobs CUPS converted itself
                                 (Mac), but only "1 page" for raw Windows jobs

Rotated files (*.gz) are read too.

Jobs printed on a PC's backup printer while the server was down come from BACKUP_LOG
(sent by the PC afterwards, see docs/backup-printer.md).
"""
import csv
import datetime as dt
import glob
import gzip
import os
import re

LOG_DIR = os.environ.get("VCL_CUPS_LOG_DIR", "/var/log/cups")
BACKUP_LOG = os.path.join(os.environ.get("STATE_DIRECTORY", "/var/lib/vcl-printdash"), "backup-jobs.log")
CONF_DIR = os.environ.get("VCL_DASH_CONF_DIR", "/etc/vcl-printdash")

# PageLogFormat set by install.sh:
# %p %u %j %T %P %C %{job-originating-host-name} %{media} %{sides} %{job-name}
PAGE_RE = re.compile(
    r"^(?P<printer>\S+) (?P<user>\S+) (?P<job>\d+) \[(?P<time>[^\]]+)\] "
    r"(?P<page>\S+) (?P<copies>\S+) (?P<host>\S+) (?P<media>\S+) (?P<sides>\S+) ?(?P<title>.*)$"
)


SMBPRN_RE = re.compile(r"^smbprn\.\d+\s*")


def clean_title(title):
    """Samba prefixes job names with 'smbprn.00000012 '; drop it."""
    return SMBPRN_RE.sub("", title or "").strip() or "(no name)"


def _open(path):
    if path.endswith(".gz"):
        return gzip.open(path, "rt", encoding="utf-8", errors="replace")
    return open(path, encoding="utf-8", errors="replace")


def _files(prefix, since):
    """Log files that may hold entries newer than `since` (skip old rotated files)."""
    out = []
    for path in glob.glob(os.path.join(LOG_DIR, prefix + "*")):
        try:
            mtime = dt.datetime.fromtimestamp(os.path.getmtime(path)).astimezone()
        except OSError:
            continue
        if mtime >= since:
            out.append(path)
    return sorted(out)


def _load_aliases():
    aliases = {}
    try:
        with open(os.path.join(CONF_DIR, "user-aliases.csv"), encoding="utf-8") as f:
            for row in csv.reader(f):
                if len(row) >= 2 and row[0] and not row[0].startswith("#") and row[0] != "alias":
                    aliases[row[0].strip().lower()] = row[1].strip().lower()
    except OSError:
        pass
    return aliases


def full_names():
    names = {}
    # Users added on the dashboard Users page: full name from the Linux account (gecos)
    try:
        import grp, pwd
        gid = grp.getgrnam("printusers").gr_gid
        for p in pwd.getpwall():
            if p.pw_gid == gid and p.pw_gecos and p.pw_gecos != p.pw_name:
                names[p.pw_name] = p.pw_gecos.split(",")[0]
    except (KeyError, ImportError):
        pass
    for user, full in staff_list():
        names[user] = full
    return names


def staff_list():
    """(username, full_name) from users.csv. Skips the header, # comments, empty and odd lines."""
    people = []
    try:
        with open(os.path.join(CONF_DIR, "users.csv"), encoding="utf-8") as f:
            for row in csv.reader(f):
                user = (row[0] if row else "").strip().lower()
                if not user or user.startswith("#") or user == "username":
                    continue
                people.append((user, (row[1] if len(row) > 1 else "").strip()))
    except (OSError, UnicodeDecodeError, csv.Error):
        pass
    return people


def _norm_user(user, aliases):
    u = (user or "-").strip().lower()
    if "\\" in u:                 # WORKGROUP\user
        u = u.rsplit("\\", 1)[1]
    return aliases.get(u, u)


def load_jobs(start, end):
    """Jobs with start <= time < end, newest first.

    Each job: dict(time, printer, job_id, user, pages, source, host, title)
    source: "counter" (printer's SNMP counter), "document" (pages of the PDF sent),
            "backup" (counted by the PC while the server was down),
            or "cups" (CUPS page_log; raw jobs may show 1)
    """
    aliases = _load_aliases()
    jobs = {}

    for path in _files("page_log", start):
        with _open(path) as f:
            for line in f:
                m = PAGE_RE.match(line.rstrip("\n"))
                if not m:
                    continue
                try:
                    t = dt.datetime.strptime(m["time"], "%d/%b/%Y:%H:%M:%S %z")
                except ValueError:
                    continue
                key = (m["printer"], m["job"])
                j = jobs.setdefault(key, {
                    "time": t, "printer": m["printer"], "job_id": int(m["job"]),
                    "user": _norm_user(m["user"], aliases), "pages": 0, "cups_total": None,
                    "source": "cups", "host": m["host"], "title": clean_title(m["title"]),
                })
                copies = int(m["copies"]) if m["copies"].isdigit() else 1
                if m["page"] == "total":
                    j["cups_total"] = copies
                else:
                    j["pages"] += copies

    for j in jobs.values():
        if j["cups_total"] is not None:
            j["pages"] = j["cups_total"]

    for path in _files("accounting.log", start):
        with _open(path) as f:
            for line in f:
                parts = line.rstrip("\n").split("\t")
                if len(parts) < 11:
                    continue
                ts, printer, job_id, user, pages, method = parts[:6]
                try:
                    t = dt.datetime.fromisoformat(ts)
                    pages = int(pages)
                except ValueError:
                    continue
                key = (printer, job_id)
                j = jobs.get(key)
                if j is None:
                    j = jobs[key] = {
                        "time": t, "printer": printer, "job_id": int(job_id),
                        "user": _norm_user(user, aliases), "pages": 0, "cups_total": None,
                        "source": "cups", "host": "-", "title": clean_title(parts[10]),
                    }
                if method in ("snmp", "pdf") and pages >= 0:
                    j["pages"] = pages
                    j["source"] = "counter" if method == "snmp" else "document"

    try:
        with open(BACKUP_LOG, encoding="utf-8") as f:
            for line in f:
                uid, ts, printer, job_id, user, pages, host, title = line.rstrip("\n").split("\t")
                jobs[(printer, uid)] = {
                    "time": dt.datetime.fromisoformat(ts), "printer": printer, "job_id": int(job_id),
                    "user": _norm_user(user, aliases), "pages": int(pages), "cups_total": None,
                    "source": "backup", "host": host, "title": clean_title(title),
                }
    except FileNotFoundError:
        pass

    result = [j for j in jobs.values() if start <= j["time"] < end]
    result.sort(key=lambda j: j["time"], reverse=True)
    return result


def summarize(jobs):
    """Return (by_user, by_printer, printers) for the report tables."""
    printers = sorted({j["printer"] for j in jobs})
    by_user, by_printer = {}, {}
    for j in jobs:
        u = by_user.setdefault(j["user"], {"total": 0, "jobs": 0, "estimated": False, **{p: 0 for p in printers}})
        u[j["printer"]] += j["pages"]
        u["total"] += j["pages"]
        u["jobs"] += 1
        p = by_printer.setdefault(j["printer"], {"pages": 0, "jobs": 0, "estimated": 0})
        p["pages"] += j["pages"]
        p["jobs"] += 1
        if j["source"] == "cups":
            u["estimated"] = True
            p["estimated"] += 1
    return by_user, by_printer, printers
