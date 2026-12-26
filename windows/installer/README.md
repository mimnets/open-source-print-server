# printsrv-setup.exe

A small Windows program (Rust, about 700 KB) for the printsrv print server. It is included in the
dashboard's Windows setup ZIP (PC setup page) together with `site.ini`, which holds the server's
name and IP and the fingerprint of the dashboard's HTTPS certificate.

## Logins it uses

| Login | What for | Where it comes from |
|---|---|---|
| Windows administrator | changing printers and policies on this PC | the "Yes" in the Windows prompt at start |
| printsrv user | printing from this PC | dashboard > Users; asked only if the Windows login does not work on the server, then saved in Windows |
| dashboard login (e.g. `admin`) | "Printer drivers" tab: register a driver and link it to a printer | `set-password.sh` / install |
| print-admin | "Printer drivers" tab: upload driver files to `\\server\print$` | `add-user.sh --printadmin <name>` (badge **print admin** on Users) |

## Tab "Set up this PC" (every PC)

1. **Checks.**
   - Finds the server (by name, then by IP, port 445).
   - Gets the current printer list from the dashboard (`/api/pc-setup`). Without the server it
     falls back to `printers.csv`.
   - Checks that each printer's Windows driver is on the server, and tests the login.
2. **Login.** If the login does not work, it shows username and password boxes. It tests the login
   and saves it in Windows Credential Manager.
3. **Setup.** The same steps as `setup-printers.ps1`:
   - optionally removes the old printsrv setup first (ticked automatically after an unfinished run)
   - sets the print spooler to start with Windows (and to restart itself if it stops)
   - sets the Point and Print policy
   - removes printers that changed on the server
   - adds the printers for all users, and the IPP printers with Windows' own driver
   - sets the default printer and the scan drive
   - installs `printsrv-agent.ps1` (built into the exe) in `C:\ProgramData\VCL-Printers\agent`:
     hourly self-repair of the print settings, print problem reports to the dashboard, new-scan
     notices, Start menu / desktop shortcuts ([docs/print-reports.md](../../docs/print-reports.md))
   - removes old printers that print straight to the same copier, past the server. They are
     found by IP address, driver or model number, and each one is removed only after its printsrv
     printer works. A box in the window lets you keep them.
4. **Vendor drivers on this PC.** For each "driver from the server" printer: does it use its
   vendor driver, or only Windows' basic driver (`NAME (printsrv)`), or is it missing.
5. **What to do now.** It lists the next steps, or for each problem what to do about it.

**Scanner setup / fix** is shown only when this PC already has printsrv printers. It does the login,
the scan drive and `printsrv-agent.ps1`, then checks drive, share and scan page. It does not touch the
printers, drivers or the spooler.

**Check drivers again** (enabled once the checks and the login work): shows the same list and gives
the printers that do not use their vendor driver the driver now, e.g. after the IT person uploaded
it in tab "Printer drivers (admin)". Printers that already work are not touched; a printer that
still fails keeps its basic-driver copy, so it prints anyway.

**Printing preferences...** (bottom of the tab): choose a printsrv printer and click it to open
its classic Printing Preferences window with all of the vendor's tabs (paper, duplex, finishing,
department code ...). It opens as the user signed in at the screen, because preferences belong to
each user. Use it when the Windows 11 Settings page shows only
`SystemSettings.ViewModel.SettingEntry` for a printer (a Settings app problem with some vendor
drivers, e.g. Toshiba; the printer itself works).

If a printer with the driver from the server cannot be added (for example error 10, "The
environment is incorrect"), the setup adds it with Windows' own IPP driver instead, so it still
prints, and says so. The next run tries the server's driver again. To fix it for every PC, upload
the driver again in tab "Printer drivers (admin)", or switch that printer to Windows' own IPP driver.

Windows' own IPP setup (`Add-Printer -IppURL`) refuses some printers with "The specified printer
already exists", even printers the PC never had. The setup then adds the printer the older way:
Windows' built-in "Microsoft PS Class Driver" with an http port to the server's queue
(`http://SERVER-IP:631/printers/NAME`). The server turns the PostScript into the copier's own
language, so it prints the same and the pages are counted.

An interrupted printer delete can leave the print spooler with printsrv printers that no longer
load (for example "NAME (printsrv),1"). Windows then refuses to add them again ("The specified
printer already exists"), and calls to the server time out. The setup notices this and repairs
the spooler: it stops it, removes only those dead printsrv entries and their unused IPP ports,
starts it again and retries. Other broken printers are only reported. The details are in the log.

## Tab "Scan folders"

- **Check scan folders:** drive `S:`, the scan share (can this user open, save and delete files),
  and each copier folder with its number of files and when the last scan arrived. It also shows
  the settings to type into the copier.
- **Connect drive S: now.** Setup does this too. It runs through a short scheduled task as the
  signed-in user, because a drive connected by an administrator program would not show in
  Explorer. An `S:` that is already used for something else is left alone.
- **Open S:** and **Open this folder** open the folders in File Explorer.

`printsrv-setup.exe --scan` opens this tab directly.

## Tab "Printer drivers (admin)" (once per printer)

1. Dashboard login. The tab then shows a status line per printer: vendor driver linked (PCs get
   its printing preferences), Windows' basic driver only, or linked to a driver that is missing on
   the server. For each printer still to do it names the matching driver installed on this PC.
2. Choose the printer (the matching driver is selected for you).
3. Choose the driver: one installed on this PC, or **Install from .inf** (the vendor's driver
   folder; it installs the model with `pnputil` and `Add-PrinterDriver`).
4. Print-admin login: needed to upload a driver the server does not have yet, and for
   **also set A4 as the default paper** (on by default; PCs get A4 when they add the printer).
5. **Upload and link.** It copies the files and manifest to `\\server\print$`, then registers the
   driver (`/api/drivers/register`), links it to the printer (`/api/printers/<name>/windows`)
   and sets A4. After that, every PC gets the driver with "Set up this PC".
   **Use Windows' own IPP driver** switches a printer back to the built-in driver.
   Do this for each printer the status list shows as "basic driver only".
6. **Printing defaults...** opens the vendor's properties of the printer *on the server*, with the
   print-admin login. Tab **Advanced > Printing Defaults...** (not "Printing Preferences", which
   is only your own user): paper, duplex, colour, finishing, department/user code ... Every PC
   that adds the printer afterwards starts with these settings. Needs the vendor driver installed
   on this PC. Users can still change their own preferences; to bring a PC back to the server's
   defaults, run "Set up this PC" with **Reset printing preferences (server defaults)** ticked
   (removes the saved preferences of the printsrv printers for every user logged in on that PC).

`printsrv-setup.exe --admin` opens this tab directly.

Logs: `C:\ProgramData\VCL-Printers\setup-exe-*.log` and `drivers-*.log`.

## Build (Windows)

```powershell
# once: Rust with the GNU toolchain (no Visual Studio needed)
#   https://rustup.rs  ->  rustup-init.exe -y --default-host x86_64-pc-windows-gnu --profile minimal
cargo build --release --manifest-path windows\installer\Cargo.toml
copy windows\installer\target\release\printsrv-setup.exe windows\printsrv-setup.exe
```

Commit `windows/printsrv-setup.exe`. After `sudo /opt/printsrv/server/update.sh`, the dashboard puts
it into the ZIP. The server also needs that update for the `/api/...` calls.

Tests. The program asks for administrator rights; for tests, build without that request:

```powershell
$env:PRINTSRV_AS_INVOKER = "1"; cargo test --manifest-path windows\installer\Cargo.toml --target-dir windows\installer\target\test
```
