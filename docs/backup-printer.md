# Backup printer: print while the server is down

Normally every job goes PC → server → copier, so nobody can print while the server is off (power
cut, repair). With this feature Windows PCs then show an extra printer, **NAME (backup)**, that
prints straight to the same copier. When the server is back it disappears, and the pages printed
on it are added to the usage report.

## Turn it on

1. Give the copier a fixed IP address (DHCP reservation in the router).
2. Dashboard → **Printers → Edit** → *Backup printer on Windows PCs* → **Turn on**. Choose a copier
   that keeps running in a power cut (generator, UPS). The network switch must keep running too.
3. PCs set up before this feature: run the current `printsrv-setup.exe` once on each. After that they
   learn changes from the dashboard by themselves, within an hour.

The box is there only for printers with the vendor driver from the server (Windows mode "smb") and
a raw address (`socket://...`). LPD printers and Macs are not supported.

## What people see

- About 1-2 minutes after the server stops answering, the printer **NAME (backup)** appears, and a
  Windows notice says to choose it. They must choose it themselves: jobs already sent to the normal
  printer wait there. The default printer does not change.
- About 1 minute after the server is back (and the last backup job is printed) it disappears.
- It appears only if the copier itself answers, so not on a laptop at home.

## Page count

Windows counts the pages (event log *PrintService/Operational*, which the agent turns on). When the
server is back the PC sends the jobs, and **Usage** shows them as *PC (server was down)*.

- Pages x copies as Windows reports them; the normal way reads the copier's own counter.
- The user is the person's printsrv login. If they signed out before the server came back, it is
  their Windows name; `user-aliases.csv` can map it.
- The document name is usually "Print Document": Windows hides names in its log.
- Jobs are accepted without a login from the office network, like PC reports.

## How it works

Task Scheduler → `\printsrv\printsrv-backup` (SYSTEM, keeps running) checks ports 445 and 631 of the
server every 20 seconds; three failures in a row = down. The copier's address and driver are kept in
`C:\ProgramData\VCL-Printers\agent\backup.json`. What it did is in `repair.log` in the same folder.
On the server the jobs are in `/var/lib/vcl-printdash/backup-jobs.log`.

| Problem | Check |
|---|---|
| no backup printer appears | `backup.json` lists the copier? If not: turned on in the dashboard, and the new setup was run on this PC? |
| `could not add` in `repair.log` | the vendor driver is missing on this PC: run `printsrv-setup.exe` |
| it stays after the server is back | a job is stuck in its queue: delete the job |
