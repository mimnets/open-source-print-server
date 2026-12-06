# Printer drivers: every printer, also without a driver

printsrv has **two kinds of driver** for each printer. They are independent:

| | Used by | Where it lives | Set it on |
|---|---|---|---|
| **Windows driver** | Windows PCs. They make the pages themselves; the server passes them on unchanged | uploaded to the server (`print$`) | `printsrv-setup.exe` → *Printer drivers (admin)*, see [windows-drivers.md](windows-drivers.md) |
| **Mac/Linux driver** | Macs and Linux PCs. They send a PDF; the server turns it into the printer's language | installed on the server (CUPS) | dashboard → Printers → **Edit** (this guide) |

So a printer can work perfectly from Windows and still print nothing from a Mac: then the
**Mac/Linux driver** is the one to fix. Windows printing never changes when you change it.

## 1. Which Mac/Linux driver? Try in this order

| # | The printer… | Choose | How |
|---|---|---|---|
| 1 | offers **IPP / AirPrint** (most printers since ~2015) | **Driverless (IPP Everywhere)** | *Add printer* offers it when the printer answers on IPP |
| 2 | has a driver **for this exact model** on the server | that driver | search the model on *Add printer* or *Edit* |
| 3 | understands **PCL 6, PostScript or PCL 5** | the **generic** driver for that language | the dashboard asks the printer and preselects it (see 2.) |
| 4 | is in a **free driver pack** (HP, Brother, Samsung, many small lasers, inkjets …) | install the pack, then the model | *Edit* → *Install a free driver pack* (see 3.) |
| 5 | has a **Linux driver from its maker** | upload it, then the model | *Edit* → *Upload the printer maker's Linux driver* (see 4.) |
| 6 | has **no Linux driver at all** (only Windows/Mac drivers) | **raw** | Windows prints with its driver; Macs need the maker's Mac driver (see 5.) |

## 2. The printer's languages (generic drivers)

On *Add printer* and *Edit* the dashboard asks the printer (SNMP) which page languages it
understands, shows them (e.g. *PCL 6, PCL 5, PostScript*) and preselects the matching driver:

- **PCL 6** → *Generic PCL 6/PCL XL Printer (pxlmono)* — first choice, most reliable.
- **PostScript** → *Generic PostScript Printer*.
- **PCL 5** → *Generic PCL Laser Printer*.

Generic drivers print in black and white with the basic settings (paper size, tray, duplex), which
is fine for most office printing. If one prints nothing, try the next language: some copiers list
PostScript but drop such jobs without a message (a Toshiba e-STUDIO did; PCL 6 worked).

"The printer did not say": SNMP is switched off on the printer, or it speaks only its maker's own
language ("GDI", "host-based", e.g. Ricoh DDST, Canon UFR II LT, Samsung SPL). Then go on with 3.–5.

## 3. Free driver packs (one click, needs internet)

*Edit* → **Install a free driver pack** lists open-source drivers from Ubuntu. Click **Install**
(up to 3 minutes), then search for the model above it.

| Pack | For |
|---|---|
| `openprinting-ppds` | PostScript drivers from the makers: Ricoh, Kyocera, Sharp, Xerox, Konica Minolta, Toshiba … |
| `printer-driver-hpcups` | most HP printers |
| `printer-driver-splix` | Samsung, Xerox, Dell lasers (SPL/QPDL) |
| `printer-driver-brlaser` | Brother lasers, also many without PCL/PostScript |
| `printer-driver-foo2zjs` | many small GDI lasers: HP LaserJet 1000/1018/1020/P1005 …, some Konica Minolta, Samsung, Xerox, Oki |
| `printer-driver-gutenprint` | inkjets and photo printers: Canon, Epson, HP and many more |
| `printer-driver-escpr` | Epson inkjets |
| others | Oki, Fuji Xerox, Ricoh SP 1000S/1100S, Konica Minolta PagePro, HP Color LaserJet 3500-3600, Kodak ESP, label printers |

Not sure? The [OpenPrinting database](https://www.openprinting.org/printers) says which free
driver works with a model. Only the packs in the list can be installed from the dashboard.

## 4. The maker's Linux driver (upload)

Many makers offer a Linux driver even when the printer has no PCL/PostScript (example: the Ricoh
MP 2014D, whose Linux driver is a `.deb` inside a self-extracting `.exe`).

1. On the maker's support site, choose the model → **Linux** → the printer driver (often called
   "PPD", "CUPS driver" or "Linux driver"; 64-bit / `.deb` if there is a choice).
2. Dashboard → Printers → **Edit** at the printer → *Upload the printer maker's Linux driver* →
   choose the file (`.deb`, `.ppd`, `.ppd.gz`, `.zip`, `.tar.gz` or the `.exe` it came in) →
   **Upload and install**.
3. Search for the model at the top of the page → choose it → **Use this driver**.
4. Check the **default settings** below it (paper size, tray, paper feed), then print a test page
   from a Mac.

What the server does: it takes only the driver files from the package (the PPD files and the
filter programs they name) and never runs the package's install scripts. It keeps a copy in
`/etc/vcl-printsrv/linux-drivers/` (part of the daily backup) and installs it again on every
update and after a restore. If the upload says a filter needs libraries that are missing, the
driver cannot work on this server: use another way from the table above.

Not available: makers that ship a Linux driver only as an `install.sh` script or `.rpm`. Look for
a `.deb` or PPD version, or use 3. or 6.

## 5. No Linux driver at all: raw + the maker's Mac driver

Choose **None (raw)** as the Mac/Linux driver. The server then passes every job on unchanged:

- **Windows PCs** print normally with their vendor driver (that is how they always print).
- **Macs** can print if the maker's **Mac** driver is installed on each Mac:
  1. Install the maker's Mac driver on one Mac. In Terminal:
     `ls /Library/Printers/PPDs/Contents/Resources/` and find its file, e.g. `RICOH MP 2014.gz`.
  2. Dashboard → Printers → **Edit** → *Mac driver file* → type part of that name with `*` for
     "anything", e.g. `*MP*2014*` → **Save**.
  3. On every Mac: install the maker's Mac driver, then run the Mac setup (dashboard → PC setup).
     Macs without the driver get the message to install it first.
- Pages from raw printers are counted with the printer's own counter (*Count pages*), as for Windows.

## 6. Settings for Mac jobs (tray, paper feed …)

*Edit* → **Default settings for Mac/Linux jobs** shows every option of the driver. A choice in the
Mac's print dialog still wins over these defaults.

## Troubleshooting (Mac/Linux printing)

| What you see | Cause | Fix |
|---|---|---|
| Mac: "Remote host did not accept data file (104)", printer wakes up but prints nothing | the driver makes a language the printer does not understand | another driver: 2.–5. |
| Job "completed" on the dashboard, nothing comes out | same, or the copier needs a department code / user code | another driver; with codes: the maker's driver (3.–5.) and its code setting in *default settings* |
| Pages of strange characters | wrong language (e.g. PostScript to a PCL-only printer) | the generic driver for a language the printer lists (2.) |
| Paper from the bypass tray | the tray or paper type does not match the copier's tray settings | *default settings*: Input tray, Paper type; on the copier: the tray's paper size and type |
| Warning on the copier, page cut off / turned | paper feed (orientation) setting does not match how the paper lies in the tray | *default settings*: "Long edge is vertical" / paper feed; then Input tray *Auto* |
| Portrait printed as landscape | the Mac's *Auto Rotate* (Preview) | untick *Auto Rotate* in the Mac's print dialog |
| Mac setup: "SKIP … install the printer maker's Mac driver first" | raw printer, Mac driver missing on that Mac | install it on the Mac and run the setup again (5.) |

More: the printer's **Log** button on the Printers page shows the server's messages for each job.
