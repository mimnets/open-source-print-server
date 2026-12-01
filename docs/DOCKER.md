# Docker version for small offices (planned, v2)

Back to the [README](../README.md). Running on a Windows PC instead: [WINDOWS-HOST.md](WINDOWS-HOST.md).

> **Status: planned, not built yet.** Everything below is the design agreed on 2026-12-01. Today
> the project installs on Ubuntu with `install.sh` (see [README (install guide)](../README.md)).
>
> **Decided 2026-12-01:** target hardware = a **small Linux PC** per office → **host mode (section 5)**
> is the main mode. Own-IP mode (section 6, for a NAS) stays optional. Building starts when the test VM
> (Ubuntu + Docker on Proxmox, separate from the live printsrv) is ready.

## 1. Goal

A complete, ready-to-use package for any small office: start one container, then add printers,
drivers and users in the browser. No SSH, no config files, no Linux knowledge needed.

## 2. What an office will do

1. Install Docker on a small **Linux** machine (old PC, mini PC or VM; see section 5).
2. Copy two files into a folder, e.g. `/opt/printsrv`: `docker-compose.yml` and `.env`.
3. In `.env`, set: office name, server name, time zone, office network, first admin password.
4. Start it:
   ```bash
   docker compose up -d
   ```
5. Open `https://<server>:8631` and do the rest in the browser: Settings, printers (+ Add printer),
   Windows drivers (upload tool), users, copier scan folders, PC setup downloads.

Planned `.env` (example):
```ini
ORG_NAME=Dhaka Office
SERVER_NAME=printsrv
TZ=Asia/Dhaka
LAN_CIDR=192.168.1.0/24
ADMIN_PASSWORD=change-me-on-first-login
# only for the "own IP" mode (section 6):
# CONTAINER_IP=192.168.1.20
```

## 3. How it will be built

| Part | Design |
|---|---|
| Container | **one** container with everything: CUPS, Samba, page counting (acct backend), dashboard, root helper. They share spool, printer list and accounts, so splitting them adds problems, not value. A small process supervisor starts them. |
| Data | **one** folder/volume `/data`: settings, printers (`printers.local.yaml`), CUPS config, Samba users + passwords, Windows drivers (`print$`), scans, usage logs, backups. Everything else in the image can be replaced. |
| Settings page (new) | the values of today's `config/server.conf` (office name, scan folders, SMB1, time zone) become a dashboard page, so no file has to be edited. |
| First start | the container creates `/data` from defaults, sets the admin password from `.env`, and shows a short "first steps" checklist on the Setup page. |
| Updates | `docker compose pull && docker compose up -d` — `/data` stays, nothing is lost. |
| Offline delivery | the image can be saved as one file and copied by USB: `docker save -o printsrv.tar printsrv:latest` → on the office machine `docker load -i printsrv.tar`. Or pull from a private registry. |
| Backups | daily backup inside `/data/backups`; copy that folder off the machine (or mount it from a NAS). |

## 4. Limitations — and how to make them work

| Limitation | Why | How to make it work |
|---|---|---|
| **Needs a Linux host** | Docker Desktop on Windows/Mac cannot give a container the network access a print server needs, and Windows itself uses port 445 (file sharing). | Use a small Linux machine or VM: Ubuntu Server 24.04 / Debian 12 + Docker Engine (`curl -fsSL https://get.docker.com \| sh`). An old PC with 2 GB RAM is enough. |
| **The container must own ports 445, 139, 137-138 (Samba), 631 (CUPS), 8631 (dashboard)** | PCs connect to `\\printsrv\...` and `printsrv:631` on the standard ports; they cannot be moved. | **Host mode** (default, section 5): the machine runs nothing else that uses these ports (no Samba/CUPS on the host). Or **own-IP mode** (section 6): the container gets its own LAN address, so ports never clash. |
| **NAS (Synology, QNAP)** | The NAS already uses 445/139 for its own file sharing. | Own-IP mode (macvlan, section 6). The NAS keeps its shares; the print server answers on its own IP. |
| **Windows vendor drivers come from a Windows PC** | Turning a vendor's raw driver files into a working server driver needs Windows (the driver's .inf processing). | As today: install the driver on any Windows PC → `upload-driver.bat` (from the Add printer page) → *Register uploaded drivers*. Or use the **Windows built-in driver (IPP Class Driver)** — nothing to upload. Browser-only driver ZIP upload stays a later item. |
| **Firewall** | Inside Docker the container cannot manage the host firewall. | On the host allow only the office network to the ports above, e.g. `ufw allow from 192.168.1.0/24 to any port 445,139,631,8631 proto tcp` and `ufw allow from 192.168.1.0/24 to any port 137,138 proto udp`. (Docker publishes ports past ufw in bridge mode; host and macvlan mode do not use published ports.) |
| **Fixed IP** | PCs and copiers store the server's address. | DHCP reservation in the router for the host (host mode) or a fixed `CONTAINER_IP` outside the DHCP range (own-IP mode). |
| **Old copiers need SMB1** | Some old copiers (e.g. Ricoh MP 2014D) only speak SMB1. | Settings page switch "Allow SMB1 for old copiers" (today: `ENABLE_SMB1=yes`). |
| **Name `printsrv` on the network** | Windows finds the server by NetBIOS/mDNS broadcast. | Works in host and own-IP mode (both are on the LAN). Bridge mode is not supported for this reason. |
| **Page counting needs SNMP to the printers** | The counter is read from each printer. | Works in host and own-IP mode; enable SNMP (v1, community `public`, read-only) on the printers. |
| **Testing** | Must not clash with the live printsrv. | Build and test on a separate VM (e.g. a new Ubuntu VM on the Proxmox host), never on the live server. |

## 5. Host mode (simplest — a machine just for printing)

`docker-compose.yml` (planned):
```yaml
services:
  printsrv:
    image: printsrv:latest
    network_mode: host          # uses the machine's IP and the standard ports
    env_file: .env
    volumes:
      - ./data:/data
    restart: unless-stopped
```
The host must not run Samba or CUPS itself (`sudo systemctl disable --now smbd nmbd cups` if present).
PCs use the host's name and IP. Set the host's hostname to the `SERVER_NAME` (e.g. `printsrv`).

## 6. Own-IP mode (NAS, or a machine that already shares files)

The container gets its own address on the office network (Docker "macvlan"):
```yaml
services:
  printsrv:
    image: printsrv:latest
    hostname: printsrv
    env_file: .env
    volumes:
      - ./data:/data
    restart: unless-stopped
    networks:
      lan:
        ipv4_address: 192.168.1.20   # = CONTAINER_IP, outside the router's DHCP range

networks:
  lan:
    driver: macvlan
    driver_opts:
      parent: eth0                   # the host's network card (ip link)
    ipam:
      config:
        - subnet: 192.168.1.0/24
          gateway: 192.168.1.1
```
Note: with macvlan the **host itself** cannot reach the container's IP (a Linux rule); every other
device in the office can. That is fine for a print server. To manage it from the host anyway, add a
macvlan "shim" interface on the host (documented when v2 is built).

## 7. Plan and effort

1. Build the image (CUPS + Samba + dashboard + helper, `/data` layout, first-start setup).
2. Settings page in the dashboard (replaces `server.conf` editing).
3. Host mode and own-IP mode, tested on a separate VM; NAS test if available.
4. Image delivery (`docker save` file and/or private registry), update and backup instructions.

About 2–3 sessions plus testing. The current VCL printsrv stays as it is (no change needed).

**বাংলায়:** Docker সংস্করণ এখনো তৈরি হয়নি (পরিকল্পনা)। তৈরি হলে ছোট অফিসে একটা Linux মেশিনে
Docker বসিয়ে `docker compose up -d` চালালেই হবে; বাকি সব (প্রিন্টার, ড্রাইভার, ইউজার, স্ক্যান
ফোল্ডার) ব্রাউজার থেকে করা যাবে। Windows বা Mac-এর Docker Desktop-এ চলবে না। NAS-এ চালাতে হলে
কন্টেইনারকে আলাদা IP দিতে হবে (macvlan)।

---

Maintained by [www.mimnets.com](https://www.mimnets.com)
