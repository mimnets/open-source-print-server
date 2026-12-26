# Scanning

printsrv offers three ways to scan on the office copiers. All of them put the file on the server,
in the `scan` share (drive `S:` on the PCs).

| Way | Started from | Copier needs | Lands in |
|---|---|---|---|
| **Scan to folder** (copier folder) | the copier's panel | SMB scan (all copiers) | `scan\<copier>`, e.g. `scan\Toshiba` |
| **Scan to my folder** | the copier's panel, the person's own entry in the address book | SMB scan (all copiers) | `scan\users\<name>` |
| **Scan from the PC** | the browser or the desktop icon **Scan (printsrv)** | eSCL/AirScan or WSD scan | `scan\users\<name>` |

After `printsrv-setup.exe` has run, Windows shows a notice (**New scan**) when a file arrives in
`scan\users\<name>`. Click it to open the file. `<name>` is the person's printsrv user name (from
the saved login, otherwise the Windows user name).

## 1. Scan to folder

See README section 8: one SMB destination per copier, user `scanner`.

## 2. Scan to my folder (any copier)

Every print user gets a folder `scan\users\<name>` (made by install.sh and when a user is added on
the dashboard). On the copier's web page, add an address-book entry per person, of type SMB / folder:

| Field | Value |
|---|---|
| Name | the person's name |
| Server / host | `SERVER-IP` |
| Share / path | `scan` |
| Folder / directory | `users\<name>` (some copiers want `users/<name>`) |
| User / password | `scanner` / its password |

The person picks their own name on the copier, presses Start, and gets the notice on the PC.

Note: everybody in the office can open `scan` (like the copier folders), so the user folders are
for convenience, not for confidential documents.

## 3. Scan from the PC

The server starts the scan on the copier over the network (SANE with sane-airscan, eSCL or WSD).
PCs and Macs need no scanner driver: it works in any browser.

**IT, once:** dashboard → **Scanners**
1. **Check all copiers**: shows per copier whether it offers eSCL/AirScan or WSD scanning.
   - "not offered": turn on *WSD scan* (also called *WSD scanner* / *Web services*) or
     *AirPrint / eSCL* in the copier's web settings and check again. Older models without either:
     use way 2.
2. **Add a scanner**: name (e.g. `Toshiba`) and the copier's IP. The server reads what the copier
   offers (glass and/or feeder, colour/gray, resolutions).

**Staff:** desktop icon **Scan (printsrv)** (or `https://SERVER-IP:8631/scan`)
1. Sign in with the printsrv login (the same as for printing). The browser stays signed in until
   **Sign out**; on a shared PC, sign out when done. (A changed password does not sign it out;
   removing the print user stops access.)
2. Put the page on the copier glass, choose colour, quality and paper size, click **Scan** (about
   20 seconds per page). Repeat for more pages.
3. Check the **Preview**: click a page for full size, **Remove** a bad one. Pages scanned one after
   another go into the same document.
4. Click **Save as PDF** (one file with all pages) or **Save as JPG** (one file per page). The file is
   in `S:\users\<name>`, and listed under *Your scans*; **Download** puts a copy on the PC.
5. To combine saved scans, tick them under *Your scans* and click **Merge ticked files into one PDF**
   (oldest first, the originals stay).

Only one person can scan on a copier at a time; the next one is asked to wait a minute.
The browser warns about the certificate the first time (self-signed, like the dashboard):
choose *Advanced → Continue*.

Tested: Toshiba e-STUDIO2329A over WSD (glass, 150–600 dpi, colour/gray). Ricoh MP 2014D: offers
neither eSCL nor WSD in its default settings (scan to folder / to my folder works).

Files on the server: scanners `/etc/vcl-printsrv/scanners.json`, SANE config
`/etc/sane.d/airscan.d/printsrv.conf` (both rewritten from the dashboard), unsaved pages
`/var/lib/vcl-scan/<user>/`. Packages: `sane-utils sane-airscan img2pdf qpdf` (install.sh).

## Set up or fix scanning on a PC

- **New PC:** `printsrv-setup.exe` → **Set up printers** sets up the printers and scanning together.
- **PC that already has the printsrv printers:** the window also shows **Scanner setup / fix**. It
  connects `S:`, installs the desktop icon and the **New scan** notice again, then checks drive `S:`,
  the scan share and the scan page. The printers and their drivers are not touched.

## Troubleshooting

| Problem | Fix |
|---|---|
| Scan icon, `S:` or the notice is missing on a PC | `printsrv-setup.exe` → **Scanner setup / fix** |
| "the scanner software does not see NAME" | copier off or asleep: wake it, try again; dashboard → Scanners → Check all copiers |
| "the copier did not scan (...)" | the copier is busy (someone copying) or needs a button on the panel for WSD scans on some models; try again |
| "the document feeder is empty" | put the pages in the feeder, or choose *Flatbed* (glass) |
| No notice on the PC | the person's folder must be `scan\users\<printsrv user>`; the notice starts at the next sign-in after setup |
| Test from the server | `scanimage -L` lists `airscan:...:printsrv-NAME`; `scanimage -d 'airscan:w0:printsrv-Toshiba' -A` shows its options |
