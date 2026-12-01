# Running the print server on a Windows PC

Back to the [README](../README.md) · Install guide: [README (install guide)](../README.md) · Docker plan: [DOCKER.md](DOCKER.md)

For offices that only have Windows machines. The print server runs in a small **Linux virtual
machine (VM) inside Windows**, with its **own IP address** on the office network — exactly like
printsrv runs on Proxmox at VCL. Nothing in the project changes.

## Why not Docker Desktop on Windows?

| Need | Problem with Docker Desktop for Windows |
|---|---|
| Ports 445/139 for `\\printsrv\...` | Windows' own file sharing uses them; freeing them means switching off file sharing on that PC, and updates can switch it back on. |
| Finding `printsrv` by name | Containers sit behind NAT in a hidden VM; office broadcasts (NetBIOS/mDNS) do not reach them. |
| Copiers and Windows printer connections | Only forwarded ports, no real presence on the LAN — SMB1 scans and Point and Print break in unexpected ways. |
| Running 24/7 | Docker Desktop stops when the user signs out; updates reset network settings. |

A VM avoids all of this: Windows keeps its file sharing, the VM has its own IP and name.

## What the Windows PC needs

- Windows 10/11, 64-bit, virtualization enabled in the BIOS/UEFI (usually on; Task Manager →
  Performance → CPU shows "Virtualization: Enabled").
- **2 GB RAM to spare** (4 GB total minimum, 8 GB better) and **25 GB disk**.
- A **wired** network connection (Wi-Fi works with Hyper-V but is less reliable; VirtualBox
  bridging over Wi-Fi often fails for copiers).
- It must stay **on**: no sleep, no hibernation (see "Windows PC settings" below).
- The Ubuntu Server 24.04 ISO: https://ubuntu.com/download/server

Choose **A** on Windows Pro/Enterprise/Education, **B** on Windows Home.

---

## A. Hyper-V (Windows Pro / Enterprise / Education — built in, free)

### A1. Turn on Hyper-V
1. Start → type **Turn Windows features on or off** → open it.
2. Tick **Hyper-V** (both sub-items) → OK → **Restart**.

(Or in PowerShell as administrator: `Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V -All`)

### A2. Connect Hyper-V to the office network
1. Start → **Hyper-V Manager**.
2. Right side → **Virtual Switch Manager…** → **New virtual network switch** → **External** →
   **Create Virtual Switch**.
3. Name: `Office LAN`. External network: choose the **wired** network card.
   Keep **"Allow management operating system to share this network adapter"** ticked.
4. OK (the network drops for a few seconds — normal).

### A3. Create the VM
1. Hyper-V Manager → **New → Virtual Machine…** → Next.
2. Name: `printsrv`.
3. Generation: **Generation 2**.
4. Memory: **2048 MB**, untick "Use Dynamic Memory".
5. Networking: **Office LAN**.
6. Disk: **25 GB**.
7. Installation: **Install an operating system from a bootable image file** → the Ubuntu ISO → Finish.
8. Before starting, right-click the VM → **Settings**:
   - **Security** → Template: **Microsoft UEFI Certificate Authority** (otherwise Ubuntu does not boot).
   - **Network Adapter → Advanced Features** → MAC address: **Static** (keeps the same MAC, needed
     for the router's DHCP reservation).
   - **Checkpoints** → untick "Use automatic checkpoints".
   - **Automatic Start Action** → **Always start this virtual machine automatically**, delay 30 s.
   - **Automatic Stop Action** → **Shut down the guest operating system**.
   - OK.

### A4. Install Ubuntu
1. Right-click `printsrv` → **Connect** → **Start**.
2. Install Ubuntu Server with the defaults; tick **Install OpenSSH server**.
3. After the restart, log in and note the IP: `ip -4 addr` (the `eth0` line).
4. Continue with **"Inside the VM"** below.

---

## B. VirtualBox (Windows Home, or any Windows — free)

### B1. Install
Download and install VirtualBox from https://www.virtualbox.org (Windows hosts).

### B2. Create the VM
1. VirtualBox → **New**.
2. Name: `printsrv`, ISO Image: the Ubuntu ISO, tick **Skip Unattended Installation**.
3. Memory **2048 MB**, CPUs **1–2**, disk **25 GB** → Finish.
4. **Settings → Network → Adapter 1**: Attached to **Bridged Adapter**, Name: the **wired**
   network card → OK. (VirtualBox keeps the MAC address fixed by itself.)

### B3. Install Ubuntu
Start the VM, install Ubuntu Server with the defaults, tick **Install OpenSSH server**, note the
IP after the restart (`ip -4 addr`).

### B4. Start the VM automatically with Windows (headless, no window)
1. Shut the VM down once (`sudo poweroff`).
2. Start → **Task Scheduler** → **Create Task…**
   - General: Name `printsrv VM`, select **Run whether user is logged on or not**, tick
     **Run with highest privileges**. Use the Windows account that created the VM.
   - Triggers → New → **At startup**, delay **1 minute**.
   - Actions → New → Program:
     `"C:\Program Files\Oracle\VirtualBox\VBoxManage.exe"`
     Arguments: `startvm "printsrv" --type headless`
   - Conditions: untick "Start the task only if the computer is on AC power".
   - OK (enter the account password).
3. Clean shutdown when Windows shuts down: create a second task the same way with trigger
   **On an event** → Log `System`, Source `User32`, Event ID `1074`, and arguments
   `controlvm "printsrv" acpipowerbutton`. (Ubuntu also survives a hard stop, but a clean
   shutdown is safer for the print queue.)
4. Restart Windows and check: after ~2 minutes the VM answers `ping <VM-IP>`.

---

## Inside the VM (both A and B)

1. Set the name PCs will use: `sudo hostnamectl set-hostname printsrv`
2. In the **router**, reserve the VM's IP for the VM's MAC address (`ip link` shows it).
3. Install the print server as in [README (install guide)](../README.md) from step 3 (or, once built, the
   Docker version in host mode: [DOCKER.md](DOCKER.md)).
4. Test from another PC: `ping printsrv`, then open `https://printsrv:8631`.

The Windows firewall of the host PC does **not** need changes: the VM has its own network
connection and its own firewall (set up by install.sh).

## Windows PC settings (the PC that hosts the VM)

| Setting | Where |
|---|---|
| Never sleep | Settings → System → Power → Screen and sleep → "When plugged in, put my device to sleep after": **Never** |
| No hibernation | PowerShell as administrator: `powercfg /hibernate off` |
| Network card stays on | Device Manager → Network adapters → the wired card → Properties → Power Management → untick "Allow the computer to turn off this device" |
| Restarts outside office hours | Settings → Windows Update → Advanced options → **Active hours** = office hours |
| Fast startup off (cleaner restarts) | Control Panel → Power Options → "Choose what the power buttons do" → untick **Turn on fast startup** |

When Windows restarts for updates, printing stops for a few minutes and comes back by itself
(the VM starts automatically).

## Troubleshooting

| Problem | Fix |
|---|---|
| Ubuntu does not boot in Hyper-V ("no UEFI-compatible file system") | VM Settings → Security → Template **Microsoft UEFI Certificate Authority** |
| VM gets no IP / not reachable from other PCs | Hyper-V: the switch must be **External** on the **wired** card. VirtualBox: **Bridged Adapter** on the wired card, not NAT |
| IP changes after a restart | Router DHCP reservation for the VM's MAC; Hyper-V: MAC address **Static** |
| VM does not start after a Windows restart | Hyper-V: Automatic Start Action. VirtualBox: check the Task Scheduler task's "Last Run Result" |
| PCs cannot find `printsrv` by name | use the IP once (`\\VM-IP\...`); check the hostname inside the VM; NetBIOS needs the VM on the same network as the PCs |

---

Maintained by [www.mimnets.com](https://www.mimnets.com)
