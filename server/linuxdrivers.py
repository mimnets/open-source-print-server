#!/usr/bin/env python3
"""linuxdrivers.py - install a printer maker's Linux (Mac/Linux side) driver on the server.

Used by the dashboard (Printers > Edit > Upload Linux driver, via the root helper) and by
install.sh, which installs every stored package again (e.g. on a new server after restore.sh).

Accepts what printer makers ship: a .deb, a .ppd / .ppd.gz, or a .zip / .tar.gz / self-extracting
.exe containing one of these. Only the driver files are taken: the PPD files and the CUPS filter
programs they name. The package's install scripts are never run (they would run as root).

Usage: sudo python3 -I server/linuxdrivers.py --reinstall
"""
import gzip
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

STORE = "/etc/vcl-printsrv/linux-drivers"     # uploaded packages, kept for reinstalls (backed up)
MODEL_DIR = "/usr/share/cups/model"
FILTER_DIR = "/usr/lib/cups/filter"
MAX_UNPACKED = 500 * 1024 * 1024
ARCHIVES = (".deb", ".zip", ".exe", ".tar", ".tgz", ".tar.gz", ".tar.bz2", ".tar.xz")
ELF_MACHINE = {"x86_64": 62, "aarch64": 183, "armv7l": 40, "i686": 3}


def _owned_by_package(path):
    return subprocess.run(["dpkg", "-S", path], capture_output=True).returncode == 0


def _same(a, b):
    with open(a, "rb") as fa, open(b, "rb") as fb:
        return fa.read() == fb.read()


def _unpack(path, work, depth=0):
    """Unpack an archive into a new folder in work, then any archives inside it."""
    low = path.lower()
    out = tempfile.mkdtemp(dir=work)
    if low.endswith(".deb"):
        subprocess.run(["dpkg-deb", "-x", path, out], check=True, capture_output=True, timeout=120)
    elif zipfile.is_zipfile(path):                        # .zip and self-extracting .exe
        with zipfile.ZipFile(path) as z:
            if sum(i.file_size for i in z.infolist()) > MAX_UNPACKED:
                raise ValueError("The archive is too large.")
            z.extractall(out)
    elif tarfile.is_tarfile(path):
        with tarfile.open(path) as t:
            if sum(m.size for m in t.getmembers()) > MAX_UNPACKED:
                raise ValueError("The archive is too large.")
            t.extractall(out, filter="data")
    else:
        return
    if depth < 3:
        for root, _dirs, files in os.walk(out):
            for f in files:
                p = os.path.join(root, f)
                if f.lower().endswith(ARCHIVES) and os.path.isfile(p) and not os.path.islink(p):
                    _unpack(p, work, depth + 1)


def _ppd_text(path):
    opener = gzip.open if path.lower().endswith(".gz") else open
    with opener(path, "rt", encoding="latin-1") as f:
        return f.read()


def _model_name(path):
    """Where the PPD goes below MODEL_DIR; that path is also its driver name in CUPS (lpinfo -m)."""
    p = path.replace(os.sep, "/")
    for marker in ("/usr/share/cups/model/", "/usr/share/ppd/"):
        if marker in p:
            return p.split(marker, 1)[1]
    return "printsrv/" + os.path.basename(p)


def _elf_machine(path):
    with open(path, "rb") as f:
        head = f.read(20)
    if head[:4] != b"\x7fELF":
        return None
    return int.from_bytes(head[18:20], "little" if head[5] == 1 else "big")


def _pick_filter(candidates):
    """The filter program for this server: an ELF for this CPU, else a script."""
    want = ELF_MACHINE.get(platform.machine())
    scripts = []
    for c in candidates:
        m = _elf_machine(c)
        if m is None:
            scripts.append(c)
        elif m == want:
            return c
    return scripts[0] if scripts else None


def install(path):
    """Install the driver files of one package. Returns {"models": [(name, nickname)], "warnings": [...]}."""
    warnings, models = [], []
    with tempfile.TemporaryDirectory() as work:
        low = path.lower()
        if low.endswith((".ppd", ".ppd.gz")):
            root = tempfile.mkdtemp(dir=work)
            shutil.copy(path, root)
        else:
            _unpack(path, work)
        files = []
        for root, _dirs, names in os.walk(work):
            files += [os.path.join(root, n) for n in names
                      if os.path.isfile(os.path.join(root, n)) and not os.path.islink(os.path.join(root, n))]

        ppds = [f for f in files if f.lower().endswith((".ppd", ".ppd.gz"))]
        if not ppds:
            raise ValueError("No printer driver (PPD file) found in this file. "
                             "Use the printer maker's Linux driver (.deb, .ppd or an archive with one of them).")
        needed = set()
        for ppd in ppds:
            text = _ppd_text(ppd)
            if "*PPD-Adobe" not in text[:2000]:
                continue
            name = _model_name(ppd)
            dest = os.path.join(MODEL_DIR, name)
            if os.path.exists(dest) and not _same(ppd, dest) and _owned_by_package(dest):
                warnings.append(f"{name}: kept the copy from the installed system package")
            else:
                os.makedirs(os.path.dirname(dest), mode=0o755, exist_ok=True)
                shutil.copy(ppd, dest)
                os.chown(dest, 0, 0)
                os.chmod(dest, 0o644)
            nick = re.search(r'^\*NickName:\s*"([^"]*)"', text, re.M)
            models.append((name, nick.group(1) if nick else name))
            for m in re.finditer(r'^\*cupsFilter2?:\s*"([^"]*)"', text, re.M):
                prog = m.group(1).split()[-1] if m.group(1).split() else "-"
                if prog != "-" and "/" not in prog:
                    needed.add(prog)

        for prog in sorted(needed):
            dest = os.path.join(FILTER_DIR, prog)
            chosen = _pick_filter([f for f in files if os.path.basename(f) == prog])
            if chosen is None:
                if not os.path.exists(dest):
                    warnings.append(f"filter program '{prog}' is missing (not in the package, not on the server)")
                continue
            if os.path.exists(dest):
                if _same(chosen, dest):
                    continue
                if _owned_by_package(dest):
                    warnings.append(f"filter {prog}: kept the copy from the installed system package")
                    continue
            shutil.copy(chosen, dest)
            os.chown(dest, 0, 0)
            os.chmod(dest, 0o755)
            ldd = subprocess.run(["ldd", dest], capture_output=True, text=True)
            missing = re.findall(r"^\s*(\S+) => not found", ldd.stdout, re.M)
            if missing:
                warnings.append(f"filter {prog} needs libraries that are not installed: {', '.join(missing)}")
    if not models:
        raise ValueError("The PPD files in this file are not valid.")
    return {"models": models, "warnings": warnings}


def store_and_install(src, filename):
    """Keep the uploaded package in STORE (for reinstalls), then install it."""
    os.makedirs(STORE, mode=0o755, exist_ok=True)
    dest = os.path.join(STORE, filename)
    shutil.copy(src, dest)
    os.chmod(dest, 0o644)
    try:
        return install(dest)
    except Exception:
        os.remove(dest)          # a package that does not install must not break install.sh
        raise


def reinstall_all():
    if not os.path.isdir(STORE):
        return 0
    fails = 0
    for f in sorted(os.listdir(STORE)):
        try:
            r = install(os.path.join(STORE, f))
            print(f"  OK    {f}: {len(r['models'])} driver(s)" + "".join(f"\n        {w}" for w in r["warnings"]))
        except Exception as e:
            print(f"  FAIL  {f}: {e}")
            fails += 1
    return fails


if __name__ == "__main__":
    if sys.argv[1:] != ["--reinstall"]:
        sys.exit(__doc__)
    sys.exit(1 if reinstall_all() else 0)
