# Setup guide — server from git clone + one Windows laptop (test)

Step-by-step test of a new install: the server (Ubuntu 24.04) and one Windows laptop on the same network.
Replace **SERVER-IP** with your server's IP (e.g. 192.168.1.10) and `192.168.1.0/24` with your office network.
Full reference: [README](../../README.md). বাংলা: [SETUP-GUIDE-BN.md](SETUP-GUIDE-BN.md)
If a step fails: note the exact error text (or take a photo) — see "Useful commands" at the end.

---

## Part 1 — Server (Ubuntu 24.04, IP SERVER-IP)

### 1.1 Log in and check the basics
From your PC (PowerShell or Terminal):
```bash
ssh youradmin@SERVER-IP
```
On the server:
```bash
ip -4 addr            # must show SERVER-IP — note the "/24" (or other number) after it
hostname              # should be printsrv
```
If the hostname is not `printsrv`:
```bash
sudo hostnamectl set-hostname printsrv
```
Make sure the router keeps SERVER-IP for this server (DHCP reservation), or that the IP is
set as static in Ubuntu.

### 1.2 Get the project from GitHub
```bash
sudo apt update && sudo apt install -y git
sudo git clone https://github.com/mimnets/open-source-print-server.git /opt/printsrv
ls -l /opt/printsrv/server/install.sh     # must start with -rwxr-xr-x  (x = executable)
```
If it shows `-rw-r--r--` (no x): the repo copy is old — the scripts must be executable in git. Fix it there, then
`sudo git -C /opt/printsrv pull`.

### 1.3 First installer run (only creates the config files)
```bash
sudo /opt/printsrv/server/install.sh
```

### 1.4 Edit the config
```bash
sudo nano /opt/printsrv/config/server.conf
```
Set:
```
ORG_NAME="Test Office"
SERVER_NAME="printsrv"
SERVER_IP="SERVER-IP"
LAN_CIDR="192.168.1.0/24"     # if ip addr showed /24. Different number? use your network, e.g. 192.168.0.0/16 for /16.
TIMEZONE="Asia/Dhaka"
SCAN_SUBDIRS="Ricoh"           # one word per copier, separated by spaces
ENABLE_SMB1="no"
```
Save: `Ctrl+O`, Enter, `Ctrl+X`.

### 1.5 Second installer run (installs everything)
```bash
sudo /opt/printsrv/server/install.sh
```
It asks "Turn the firewall ON now?" — answer `y` (SSH from 192.168.1.x stays allowed).
At the end, all services must show `active`.

### 1.6 Accounts
```bash
sudo /opt/vcl-printdash/set-password.sh admin              # dashboard login
sudo /opt/printsrv/server/add-user.sh --printadmin yourname    # you (driver upload)
sudo /opt/printsrv/server/add-user.sh scanner              # copier scan account
```

### 1.7 Dashboard
In a browser: **https://SERVER-IP:8631** → "Advanced" → "Continue" (self-signed
certificate) → log in as `admin`.
- **Printers → + Add printer**: add one test printer (start with "Windows built-in (IPP Class
  Driver)" — no driver upload needed). No driver for the printer, or Macs print nothing:
  Printers → **Edit** — see [printer-drivers.md](../../docs/printer-drivers.md).
- **Users**: add the laptop user. Username = the laptop's Windows username, password = the
  laptop's Windows password.

---

## Part 2 — New Windows laptop (client)

### 2.1 Can the laptop reach the server?
In PowerShell on the laptop:
```powershell
ping SERVER-IP
ping printsrv
```
- Both work → good.
- Only the IP works → name lookup problem. Quick workaround:
  add `SERVER-IP  printsrv` to `C:\Windows\System32\drivers\etc\hosts` as admin).

### 2.2 Install the printers
1. Open **https://printsrv:8631/pc-setup** (or https://SERVER-IP:8631/pc-setup).
2. Download the **Windows setup (ZIP)**, right-click → **Extract All**.
3. Double-click `printsrv-setup.exe` → **Yes** (administrator). The window checks the server, the
   printer list and the drivers.
4. If it shows login boxes, type the person's **printsrv user** from dashboard → Users. This is
   NOT the dashboard `admin`.
   - No account yet: tick **Create this printsrv user**, type the new username and password, and
     the dashboard login (`admin` + its password).
5. Click **Set up printers** and wait for **SUCCESS**. The window says what to do next.

**A printer needs its vendor driver** (e.g. Toshiba)? Do this once, before step 5, on the IT
person's PC: same program, tab **Printer drivers (admin)**:
1. Dashboard login.
2. Choose the printer.
3. Choose the driver: installed on this PC, or **Install from .inf …** with the vendor's driver folder.
4. Print-admin login (`sudo /opt/printsrv/server/add-user.sh --printadmin <name>`).
5. Click **Upload and link**.

Other PCs: the same ZIP (e.g. on a USB stick), steps 3–5. The installer gets the current printer
list from the server.
Without the .exe: right-click `setup-printers.bat` → **Run as administrator** (text window).

**Mac:**
1. In Safari open **https://printsrv.local:8631/pc-setup** (a Mac needs the `.local` name;
   or https://SERVER-IP:8631/pc-setup). Safari warns about the certificate → **Show Details** →
   **visit this website**.
2. Under **Mac**, click **Copy**.
3. Open **Terminal**, paste (⌘V), press Enter and type the Mac password → **SUCCESS**.
4. Print a test page to each printer from **System Settings → Printers & Scanners**.

### 2.3 Check
- Run `check-printers.bat` (no admin) → should say **ALL OK**.
- Print a test page from Notepad.
- On the dashboard: **Jobs** shows the job, **Usage** counts the pages.
- Open `S:` in File Explorer (scan folder).
- Start menu → **printsrv** → **Printing problem - send report to IT**: the report appears on the
  dashboard under **PC reports** ([docs/print-reports.md](../../docs/print-reports.md)).
- Desktop icon **Scan (printsrv)**: scan from the PC, if the copier can ([docs/scanning.md](../../docs/scanning.md)).

### 2.4 If a printer is not added: add it by hand
The setup adds each printer automatically and tries the next way if Windows refuses.
If a printer still fails, do it by hand on that laptop (PowerShell **as administrator**).
Use the printer's name from the dashboard (Printers), e.g. `EPSON-L805`.

**A — Windows' own IPP driver (new way, try first):**
```
Add-Printer -Name "EPSON-L805 (printsrv)" -IppURL "http://SERVER-IP:631/printers/EPSON-L805"
```
Or: Settings → Bluetooth & devices → Printers & scanners → Add device → Add manually →
"Add a printer using an IP address or hostname" → Device type **IPP Device** →
`http://SERVER-IP:631/printers/EPSON-L805`.

**B — Windows' PostScript driver (older way, if A says "The specified printer already exists"):**
```
Add-PrinterDriver -Name "Microsoft PS Class Driver"
Add-Printer -Name "EPSON-L805 (printsrv)" -DriverName "Microsoft PS Class Driver" -PortName "http://SERVER-IP:631/printers/EPSON-L805"
```
Or: Control Panel → Devices and Printers → Add a printer → "The printer that I want isn't listed" →
"Select a shared printer by name" → `http://SERVER-IP:631/printers/EPSON-L805` → Microsoft → **Microsoft PS Class Driver**.

**C — vendor driver from the server** (only printers set to "driver from the server"):
Add a printer → "Select a shared printer by name" → `\\printsrv\TOSHIBA-STUDIO2329A`.

All three print through the server (pages are counted). Print a test page afterwards.
If Windows says the name is taken, remove the old copy first (Printers & scanners → printer → Remove).
The dashboard page **PC setup → "Add a printer by hand"** shows the same with your printer names.

---

## Part 3 — Updating to a newer version

After changes are pushed to GitHub, on the server:
```bash
sudo /opt/printsrv/server/update.sh
```
On the PCs (only if the Windows files changed): download the ZIP again and run
`printsrv-setup.exe` again. Running it again is safe.

## Useful commands when something fails
```bash
sudo systemctl status vcl-printdash cups smbd --no-pager
journalctl -u vcl-printdash -n 50 --no-pager
sudo tail -n 50 /var/log/cups/error_log
sudo ufw status
```
