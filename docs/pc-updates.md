# PC updates: the helper on the PCs updates itself

Every Windows PC set up with `printsrv-setup.exe` runs a small helper (`printsrv-agent.ps1`: print
reports, self-repair, backup printer, scan notice). It gets new versions from this server by itself,
so nobody has to go to the PCs.

## Once per PC

Run the current `printsrv-setup.exe`. Versions from before this feature cannot update themselves. The PC then
appears on the dashboard → **PC updates**.

**Name / user** on that page fills in by itself: who printed last from the PC's address (last 30 days). To show
something else (owner, department), click *Change name*; it stays when the PC gets another address. The other way
round, **Users** shows the PC and IP address each person printed from last.

## Every update

1. On the server: `sudo /opt/printsrv/server/update.sh`.
2. The **test PCs** get the new version within an hour (or when they are switched on). Choose one or
   two on **PC updates** with *Make test PC*.
3. Print and scan on a test PC. All fine: click **Release to all PCs**. The others get it within an hour, or
   when they are switched on.

Until you release, all other PCs stay on the version released before.

| On the page | Means |
|---|---|
| newest | runs the version that is on the server now |
| released | runs the version released to all |
| older | will update when it is on and has been released |
| did not start, went back | the new version did not run on that PC; it uses the old one again and does not retry that version |

A bad version was released? Put the old files back on the server (git), then release again.

## What is updated, and what is not

- Updated: the helper with its tasks and shortcuts. The part that runs in the person's session (scan
  notice) restarts by itself; nobody has to sign out.
- Not updated: printers, drivers and logins already set up. After adding a printer or changing a driver, run
  `printsrv-setup.exe` on the PC as before.
- After the server's name, IP or HTTPS certificate changed, the PCs do not trust it any more: run a fresh
  `printsrv-setup.exe` from the dashboard.

## Security

- The helper runs as SYSTEM, so **whoever has root on the server can run programs on every PC**. Keep the
  server's root/SSH access and its git source safe. A dashboard login alone can only release the version that is
  already on the server.
- A PC accepts a version only from the server with the certificate fingerprint in its `site.ini`, and checks
  the SHA-256 of the file. Only administrators can change the helper's folder.
- The check-in needs no login (office network): it sends the PC name and version. Someone on the network
  could add a false PC name to the list, but cannot change what PCs install.

What a PC did is in `C:\ProgramData\VCL-Printers\agent\repair.log`.
