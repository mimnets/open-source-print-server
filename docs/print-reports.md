# Print problem reports and self-repair

When a person prints and nothing comes out, Windows often still shows the job as "pending" while
the server's queue is empty. The job is still on the PC: Windows could not hand it to the server.
To find out why without visiting the PC, every PC set up with `printsrv-setup.exe` (or
`setup-printers.bat`) gets a small helper, `printsrv-agent.ps1`, in `C:\ProgramData\VCL-Printers\agent`.

## What it does

| Task (Task Scheduler → `\printsrv\`) | Runs as | When | What |
|---|---|---|---|
| `printsrv-repair` | SYSTEM | at startup, every hour, 2 min after a print error | puts back the print settings printsrv needs if something removed them, starts the spooler; sends a report when it fixed something or a job is stuck |
| `printsrv-report` | the signed-in person | 3 min after sign-in, every hour, 2 min after a print error | checks this person's printing (saved login, stuck jobs, server reachable); sends a report **only when it finds a problem**, at most once an hour |
| `printsrv-scan-notice` | the signed-in person | at sign-in (keeps running) | a Windows notice when a new scan lands in the person's scan folder, see [scanning.md](scanning.md) |
| `printsrv-backup` | SYSTEM | at startup (keeps running) | adds a backup printer while the server is down, see [backup-printer.md](backup-printer.md); gets new versions of this helper, see [pc-updates.md](pc-updates.md) |

Start menu → **printsrv** → **Printing problem - send report to IT**: the person can send a report
any time. The window shows what it found, and a copy is saved in `%LOCALAPPDATA%\printsrv-agent`
(in case the PC cannot reach the server).

## Reading the reports

Dashboard → **PC reports**. One line per report: PC, Windows user (with the Entra ID / Microsoft
sign-in name), how the PC is joined (Entra ID, domain, local), whether Intune manages it, and the
problems found. Click a report to see:

- the full report from the PC (see below)
- **On the server: jobs from this PC**: what reached the printers in the 2 days before
- **On the server: Samba log for this PC**: failed logins and printing errors (`/var/log/samba/log.<ip>`)
- **Jobs stuck in Samba**: jobs the server received but never passed to the printer queue (also
  shown on top of the PC reports page)

What the report from the PC contains (no passwords):

| Part | Shows |
|---|---|
| top | PC, user, UPN, Windows build, joined Entra ID/domain, Entra sign-in token (PRT), Intune |
| Server | name lookup, port 445 (printing) by name and by IP, port 631 |
| printsrv login | the saved login (user name only) for the server name/IP, whether it works, the SMB session |
| Printers | each printsrv printer: status, driver, port, every job in its queue with age and status |
| Print settings | the policy values printsrv needs (`RpcUseNamedPipeProtocol`, Point and Print, ...): OK or WRONG, the Intune printer policies, the last repairs |
| Network and security | LLMNR, NetBIOS, SMB signing, LmCompatibilityLevel, Credential Guard |
| Windows events | errors of PrintService (Admin/Operational) and SMB client about the server, last 48 hours |

## Common causes and what to do

| Report says | Cause | Fix |
|---|---|---|
| `print settings changed or removed: RpcUseNamedPipeProtocol` (or a `repaired:` badge) | an Intune / Group Policy printer policy overwrote the values printsrv needs. Without `RpcUseNamedPipeProtocol=1`, Windows 11 talks RPC over TCP, which Samba does not answer, so jobs stay pending | the hourly repair puts them back. To stop it for good, set the same in Intune (Settings catalog → **Printers**): *Configure RPC connection settings* = **RPC over named pipes**; *Point and Print Restrictions*: trusted servers = `printsrv;printsrv.local;SERVER-IP`, no warning/elevation; *Limits print driver installation to Administrators* = **Disabled** |
| `this Windows user cannot log in` | no saved printsrv login for this Windows account. Common with Entra ID / Microsoft accounts and PINs: setup saved the login for the account that ran it (e.g. the IT admin) | the person double-clicks `save-login.bat` (**not** as administrator), or runs `printsrv-setup.exe` while signed in as themselves |
| `the name printsrv does not work on this PC (IP works)` | name lookup without DNS (LLMNR/NetBIOS) is switched off, often by an Intune security baseline | add `printsrv` → server IP in the router's / office DNS |
| `job stuck for N min` | the job is on the PC and the server never got it | see the other lines of the same report; the Samba log part shows whether the PC tried and failed to log in |
| `job files stuck in the local spool folder` | old jobs blocking the PC's spooler | run `printsrv-setup.exe` again (it empties the spooler), or `reset-printers.bat` |
| a job in **Jobs stuck in Samba** | the PC started sending the job but the transfer broke off (sleep, Wi-Fi) | the person prints again; delete the file on the server: `sudo rm /var/spool/samba/smbprn.XXXX` |
| PrintService event 513 `unable to add per computer connection \\printsrv\OLD-NAME ... 0x709` | an old machine-wide printer connection to a name that no longer exists on the server | run `printsrv-setup.exe` with *Remove the old printsrv setup first* ticked |

## Privacy and security

- Reports go only to the dashboard (`/api/pc-report`), from the office network, and only dashboard
  logins can read them. They contain user and PC names and Windows event texts, no passwords.
  The PC checks the dashboard's certificate fingerprint from `site.ini`.
- The upload needs no login, like the PC setup page, so a broken login can still be reported.
  Each PC can send one report every 20 seconds; the server keeps the newest 1000 (`/var/lib/vcl-printdash/pc-reports`).
- `C:\ProgramData\VCL-Printers\agent` can only be changed by administrators (the SYSTEM task runs
  the script from there).
- Failed Samba logins are logged per PC (`log level = 0 auth_audit:2` in smb.conf).

## Remove it from a PC

```powershell
schtasks /Delete /TN "\printsrv\printsrv-repair" /F
schtasks /Delete /TN "\printsrv\printsrv-report" /F
schtasks /Delete /TN "\printsrv\printsrv-scan-notice" /F
schtasks /End /TN "\printsrv\printsrv-backup"
schtasks /Delete /TN "\printsrv\printsrv-backup" /F
schtasks /Delete /TN "\printsrv\printsrv-update" /F   # only there after an update
Remove-Item -Recurse "C:\ProgramData\VCL-Printers\agent", "C:\ProgramData\Microsoft\Windows\Start Menu\Programs\printsrv", "C:\Users\Public\Desktop\Scan (printsrv).url"
```
