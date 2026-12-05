# Printing defaults: the same printer settings on every PC

Set paper size, duplex, colour, stapling, the copier's department/user code … **once on the
server**, and every Windows PC that adds the printer starts with those settings.

This works for printers that give PCs their **vendor driver** (`\\printsrv\PRINTER`, Point and
Print). Printers on Windows' basic driver (`PRINTER (printsrv)`) only get the paper size and
duplex from CUPS on the server. Put the vendor driver on the server first:
[windows-drivers.md](windows-drivers.md), or tab **Printer drivers (admin)** in `printsrv-setup.exe`.

## How it works

| Setting | Stored | Who it applies to |
|---|---|---|
| **Printing Defaults** | on the server (Samba), per printer | every PC and user, when the printer is added |
| **Printing Preferences** | on the PC, per Windows user | only that user; it overrides the defaults |

When a PC adds `\\printsrv\PRINTER`, Windows copies the server's **Printing Defaults** as the
user's starting point. As long as the user does not change their own Printing Preferences, they
keep getting the server's defaults.

## 1. Set the defaults (IT person, once per printer)

You need:
- a PC that has the printer's **vendor driver installed** (the settings window is the driver's own);
- the **dashboard login** (e.g. `admin`);
- a **print-admin** login (dashboard → Users, badge *print admin*; on the server:
  `sudo /opt/printsrv/server/add-user.sh --printadmin <name>`).

Steps:
1. Run `printsrv-setup.exe` (Windows setup ZIP, dashboard → PC setup) → tab
   **Printer drivers (admin)**.
2. **1. Dashboard login** → *Log in*. The status list shows which printers have a vendor driver.
3. **2. Printer:** choose the printer.
4. **4. Print-admin login:** type it.
5. Click **Printing defaults…**. The vendor's properties window of the printer **on the server**
   opens (named `\\<server IP>\PRINTER`).
6. Tab **Advanced** → button **Printing Defaults…**
   *(not "Printing Preferences" — that one changes only your own Windows user).*
7. Set what everyone should get, for example:
   - paper **A4**, orientation
   - **duplex** (2-sided) on or off
   - **colour / black and white** (grayscale saves toner)
   - stapling, punching, output tray
   - the copier's **department code / user code** (Toshiba, Ricoh)
8. **OK** → **OK**. Repeat for each printer.

Only the paper size? Tick **also set A4 as the default paper** before **Upload and link**: the
installer sets A4 by itself.

## 2. Bring PCs to the new defaults

- **New PCs and new users:** nothing to do. "Set up this PC" adds the printers, and they start
  with the server's defaults.
- **PCs that already have the printers:** run `printsrv-setup.exe` → tab **Set up this PC**, tick
  **Reset printing preferences (server defaults)** → **Set up printers**. It removes the saved
  preferences of the printsrv printers for every Windows user logged in on that PC, so they use
  the server's defaults again. Users not logged in at that moment keep their own settings until
  the setup runs while they are logged in. Programs that are open keep the old settings until
  they are closed.

## 3. Check it

On a PC: Settings → Printers → the printer → **Printing preferences**. It shows the server's
defaults (until the user changes them). Print a test page.

## Limits

- **Defaults, not locks.** Users can still change their own Printing Preferences. To force a
  setting that nobody can change (for example colour off, or a fixed department code), use the
  vendor's driver customisation tool (Ricoh, Toshiba and others have one, which builds a driver with
  locked settings to upload instead) or Group Policy. The print server alone cannot lock them.
- Changing the defaults later does **not** change users who already set their own preferences:
  use **Reset printing preferences** on their PC.

## Troubleshooting

| Symptom | Cause / fix |
|---|---|
| "the driver … is not installed on this PC" | The settings window needs the vendor driver on this PC: install it (step 3 of the tab, or "Set up this PC"), then try again. |
| **Printing Defaults** greyed out, or changes are not saved | The step 4 login is not a print admin: dashboard → Users, give it the *print admin* badge. |
| "A4 not set: Access was denied" | Same: the step 4 login is not a print admin. |
| PCs still show the old settings | Those users changed their own preferences: run "Set up this PC" with **Reset printing preferences** ticked. |
| "… has no vendor driver yet" | The printer uses Windows' basic driver: **Upload and link** its vendor driver first. |
