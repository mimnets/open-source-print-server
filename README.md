# Open-Source Print & Scan Server for Small Offices — Install Guide

Free, self-hosted PaperCut alternative built on CUPS and Samba. Project: https://github.com/mimnets/open-source-print-server

One small Linux server replaces a PaperCut-style print server and a "scan PC":

- **Printing** for Windows (vendor drivers or Windows' built-in driver) and Mac.
- **Page counting** per user and per printer (from the printers' own counters), CSV export.
- **Scan to folder**: copiers save scans to `\\printsrv\scan\<copier>`; PCs see it as drive `S:`.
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
3. Windows driver:
   - **Windows built-in (IPP Class Driver)** — nothing to upload. Easiest.
   - **Vendor driver** (all features, needed for printers without a Linux driver): install the
     driver on any Windows PC (a **Type 3 / "PCL" or "PS"** driver, not "V4"), run the **driver
     upload tool** linked on the page, then click **Register uploaded drivers**.
4. **Count pages** uses the printer's SNMP counter. Some printers have a "printer only" counter
   that excludes copies — put its OID in *Counter OID* if you know it.

## 7. Users (dashboard → Users)

One account per person. Use the person's **Windows username and password** — then Windows prints
without asking. People who sign in with a Microsoft/Entra account or a PIN: give them any
password; they run `save-login.bat` once (it is in the Windows setup ZIP).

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

## 9. PCs and Macs

On each PC open **https://printsrv:8631/pc-setup** (no login needed):
- **Windows:** download the ZIP, extract it, right-click `setup-printers.bat` → **Run as
  administrator**. It adds all printers, sets the default printer and maps `S:` to the scan
  folder. Check any PC later with `check-printers.bat` (no admin) — it shows ALL OK or what is
  missing and can fix it. Running setup again never adds a printer twice.
- **Mac:** download the Mac script, then in Terminal: `sudo bash ~/Downloads/setup-mac.sh`.

New printer added later? PCs pick it up the next time they run `check-printers.bat` or the setup
(from a freshly downloaded ZIP).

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
| Windows asks for a password | Set the user's password on the dashboard (Users) to their Windows password, or run `save-login.bat` as that user |
| `0x0000011b` / "cannot connect to the printer" | run `setup-printers.bat` again (it sets the needed Windows policy keys) |
| `0x000006d1` when adding a printer | setup sets `ForceCSREMFDespooling=0`; restart the PC's print spooler |
| `0x00000bcb` / Windows asks for a driver | the vendor driver is not attached: add the printer again with a registered driver, or use the built-in (IPP) driver |
| Printer refuses the vendor driver (`0x4EC`) | use "Windows built-in driver (IPP Class Driver)" for that printer |
| Blank pages | paper size: the default is A4 on the server — check the printer's trays |
| A queue shows "stopped" | fix the printer (paper, jam), then `sudo cupsenable QUEUE` |
| Dashboard keeps asking to log in | clear the browser's cookies for the server |

Logs: dashboard `journalctl -u vcl-printdash`, printing `/var/log/cups/error_log`,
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
`setup-printers.bat` "Run as administrator" দিয়ে চালান। পরে আপডেট করতে:
`sudo /opt/printsrv/server/update.sh` (একটাই কমান্ড)।

---

Maintained by [www.mimnets.com](https://www.mimnets.com)
