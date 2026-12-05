# Windows drivers on printsrv (Point and Print)

When a Windows PC connects to `\\printsrv\RICOH-MP2014D`, it downloads the printer driver from
the server's `print$` share. So **once**, the admin must upload the drivers there.

- Samba supports only **Type 3 (v3)** drivers. Type 4 ("v4", "class") drivers will not work.
- Upload the **64-bit (x64)** driver. 32-bit Windows is not needed.
- The driver must produce what the printer understands, because Samba passes jobs unchanged:
  Ricoh = **DDST**, Toshiba = **PCL6** (or PCL5e), Epson = the Epson L805 driver.

> **Easiest way:** `printsrv-setup.exe` (in the Windows setup ZIP, dashboard → PC setup) →
> tab **Printer drivers (admin)**:
> 1. Dashboard login.
> 2. Choose the printer.
> 3. Choose the driver: installed on this PC, or **Install from .inf …** with the vendor's
>    driver folder.
> 4. Print-admin login.
> 5. **Upload and link.**
>
> It does steps 2–4 below by itself. The manual steps below are for reference and for fixing
> problems.

## 1. Download the drivers (on the admin PC)

| Printer | Driver to get | Where |
|---|---|---|
| Ricoh MP 2014D | "PCL"/"DDST" driver for MP 2014 series, Windows 10/11 64-bit (**not** the "PCL6 V4" one) | support.ricoh.com → MP 2014D → Drivers |
| Toshiba e-STUDIO2329A | e-STUDIO2329A (or 2829A) **PCL6** driver, 64-bit | business.toshiba.com → Support → e-STUDIO2329A |
| Epson L805 | L805 Printer Driver, Windows 64-bit | epson.com / support → L805 |

Run each downloaded `.exe` only far enough to **extract** it (or open it with 7-Zip) and note the
folder that contains the `.inf` file, e.g. `C:\Drivers\Toshiba-2329A\x64\`.

Exact driver name: open the `.inf` in Notepad and look for the model lines, e.g.
`"TOSHIBA e-STUDIO2329A PCL6" = ...`. The name in quotes is what we need.

## 2. Make yourself a print admin (on printsrv)

```bash
sudo /opt/vcl-printer/server/add-user.sh --printadmin jdoe
```

## 3. Upload — choose A or B

### A. With the helper script
1. Edit `windows\drivers.csv`: one line per driver, `driver_name,inf_path` (remove the `#`).
2. Put the same names in `config/printers.yaml` → `windows_driver:` and copy the repo to printsrv again.
3. On the admin PC, in PowerShell **as Administrator**:
   ```powershell
   cmdkey /add:printsrv /user:printsrv\jdoe /pass
   powershell -ExecutionPolicy Bypass -File .\windows\upload-drivers.ps1
   ```

### B. By hand (Print Management, Windows Pro)
1. Run `printmanagement.msc` → right-click **Print Servers** → **Add/Remove Servers** → `printsrv`.
2. **printsrv → Drivers** → right-click → **Add Driver…** → **x64** only → **Have Disk** → choose the `.inf`.
3. Repeat for the three printers.

## 4. Bind each driver to its printer (on printsrv)

```bash
sudo /opt/vcl-printer/server/bind-drivers.sh jdoe
```
(or in Print Management: printsrv → Printers → right-click a printer → Properties → Advanced → Driver.)

## 5. Save default settings once

In Print Management, open **Properties** of each printsrv printer, set the defaults (A4, duplex
for Ricoh/Toshiba, grayscale…) under **Advanced → Printing Defaults**, and click **OK**. Samba stores these
settings and every PC gets them.

Easier, with the vendor's own settings window: `printsrv-setup.exe` → tab **Printer drivers
(admin)** → **Printing defaults…**. Step by step, and how to bring PCs that already have the
printer to the new defaults: [printing-defaults.md](printing-defaults.md).

## 6. Test

On a test PC: `windows\setup-printers.bat` (as Administrator) → print a test page to each printer.

## Troubleshooting

| Symptom | Fix |
|---|---|
| `0x0000011b` / "Windows cannot connect to the printer" | Run `setup-printers.bat` (it sets `RpcUseNamedPipeProtocol=1` and the Point and Print keys). |
| `0x00000bcb` / asks for a driver | Driver not bound: run `bind-drivers.sh`; check names match exactly. |
| Asks for username/password | Samba password ≠ Windows password: `sudo server/add-user.sh <user>` to reset, or `setup-printers.bat -User <u> -Pass <p>`. |
| Prints garbage | Wrong driver language (e.g. a PostScript driver on the Ricoh). Use DDST for Ricoh, PCL for Toshiba. |
