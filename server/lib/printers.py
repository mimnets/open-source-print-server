#!/usr/bin/env python3
"""Read config/printers.yaml and print one line per printer.

Fields are separated by the ASCII unit separator (0x1F), not tabs: bash `read`
merges consecutive tabs, which would shift columns when a field is empty.
Read it with:  while IFS=$'\\x1f' read -r ...

Columns: name, uri, drivers (joined by |), description, location, default(0/1),
         accounting(0/1), windows_driver, counter_oid, options ("k=v k=v")
"""
import sys
import yaml

SEP = "\x1f"


LOCAL = "/etc/vcl-printsrv/printers.local.yaml"   # printers added on the dashboard


def load_all(path, local=LOCAL):
    """Printers of config/printers.yaml, then the dashboard ones (same name: the repo wins)."""
    with open(path, encoding="utf-8") as f:
        printers = list((yaml.safe_load(f) or {}).get("printers") or [])
    names = {str(p["name"]) for p in printers}
    try:
        with open(local, encoding="utf-8") as f:
            for p in (yaml.safe_load(f) or {}).get("printers") or []:
                if p.get("override"):
                    # Windows settings for a printer of config/printers.yaml, set on the dashboard
                    # or by printsrv-setup.exe (driver upload + link)
                    for q in printers:
                        if str(q["name"]) == str(p.get("name")):
                            for k in ("windows_mode", "windows_driver", "pc_backup"):
                                if k in p:
                                    q[k] = p[k]
                    continue
                if str(p.get("name")) not in names:
                    p["dashboard"] = True
                    printers.append(p)
    except FileNotFoundError:
        pass
    return printers


def main(path):
    for p in load_all(path):
        drivers = p.get("drivers") or ["raw"]
        if isinstance(drivers, str):
            drivers = [drivers]
        row = [
            str(p["name"]),
            str(p["uri"]),
            "|".join(str(d) for d in drivers),
            str(p.get("description", p["name"])),
            str(p.get("location", "") or ""),
            "1" if p.get("default") else "0",
            "1" if p.get("accounting", True) else "0",
            str(p.get("windows_driver", "") or ""),
            str(p.get("counter_oid", "") or ""),
            " ".join(f"{k}={v}" for k, v in (p.get("options") or {}).items()),
        ]
        for value in row:
            if SEP in value or "\n" in value:
                sys.exit(f"printers.yaml: control characters not allowed in {p['name']}")
        print(SEP.join(row))


if __name__ == "__main__":
    main(sys.argv[1])
