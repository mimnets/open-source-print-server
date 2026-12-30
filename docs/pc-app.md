# The "Printers and scans" window on the PCs

Every Windows PC with the printsrv helper has **Printers and scans (printsrv)** on the desktop and in the
Start menu. The person can do these things there without an administrator:

| Part | What it does |
|---|---|
| Top line | Shows whether the print server is found on this network |
| Your printsrv login | Shows who is signed in; saves another username and password (made on the dashboard, **Users**) |
| Printers | Lists the printers of the server; **Install all missing printers** adds them with their drivers |
| Connect drive S: | Connects `S:` to the scan folder |
| My scans | Opens the person's own scan folder |
| Scan now | Opens the scan page ([scanning.md](scanning.md)) |
| Send report to IT | Sends a print report ([print-reports.md](print-reports.md)) |

While the server is down, it names the backup printer, if there is one ([backup-printer.md](backup-printer.md)).

## Good to know

- PCs that already have the helper get the window with the next update ([pc-updates.md](pc-updates.md)). A new
  PC needs `printsrv-setup.exe` once, as administrator: it sets the Windows policy that lets people add
  printers of this server, and only of this server, by themselves.
- After signing in as another user, sign out of Windows and in again: Windows keeps the old connection until then.
- Printers set to "Windows' own IPP driver" show *ask IT*: they need the setup program.
- If `S:` is already used for something else, the window leaves it alone and says so.
