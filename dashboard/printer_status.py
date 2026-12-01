"""Live printer health over SNMP (read-only): alerts, panel text, supplies.

Uses the standard Host-Resources and Printer MIBs, which all three printers answer.
"""
import re
import subprocess

COMMUNITY = "public"

OID_ERROR_STATE = "1.3.6.1.2.1.25.3.5.1.2.1"      # hrPrinterDetectedErrorState (bit field)
OID_DEVICE_STATUS = "1.3.6.1.2.1.25.3.2.1.5.1"    # hrDeviceStatus: 2 running, 3 warning, 4 testing, 5 down
OID_PANEL = "1.3.6.1.2.1.43.16.5.1.2.1"           # prtConsoleDisplayBufferText
OID_ALERT_TEXT = "1.3.6.1.2.1.43.18.1.1.8"        # prtAlertDescription
OID_SUPPLY_NAME = "1.3.6.1.2.1.43.11.1.1.6.1"     # prtMarkerSuppliesDescription
OID_SUPPLY_MAX = "1.3.6.1.2.1.43.11.1.1.8.1"      # prtMarkerSuppliesMaxCapacity
OID_SUPPLY_LEVEL = "1.3.6.1.2.1.43.11.1.1.9.1"    # prtMarkerSuppliesLevel (-3 = some left, -2 unknown)

# hrPrinterDetectedErrorState bits (RFC 3805), bit 0 = most significant bit of first byte
ERROR_BITS = [
    ("Paper low", "warn"), ("Paper out", "bad"), ("Toner/ink low", "warn"), ("Toner/ink empty", "bad"),
    ("Door open", "bad"), ("Paper jam", "bad"), ("Offline", "bad"), ("Service requested", "bad"),
    ("Input tray missing", "bad"), ("Output tray missing", "bad"), ("Toner/ink cartridge missing", "bad"),
    ("Output tray nearly full", "warn"), ("Output tray full", "bad"), ("Input tray empty", "bad"),
    ("Maintenance overdue", "warn"),
]
QUIET_TEXT = {"", "ready", "00", "energy saver mode", "sleep mode", "online", "idle"}


def _run(args, timeout=4):
    try:
        return subprocess.run(args, capture_output=True, text=True, timeout=timeout).stdout
    except (OSError, subprocess.TimeoutExpired):
        return ""


def _walk(host, oid):
    """Return {last-index: value-string} for an SNMP subtree."""
    out = _run(["snmpwalk", "-v1", "-c", COMMUNITY, "-On", "-Oq", "-t", "1", "-r", "0", host, oid])
    values = {}
    for line in out.splitlines():
        if " " not in line:
            continue
        name, value = line.split(" ", 1)
        values[name.rsplit(".", 1)[-1]] = value.strip().strip('"').strip()
    return values


def _get(host, oid, hex_output=False):
    args = ["snmpget", "-v1", "-c", COMMUNITY, "-Oqv", "-t", "1", "-r", "0"]
    if hex_output:
        args.append("-Ox")
    return _run(args + [host, oid]).strip().strip('"').strip()


def status(host):
    """Return dict(reachable, alerts=[(text, level)], panel, supplies=[(name, percent|None, note)])."""
    result = {"reachable": False, "alerts": [], "panel": "", "supplies": []}
    if not host:
        return result

    raw = _get(host, OID_ERROR_STATE, hex_output=True)
    if not raw or "No Such" in raw or "Timeout" in raw:
        return result
    result["reachable"] = True
    hexbytes = re.findall(r"[0-9A-Fa-f]{2}", raw)
    bits = "".join(f"{int(b, 16):08b}" for b in hexbytes)
    for i, flag in enumerate(bits[:len(ERROR_BITS)]):
        if flag == "1":
            result["alerts"].append(ERROR_BITS[i])

    seen = {a[0].lower() for a in result["alerts"]}
    for text in _walk(host, OID_ALERT_TEXT).values():
        if text and text.lower() not in QUIET_TEXT and text.lower() not in seen:
            result["alerts"].append((text, "warn"))
            seen.add(text.lower())

    panel = [t for t in _walk(host, OID_PANEL).values() if t and t.strip("0 ").strip()]
    result["panel"] = " / ".join(panel)

    names = _walk(host, OID_SUPPLY_NAME)
    maxes = _walk(host, OID_SUPPLY_MAX)
    levels = _walk(host, OID_SUPPLY_LEVEL)
    for idx, name in sorted(names.items(), key=lambda kv: int(kv[0]) if kv[0].isdigit() else 0):
        try:
            level, cap = int(levels.get(idx, "-2")), int(maxes.get(idx, "-2"))
        except ValueError:
            level, cap = -2, -2
        if level >= 0 and cap > 0:
            result["supplies"].append((name, min(100, round(level * 100 / cap)), ""))
        elif level == -3:
            result["supplies"].append((name, None, "OK (some left)"))
        else:
            result["supplies"].append((name, None, "unknown"))
    return result
