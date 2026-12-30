# Open-Source Print & Scan Server for Small Offices — Install Guide

Free, self-hosted PaperCut alternative built on CUPS and Samba. Project: https://github.com/mimnets/open-source-print-server

One small Linux server replaces a PaperCut-style print server and a "scan PC":

- **Printing** for Windows (vendor drivers or Windows' built-in driver) and Mac.
- **Page counting** per user and per printer (from the printers' own counters), CSV export.
- **Scan to folder**: copiers save scans to `\\printsrv\scan\<copier>`; PCs see it as drive `S:`.
- **Scan from the PC**: click Scan in the browser (or the desktop icon); the server drives the
  copier over the network (eSCL/WSD) and saves a PDF in the person's folder, with a notice on the
  PC — [docs/scanning.md](docs/scanning.md).
- **Print problem reports**: every PC checks itself hourly, repairs the print settings that
  Intune/policies remove, and sends a report to the dashboard (**PC reports**) when printing
  fails — [docs/print-reports.md](docs/print-reports.md).
- **Web dashboard** (`https://printsrv:8631`): live jobs + cancel, printer status/toner, usage,
  users, add printers, rollout checklist, PC setup downloads.

Everything runs on Ubuntu with standard packages (CUPS, Samba, Python/Flask). No license, no cloud.

Short step-by-step guide (server with `git clone` + one Windows PC):
[English](Owner/setup-guide/SETUP-GUIDE-EN.md) · [বাংলা](Owner/setup-guide/SETUP-GUIDE-BN.md)

---

## 1. What you need

| | |
|---|---|
| Server | Ubuntu Server **24.04**, 1 CPU, 1–2 GB RAM, 20 GB disk (a VM is fine: Proxmox, Hyper-V, VMware) |
| Network | a **fixed IP** for the server (DHCP reservation in the router), in the same network as the printers |
| Printers | network printers/copiers (port 9100, IPP or LPD). SNMP on for page counting |
| PCs | Windows 10/11 (Pro or Home), macOS |
| You | an admin account on the server (SSH) and a Windows admin account on the PCs |

Only Windows machines in the office? Run the server in a Linux VM on a Windows PC:
[WINDOWS-HOST.md](docs/WINDOWS-HOST.md). (Docker Desktop on Windows is not suitable.)

## 2. Prepare the server

1. Install Ubuntu Server 24.04 (enable **OpenSSH** during setup).
2. Set the hostname — PCs will use this name, e.g. `printsrv`:
   ```bash
   sudo hostnamectl set-hostname printsrv
   ```
3. In the router, reserve the server's IP for its MAC address (`ip link` shows the MAC).

## 3. Get the project onto the server

Log in to the server (`ssh youradmin@SERVER-IP`) and pick **one** of the two ways.

**A — Directly from GitHub (recommended, easy to update later):**
```bash
sudo apt update && sudo apt install -y git
sudo git clone https://github.com/mimnets/open-source-print-server.git /opt/printsrv
```
Clone it **with sudo into `/opt/printsrv`**, not into your home folder: the scripts run as root,
so only root may be able to change them. Use `sudo git ...` for every git command in that folder.

**B — From a `.tar.gz` package** (a server without internet access to GitHub). On your PC:
```bash
scp printsrv-*.tar.gz youradmin@SERVER-IP:/tmp/
ssh youradmin@SERVER-IP
sudo mkdir -p /opt/printsrv
sudo tar -xzf /tmp/printsrv-*.tar.gz -C /opt/printsrv --strip-components=1
sudo chmod -R go-w /opt/printsrv
```

## 4. Configure and install

```bash
sudo /opt/printsrv/server/install.sh
```
The first run only creates the config files and stops. Edit them:

```bash
sudo nano /opt/printsrv/config/server.conf
```
| Setting | Example | Meaning |
|---|---|---|
| `ORG_NAME` | `Dhaka Office` | shown in the dashboard header |
| `SERVER_NAME` | `printsrv` | the hostname from step 2 |
| `SERVER_IP` | `192.168.1.10` | the fixed IP |
| `LAN_CIDR` | `192.168.1.0/24` | office network; only it may reach the server (firewall) |
| `TIMEZONE` | `Asia/Dhaka` | |
| `SCAN_SUBDIRS` | `"Ricoh Toshiba"` | one scan subfolder per copier |
| `ENABLE_SMB1` | `no` | `yes` only if an old copier cannot scan otherwise (see section 8) |

`config/printers.yaml` may stay empty — printers are easiest to add on the dashboard (section 6).
`config/users.csv` is an optional staff list (`username,full_name`).

Then run the installer again:
```bash
sudo /opt/printsrv/server/install.sh
```
It installs and configures CUPS, Samba, the scan share, page counting, the dashboard and the
firewall, and asks before anything risky. It is safe to run again at any time.

## 5. First logins

```bash
sudo /opt/vcl-printdash/set-password.sh admin                     # dashboard login
sudo /opt/printsrv/server/add-user.sh --printadmin yourname         # you: may upload Windows drivers
sudo /opt/printsrv/server/add-user.sh scanner                      # account the copiers scan with
```
Open **https://printsrv:8631** (or `https://SERVER-IP:8631`). The browser warns about the
self-signed certificate the first time → Advanced → Continue.

From now on almost everything is done on the dashboard.

## 6. Printers (dashboard → Printers → + Add printer)

1. Give the printer a fixed IP. Type it, or click **Find printers on the network**.
2. Pick the connection (port 9100 is the most reliable) and a Mac/Linux driver
   (*Driverless* for modern printers; search by model; generic PCL/PostScript always offered).
   The page asks the printer which languages it understands (PCL 6, PostScript …) and
   preselects the matching driver.
3. Windows driver:
   - **Windows built-in (IPP Class Driver)** — nothing to upload. Easiest.
   - **Vendor driver** (all features, needed for printers without a Linux driver): easiest with
     `printsrv-setup.exe` → tab **Printer drivers (admin)** (see section 9). It installs the
     driver from the vendor's `.inf` folder if needed, uploads it, registers it and links it to the
     printer. It must be a **Type 3 / "PCL" or "PS"** driver, not "V4". (The older way, the
     **driver upload tool** on the Add printer page and then **Register uploaded drivers**, still works.)
     Details and manual steps: [docs/windows-drivers.md](docs/windows-drivers.md).
   - The **Printers** page shows a yellow banner for printers that give Windows PCs only the basic
     driver, and a red one when a printer is linked to a driver that is missing on the server.
   - **Same settings on every PC** (A4, duplex, colour, department code …): set the printer's
     **Printing Defaults** once on the server — see [docs/printing-defaults.md](docs/printing-defaults.md).
4. **No driver for your printer? Macs print nothing?** Macs print through the Mac/Linux driver on
   the server (Windows PCs use their own). Printers → **Edit** at the printer offers every way:
   - change the **Mac/Linux driver** (search by model, or the generic driver for a language the
     printer understands);
   - **Install a free driver pack** with one click (HP, Brother, Samsung/Xerox, many small GDI
     lasers, inkjets, the makers' PostScript drivers …);
   - **Upload the printer maker's Linux driver** (`.deb`, `.ppd`, or the `.zip`/`.tar.gz`/`.exe`
     it comes in). Only its driver files are installed; the server keeps a copy and installs it
     again on updates or after a restore;
   - no Linux driver at all: **raw** — Windows prints as always, and Macs use the maker's
     **Mac driver** (type its file name pattern on the same page);
   - **default settings** for Mac jobs (tray, paper feed, duplex …).

   Full guide with the order to try and a troubleshooting table (wrong tray, page cut off,
   "did not accept data file", nothing comes out): [docs/printer-drivers.md](docs/printer-drivers.md).
5. **Count pages** uses the printer's SNMP counter. Some printers have a "printer only" counter
   that excludes copies — put its OID in *Counter OID* if you know it.

## 7. Users (dashboard → Users)

One **printing account** per person. This is a different account from the dashboard `admin`
login, which is only for the dashboard website.
- If you use the person's **Windows username and password**, Windows prints without asking.
- Otherwise the Windows installer asks for this login once and saves it.
- You can also create the account **from the installer**: tick *Create this printsrv user* and
  type the dashboard login.

**Print admin** (`sudo /opt/printsrv/server/add-user.sh --printadmin <name>`, badge *print admin*):
an extra account that may upload printer drivers.

## 8. Copiers: scan to folder

On each copier's web page, add an SMB destination:

| Field | Value |
|---|---|
| Server / host | `SERVER-IP` (or `printsrv`) |
| Share / path | `scan` |
| Folder / directory | the copier's subfolder from `SCAN_SUBDIRS`, e.g. `Ricoh` |
| User / password | `scanner` / the password from step 5 |

The dashboard **Setup** page shows the last scan received per folder.
- "Connection failed" on an **old** copier: it may only speak SMB1. Set `ENABLE_SMB1=yes`, run
  install.sh again. (Watch an attempt: `sudo tcpdump -i any -nn host COPIER-IP and port 139`.)
- Some copiers send a subfolder typed into the share box as part of the share name. Put only
  `scan` in the share field and the subfolder in the separate *directory* field.

### Scan to my folder (any copier)

Every print user has their own folder `scan\users\<name>` (drive `S:\users\<name>`). It is made by
install.sh and whenever a user is added on the dashboard. On the copier's web page, add one
address-book entry per person: type SMB/folder, host `SERVER-IP`, share `scan`, folder
`users\<name>`, user `scanner`. The person picks their own name on the copier and presses Start.
On PCs set up with `printsrv-setup.exe`, Windows shows a **New scan** notice; click it to open the file.

### Scan from the PC (copiers with eSCL/AirScan or WSD scan)

The server starts the scan on the copier over the network. PCs and Macs need no scanner driver.

IT, once (dashboard → **Scanners**):
1. **Check all copiers**: shows per copier whether it can scan from the PC. "Not offered": turn on
   *WSD scan* (or *AirPrint / eSCL*) in the copier's web settings and check again.
2. **Add a scanner**: a name (e.g. `Toshiba`) and the copier's IP. The server reads what it can do
   (glass/feeder, colour/gray, dpi).

Staff (desktop icon **Scan (printsrv)**, added by `printsrv-setup.exe`, or `https://SERVER-IP:8631/scan`):
1. Sign in with the printsrv login (the same as for printing). The first time, the browser warns
   about the certificate: **Advanced → Continue**.
2. Put the page on the copier glass, choose colour, quality and paper, click **Scan** (about
   20 seconds per page). Repeat for more pages.
3. Check the preview (remove a bad page if needed), then click **Save as PDF** (all pages in one file)
   or **Save as JPG**. The file is in `S:\users\<name>` and under *Your scans*, with a **Download**
   button; ticked files there can be merged into one PDF. You stay signed in until **Sign out**.

Details, tested copiers and troubleshooting: [docs/scanning.md](docs/scanning.md).

## 9. PCs and Macs

On each PC open **https://printsrv:8631/pc-setup** (no login needed). On a Mac use
**https://printsrv.local:8631/pc-setup**: Macs do not find the plain `printsrv` name.

### Windows: `printsrv-setup.exe`

Download the **Windows setup (ZIP)**, choose **Extract All**, double-click `printsrv-setup.exe`
and click **Yes** (administrator).

**Tab "Set up this PC"** (every PC):
1. The window checks the server, the current printer list and the printer drivers on the server.
2. If it shows login boxes, type the person's printsrv user (section 7). It is **not** the
   dashboard `admin`. No account yet? Tick **Create this printsrv user** and type the dashboard
   login.
3. Click **Set up printers** and wait for **SUCCESS**. It adds all printers for every user of the
   PC, sets the default printer and connects `S:` to the scan folder straight away (no signing out). The window then says what to do
   next (test page; sign out and in again for `S:`).
4. At the end it lists **Vendor drivers on this PC**: for each printer, whether it uses its vendor
   driver (the vendor's printing preferences) or still Windows' basic driver.
5. **Check drivers again** (after the IT person uploaded a driver, or when a printer fell back to
   the basic driver): only the printers without their vendor driver get it now; the others are
   not touched.
6. **Scanner setup / fix** appears only when this PC already has printers from this server. It sets
   up scanning alone (`S:`, the desktop **Scan (printsrv)** icon, the **New scan** notice) and says
   what is wrong if something does not work; the printers are not touched. On a new PC,
   **Set up printers** does printers and scanning together. More: [docs/scanning.md](docs/scanning.md).

**Tab "Scan folders"** (any PC):
- **Check scan folders** shows whether `S:` is connected, and for each copier folder the number of
  files and when the last scan arrived. It also shows what to type into the copier (host, share
  `scan`, folder, user).
- **Connect drive S: now** connects `S:` (setup does this too).
- **Open S:** and **Open this folder** open the folders in File Explorer.

**Tab "Printer drivers (admin)"** (the IT person, once per printer that needs its vendor driver):
1. Dashboard login. A status line per printer shows which ones still use Windows' basic driver
   (no vendor printing preferences) and which matching driver this PC has.
2. Choose the printer (the matching driver is selected for you).
3. Choose the driver: one installed on this PC, or **Install from .inf …**.
4. Print-admin login. Keep **also set A4 as the default paper** ticked to make A4 the default.
5. **Upload and link.** After that, every PC gets that driver.
6. **Printing defaults…** opens the printer's vendor settings on the server: under
   **Advanced → Printing Defaults** set what every PC should get (duplex, colour, department
   code …). Guide: [docs/printing-defaults.md](docs/printing-defaults.md).

To bring PCs that already have the printers to the server's defaults, run **Set up this PC** with
**Reset printing preferences (server defaults)** ticked.

Good to know:
- **Old printers that print straight to a copier** (past the server, pages not counted) are listed
  and removed after setup, once the same printer works through printsrv. Untick the box to keep them.
- **Running the installer again is always safe.** It never adds a printer twice. If the last run
  did not finish, it cleans up first (box *Remove the old printsrv setup first*).
- **One downloaded ZIP works for all PCs** (e.g. on a USB stick). The installer always gets the
  current printer list from the server. Download a fresh ZIP only after the server's name or IP
  changed (new certificate).
- **Without the .exe:** right-click `setup-printers.bat` → **Run as administrator**: the same
  steps in a text window. `reset-printers.bat` cleans up and sets up fresh. `check-printers.bat`
  (no admin) shows ALL OK or what is missing.

### Print problem reports and self-repair (Windows)

For "I printed, nothing came out, Windows says the job is pending, but the server queue is empty".
`printsrv-setup.exe` (and `setup-printers.bat`) installs a helper on every PC
(`C:\ProgramData\VCL-Printers\agent`, tasks in Task Scheduler → `\printsrv\`):

| What | When | Does |
|---|---|---|
| self-repair (SYSTEM) | at startup, every hour, after a print error | puts back the print settings printsrv needs (e.g. `RpcUseNamedPipeProtocol`, Point and Print) when a policy such as Intune removed them; starts the spooler |
| automatic report (signed-in person) | after sign-in, every hour, after a print error | sends a report to the dashboard **only when it finds a problem**, at most once an hour |
| Start menu → **printsrv** → **Printing problem - send report to IT** | when the person clicks it | checks the PC, shows what it found, sends the report (a copy stays in `%LOCALAPPDATA%\printsrv-agent`) |

IT reads them on the dashboard → **PC reports**:
1. One line per report: PC, Windows user (with the Entra ID sign-in name), Entra ID/domain/local,
   Intune yes/no, the problems found (red) or what was repaired (green).
2. Click a report: the whole check from the PC (saved login, stuck jobs, print settings, name
   lookup, Windows print/SMB errors), what the problems mean, and the server's side: jobs from
   that PC, failed logins in Samba's log, jobs stuck in Samba.
3. Fix it with the table in [docs/print-reports.md](docs/print-reports.md). The most common:
   - *print settings changed or removed*: an Intune printer policy. The hourly repair puts them
     back. To stop it for good, set the same values in Intune (listed in the guide).
   - *cannot log in*: Entra ID / Microsoft-account users have no saved printsrv login. They
     double-click `save-login.bat` (not as administrator), or run setup signed in as themselves.

### Backup printer while the server is down (Windows)

For power cuts: PCs then show **NAME (backup)**, which prints straight to the copier. It disappears
when the server is back, and its pages are added to **Usage**.
1. Give the copier a fixed IP address.
2. Dashboard → **Printers → Edit** → *Backup printer on Windows PCs* → **Turn on**.
3. Run the current `printsrv-setup.exe` once on each PC that was set up earlier.

Details and limits: [docs/backup-printer.md](docs/backup-printer.md).

### The "Printers and scans" window (Windows)

On the desktop of every PC with the helper: people sign in, install missing printers, connect `S:`, open
their scans and start a scan by themselves, without an administrator. Guide: [docs/pc-app.md](docs/pc-app.md).

### Updates for the PCs (Windows)

The helper on the PCs updates itself from the server. After `update.sh`, dashboard → **PC updates**:
the test PCs get the new version first; then click **Release to all PCs**. A PC where the new version
does not start goes back by itself. The page shows who printed last from each PC, or a name you give it, and
**Users** shows the PC and IP address each person printed from last. PCs set up before this feature need the current
`printsrv-setup.exe` once more. Guide: [docs/pc-updates.md](docs/pc-updates.md).

### Mac

On the Mac, open **https://printsrv.local:8631/pc-setup** in Safari (or `https://SERVER-IP:8631/pc-setup`),
click **Copy** under Mac, paste it into **Terminal** and type the Mac password. The command is:
```bash
sudo bash -c "$(curl -fsSk https://printsrv.local:8631/download/setup-mac.sh)"
```
(Or download the script and run `sudo bash ~/Downloads/setup-mac.sh`.) No printsrv login and no
printer drivers are needed on the Mac: the server converts the pages. A printer set to "raw" on
the server needs the maker's Mac driver on the Mac first; the script says so.

## 10. Rollout checklist

Dashboard → **Setup** shows the steps and ticks some automatically. Keep the old print system
running for about a week as a fallback, then switch it off.

## 11. Updating to a newer version

Installed with git (3A):
```bash
sudo /opt/printsrv/server/update.sh
```
(It does `git pull` and runs install.sh. Older installs without update.sh: run
`sudo git -C /opt/printsrv pull` once first.)
It waits until running prints are finished, because the print system restarts. If a printer is stuck it
asks after 10 minutes.
Installed from a package (3B): copy the new `.tar.gz` like in step 3B and extract it over the old
folder, then run `sudo /opt/printsrv/server/install.sh` again.

Either way your `config/` files are kept (they are not in git or in the package), and printers
and users added on the dashboard are kept too. If `git pull` refuses because of "local changes",
someone edited a project file on the server: `sudo git -C /opt/printsrv status` shows which one.

## 12. Backup

A daily backup is made automatically to `/var/backups/vcl-printsrv` (CUPS queues, Samba users,
drivers, dashboard config, usage logs). Copy it off the server regularly. Restore:
`sudo /opt/printsrv/server/restore.sh <file>`.

## 13. Troubleshooting

| Problem | Fix |
|---|---|
| A PC shows the job as "pending" but the server queue is empty (no print-out) | the job never left the PC. Dashboard → **PC reports** shows that PC's report (sent automatically, or Start menu → printsrv → *Printing problem - send report to IT*): saved login, settings removed by Intune, name lookup, stuck jobs, Samba's failed logins — causes and fixes: [docs/print-reports.md](docs/print-reports.md) |
| Installer: "wrong username or password" | It needs the person's **printsrv user** (dashboard → Users), not the dashboard `admin`. No account yet: tick *Create this printsrv user*. |
| Installer: "certificate does not match" | The server got a new name/IP (new certificate): download a fresh ZIP from the PC setup page |
| Installer or setup looks stuck | Close it and start it again: it cleans up the unfinished run first |
| Windows asks for a password | Run `printsrv-setup.exe` again as that person (it saves the login), or set the user's password on the dashboard (Users) to their Windows password |
| `0x0000011b` / "cannot connect to the printer" | run `printsrv-setup.exe` (or `setup-printers.bat`) again: it sets the needed Windows policy keys |
| `0x000006d1` when adding a printer | setup sets `ForceCSREMFDespooling=0`; restart the PC's print spooler |
| `0x00000bcb` / Windows asks for a driver | the vendor driver is not attached: add the printer again with a registered driver, or use the built-in (IPP) driver |
| Printer refuses the vendor driver (`0x4EC`) | use "Windows built-in driver (IPP Class Driver)" for that printer |
| Installer: "The specified printer already exists" for an IPP printer | Windows' IPP setup refuses some printers; the setup then uses Windows' PostScript driver (`Microsoft PS Class Driver` + port `http://SERVER-IP:631/printers/NAME`) by itself. By hand: dashboard → PC setup → "Add a printer by hand" |
| Installer: a "driver from the server" printer fails (error 10 or 87) | the setup adds it with Windows' own driver instead (it prints and is counted); upload the vendor driver again (tab *Printer drivers (admin)*) to try again |
| Add a printer by hand | dashboard → **PC setup → "Add a printer by hand"**, PowerShell as administrator: A) `Add-Printer -Name "NAME (printsrv)" -IppURL "http://SERVER-IP:631/printers/NAME"`; B) `Add-PrinterDriver -Name "Microsoft PS Class Driver"`, then `Add-Printer -Name "NAME (printsrv)" -DriverName "Microsoft PS Class Driver" -PortName "http://SERVER-IP:631/printers/NAME"`; C) Add a printer → shared printer by name `\\printsrv\NAME` (vendor driver) |
| All printers (even "Microsoft Print to PDF") show **Not connected** after a restart | the Windows print spooler is set to start manually: run `printsrv-setup.exe` again (it sets it to Automatic), or services.msc → Print Spooler → Startup type **Automatic** → Start |
| Notepad's print window says the printer "doesn't support print preview" | a limit of Notepad's (Windows 11's new) print dialog with vendor drivers, not of the setup; printing works. Other apps (PDF reader, Excel, Word, browsers) show their preview for the same printers |
| Settings → Printers & scanners shows `SystemSettings.ViewModel.SettingEntry` instead of the printer's settings | a display problem of the Windows Settings app with some older vendor drivers (e.g. Toshiba); the driver works. Open its settings with `printsrv-setup.exe` → **Printing preferences...** (bottom of "Set up this PC"), from the program's **Print → Printer Properties**, or `control printers` → right-click → **Printing preferences** |
| Mac: nothing comes out, "did not accept data file", wrong tray, page cut off | the Mac/Linux driver on the server does not fit the printer: Printers → **Edit** — [docs/printer-drivers.md](docs/printer-drivers.md) (troubleshooting table at the end) |
| Mac can't open `https://printsrv:8631` | Macs need the `.local` name: `https://printsrv.local:8631` (or the server's IP) |
| Printing preferences differ between PCs / no vendor tabs | the printer still uses Windows' basic driver (upload its vendor driver), or users changed their own preferences: set the server's **Printing Defaults** and run *Set up this PC* with **Reset printing preferences** — [docs/printing-defaults.md](docs/printing-defaults.md) |
| Blank pages | paper size: the default is A4 on the server — check the printer's trays |
| A queue shows "stopped" | fix the printer (paper, jam), then `sudo cupsenable QUEUE` |
| Dashboard keeps asking to log in | clear the browser's cookies for the server |

Logs: PC problems dashboard → **PC reports**, dashboard `journalctl -u vcl-printdash`, printing `/var/log/cups/error_log`,
Samba `/var/log/samba/`, user/printer changes `journalctl -o cat | grep useradm:`.

---

## বাংলা সারাংশ

এই সার্ভার অফিসের প্রিন্ট সার্ভার আর স্ক্যান PC-র কাজ করে। Ubuntu 24.04-এ প্রজেক্টটা নামান:
`sudo apt install -y git` তারপর
`sudo git clone https://github.com/mimnets/open-source-print-server.git /opt/printsrv`, এরপর
`sudo /opt/printsrv/server/install.sh` চালান — প্রথমবার শুধু config ফাইল
বানায়; `config/server.conf`-এ সার্ভারের নাম, IP, অফিসের নেটওয়ার্ক লিখে আবার চালান। এরপর
ড্যাশবোর্ড `https://printsrv:8631` থেকে প্রিন্টার যোগ করুন (Printers → + Add printer), কর্মীদের
অ্যাকাউন্ট বানান (Users), আর প্রতিটা PC-তে `https://printsrv:8631/pc-setup` থেকে ZIP ডাউনলোড করে
Extract All করুন, তারপর `printsrv-setup.exe`-এ ডাবল-ক্লিক → **Yes** → **Set up printers**।
লগইন চাইলে ব্যক্তির printsrv user দিন (ড্যাশবোর্ডের `admin` না); অ্যাকাউন্ট না থাকলে
*Create this printsrv user* টিক দিয়ে ড্যাশবোর্ড লগইন দিন — ইনস্টলার নিজেই বানিয়ে নেবে।
কোনো প্রিন্টারের vendor driver লাগলে: একই প্রোগ্রামের **Printer drivers (admin)** ট্যাব।
একটা ZIP দিয়েই সব PC সেটআপ করা যায়। Mac-এ: Safari-তে `https://printsrv.local:8631/pc-setup` →
**Copy** → Terminal-এ paste করে Enter।
প্রিন্টারের ড্রাইভার না থাকলে বা Mac থেকে প্রিন্ট না হলে: Printers → **Edit** (ফ্রি driver pack, নির্মাতার
Linux driver আপলোড, ডিফল্ট সেটিং) — বিস্তারিত: [docs/printer-drivers.md](docs/printer-drivers.md)।
প্রিন্ট দিলে কিছু বের হয় না, PC-তে জব "pending" দেখায় কিন্তু সার্ভারের queue খালি: ড্যাশবোর্ড →
**PC reports**-এ সেই PC-র রিপোর্ট দেখুন (PC নিজেই পাঠায়, অথবা Start menu → printsrv →
*Printing problem - send report to IT*) — [docs/print-reports.md](docs/print-reports.md)।
PC থেকে স্ক্যান: ড্যাশবোর্ড → **Scanners**-এ কপিয়ার যোগ করুন; কর্মীরা ডেস্কটপের **Scan (printsrv)**
আইকনে printsrv লগইন দিয়ে **Scan** → **Save as PDF** / **Save as JPG**; ফাইল যায় `S:\users\<নাম>`-এ —
[docs/scanning.md](docs/scanning.md)।
পরে সার্ভার আপডেট করতে: `sudo /opt/printsrv/server/update.sh` (একটাই কমান্ড)।

---

Maintained by [www.mimnets.com](https://www.mimnets.com)
