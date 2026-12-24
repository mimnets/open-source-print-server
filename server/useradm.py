#!/usr/bin/env python3
"""useradm.py - root helper for the dashboard's Users page.

Started by systemd for each connection to /run/vcl-useradm.sock (vcl-useradm.socket;
only root and group printdash may connect). Reads ONE JSON request line from stdin,
writes ONE JSON reply line to stdout.

Requests:  {"op": "list"}
           {"op": "add",     "username": u, "full_name": n, "password": p, "by": admin}
           {"op": "passwd",  "username": u, "password": p, "by": admin}
           {"op": "disable"|"enable"|"remove", "username": u, "by": admin}

It only ever touches print users: accounts in group printusers with a nologin shell and
uid >= 1000. System and admin accounts are refused. The scan account and print
admins cannot be removed here.
"""
import grp
import json
import os
import pwd
import re
import subprocess
import sys

VALID_USER = re.compile(r"^[a-z_][a-z0-9_.-]{0,31}$")
NOLOGIN = ("/usr/sbin/nologin", "/sbin/nologin", "/bin/false")
SERVER_CONF = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "config", "server.conf")


def log(msg):
    print("useradm: " + msg, file=sys.stderr, flush=True)


def conf_value(key, default=""):
    try:
        with open(SERVER_CONF, encoding="utf-8") as f:
            for line in f:
                m = re.match(r"^\s*" + key + r"\s*=\s*(.*?)\s*$", line)
                if m:
                    return m.group(1).strip("\"'")
    except OSError:
        pass
    return default


def group_members(name):
    try:
        g = grp.getgrnam(name)
    except KeyError:
        return set()
    members = set(g.gr_mem)
    members.update(p.pw_name for p in pwd.getpwall() if p.pw_gid == g.gr_gid)
    return members


def is_print_user(name):
    try:
        p = pwd.getpwnam(name)
    except KeyError:
        return False
    return p.pw_uid >= 1000 and p.pw_shell in NOLOGIN and name in group_members("printusers")


def samba_accounts():
    """{username: disabled(bool)} from pdbedit."""
    out = subprocess.run(["pdbedit", "-L", "-v"], capture_output=True, text=True, timeout=20).stdout
    accounts, user = {}, None
    for line in out.splitlines():
        if line.startswith("Unix username:"):
            user = line.split(":", 1)[1].strip()
            accounts[user] = False
        elif line.startswith("Account Flags:") and user:
            accounts[user] = "D" in line.split(":", 1)[1]
    return accounts


def run(cmd, stdin=None):
    r = subprocess.run(cmd, input=stdin, capture_output=True, text=True, timeout=30)
    if r.returncode != 0:
        raise RuntimeError((r.stderr or r.stdout or "failed").strip().splitlines()[-1][:200])
    return r.stdout


def check_password(pw):
    if not isinstance(pw, str) or not pw or len(pw) > 128 or "\n" in pw or "\r" in pw:
        raise ValueError("Password must be 1-128 characters, one line.")
    return pw


def set_samba_password(user, pw, new):
    run(["smbpasswd", "-s", "-a", user] if new else ["smbpasswd", "-s", user], stdin=f"{pw}\n{pw}\n")
    run(["smbpasswd", "-e", user])


def op_list(_req):
    accounts = samba_accounts()
    admins = group_members("printadmin")
    scan = conf_value("SCAN_ACCOUNT", "scanner")
    users = []
    for name in sorted(group_members("printusers")):
        if not is_print_user(name):
            continue
        p = pwd.getpwnam(name)
        users.append({
            "username": name,
            "full_name": p.pw_gecos.split(",")[0],
            "samba": name in accounts,
            "disabled": accounts.get(name, False),
            "printadmin": name in admins,
            "scan_account": name == scan,
        })
    return {"users": users}


def op_add(req):
    user = str(req.get("username", "")).strip().lower()
    full = re.sub(r"[:,\n\r\t]", " ", str(req.get("full_name", ""))).strip()[:60] or user
    pw = check_password(req.get("password"))
    if not VALID_USER.match(user):
        raise ValueError("Username: lowercase letters, digits, . _ - (start with a letter).")
    try:
        pwd.getpwnam(user)
        exists = True
    except KeyError:
        exists = False
    if exists and not is_print_user(user):
        raise ValueError(f"'{user}' is a system or admin account on the server; choose another name.")
    accounts = samba_accounts()
    if exists and user in accounts:
        raise ValueError(f"'{user}' already exists. Use 'Set password' instead.")
    if not exists:
        run(["useradd", "-M", "-N", "-g", "printusers", "-d", "/nonexistent",
             "-s", "/usr/sbin/nologin", "-c", full, user])
    set_samba_password(user, pw, new=True)
    try:
        scanadm.user_folder(user)   # \\server\scan\users\<user> (scan page, copier address book)
    except OSError as e:
        log(f"scan folder for {user}: {e}")
    log(f"added {user} ({full}) by {req.get('by', '?')}")
    return {"message": f"User {user} created."}


def print_user_or_error(req):
    user = str(req.get("username", "")).strip().lower()
    if not VALID_USER.match(user) or not is_print_user(user):
        raise ValueError(f"'{user}' is not a print user.")
    return user


def op_passwd(req):
    user = print_user_or_error(req)
    pw = check_password(req.get("password"))
    set_samba_password(user, pw, new=user not in samba_accounts())
    log(f"password of {user} changed by {req.get('by', '?')}")
    return {"message": f"Password of {user} changed."}


def op_disable(req):
    user = print_user_or_error(req)
    run(["smbpasswd", "-d", user])
    log(f"disabled {user} by {req.get('by', '?')}")
    return {"message": f"{user} disabled (cannot print until enabled again)."}


def op_enable(req):
    user = print_user_or_error(req)
    if user not in samba_accounts():
        raise ValueError(f"{user} has no password yet. Use 'Set password'.")
    run(["smbpasswd", "-e", user])
    log(f"enabled {user} by {req.get('by', '?')}")
    return {"message": f"{user} enabled."}


def op_remove(req):
    user = print_user_or_error(req)
    if user == conf_value("SCAN_ACCOUNT", "scanner"):
        raise ValueError("The copiers use this account for scanning; it cannot be removed here.")
    if user in group_members("printadmin"):
        raise ValueError("Print admins cannot be removed here (use the server).")
    if user in samba_accounts():
        run(["pdbedit", "-x", "-u", user])
    run(["userdel", user])
    log(f"removed {user} by {req.get('by', '?')}")
    return {"message": f"{user} removed. Their print history stays in the usage reports."}


OPS = {"list": op_list, "add": op_add, "passwd": op_passwd,
       "disable": op_disable, "enable": op_enable, "remove": op_remove}

# Printer operations (Printers > Add printer) live in printeradm.py next to this file.
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import printeradm  # noqa: E402
import scanadm  # noqa: E402  (scan from the PC: dashboard > Scanners, /scan page)

OPS.update(printeradm.OPS)
OPS.update(scanadm.OPS)


def main():
    try:
        line = sys.stdin.readline(8192)
        req = json.loads(line)
        fn = OPS.get(req.get("op"))
        if not fn:
            raise ValueError("unknown request")
        reply = {"ok": True, **fn(req)}
    except (ValueError, RuntimeError, json.JSONDecodeError) as e:
        reply = {"ok": False, "error": str(e)}
    except Exception as e:  # never leave the dashboard without an answer
        log(f"internal error: {e!r}")
        reply = {"ok": False, "error": "internal error, see: journalctl -u 'vcl-useradm@*'"}
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()


if __name__ == "__main__":
    main()
