# সেটআপ গাইড — git clone দিয়ে সার্ভার + একটা Windows ল্যাপটপ (টেস্ট)

নতুন ইনস্টলের ধাপে ধাপে টেস্ট: সার্ভার (Ubuntu 24.04) আর একটা Windows ল্যাপটপ, একই নেটওয়ার্কে।
**SERVER-IP**-এর জায়গায় আপনার সার্ভারের IP (যেমন 192.168.1.10) আর `192.168.1.0/24`-এর জায়গায় অফিসের নেটওয়ার্ক লিখুন।
পূর্ণ বিবরণ: [README](../../README.md)। English: [SETUP-GUIDE-EN.md](SETUP-GUIDE-EN.md)
কোনো ধাপে সমস্যা হলে: হুবহু error লেখাটা লিখে রাখুন (বা ছবি তুলুন) — শেষের "কাজের কমান্ড" দেখুন।

---

## পর্ব ১ — সার্ভার (Ubuntu 24.04, IP SERVER-IP)

### ১.১ লগইন ও প্রাথমিক চেক
আপনার PC থেকে (PowerShell বা Terminal):
```bash
ssh youradmin@SERVER-IP
```
সার্ভারে:
```bash
ip -4 addr            # SERVER-IP দেখাবে — পরে যে "/24" (বা অন্য সংখ্যা) আছে সেটা খেয়াল করুন
hostname              # printsrv হওয়া উচিত
```
hostname `printsrv` না হলে:
```bash
sudo hostnamectl set-hostname printsrv
```
রাউটারে এই সার্ভারের জন্য SERVER-IP রিজার্ভ করুন (DHCP reservation), অথবা Ubuntu-তে
static IP দিন।

### ১.২ GitHub থেকে প্রজেক্ট নামান
```bash
sudo apt update && sudo apt install -y git
sudo git clone https://github.com/mimnets/open-source-print-server.git /opt/printsrv
ls -l /opt/printsrv/server/install.sh     # শুরুতে -rwxr-xr-x থাকতে হবে (x = চালানো যায়)
```
যদি `-rw-r--r--` দেখায় (x নেই): repo-তে স্ক্রিপ্টগুলো executable করা নেই। সেটা ঠিক করে তারপর
`sudo git -C /opt/printsrv pull` চালান।

### ১.৩ ইনস্টলার প্রথমবার (শুধু config ফাইল বানায়)
```bash
sudo /opt/printsrv/server/install.sh
```

### ১.৪ config ঠিক করুন
```bash
sudo nano /opt/printsrv/config/server.conf
```
এগুলো লিখুন:
```
ORG_NAME="Test Office"
SERVER_NAME="printsrv"
SERVER_IP="SERVER-IP"
LAN_CIDR="192.168.1.0/24"     # ip addr-এ /24 দেখালে। অন্য সংখ্যা হলে সেই নেটওয়ার্ক লিখুন (যেমন /16 হলে 192.168.0.0/16)।
TIMEZONE="Asia/Dhaka"
SCAN_SUBDIRS="Ricoh"           # প্রতিটা কপিয়ারের জন্য একটা শব্দ, মাঝে স্পেস
ENABLE_SMB1="no"
```
সেভ: `Ctrl+O`, Enter, `Ctrl+X`।

### ১.৫ ইনস্টলার দ্বিতীয়বার (সব ইনস্টল করে)
```bash
sudo /opt/printsrv/server/install.sh
```
"Turn the firewall ON now?" জিজ্ঞেস করলে `y` দিন (192.168.1.x থেকে SSH চালু থাকবে)।
শেষে সব সার্ভিস `active` দেখাতে হবে।

### ১.৬ অ্যাকাউন্ট
```bash
sudo /opt/vcl-printdash/set-password.sh admin              # ড্যাশবোর্ড লগইন
sudo /opt/printsrv/server/add-user.sh --printadmin yourname    # আপনি (ড্রাইভার আপলোড)
sudo /opt/printsrv/server/add-user.sh scanner              # কপিয়ারের স্ক্যান অ্যাকাউন্ট
```

### ১.৭ ড্যাশবোর্ড
ব্রাউজারে: **https://SERVER-IP:8631** → "Advanced" → "Continue" (নিজস্ব সার্টিফিকেট) →
`admin` দিয়ে লগইন।
- **Printers → + Add printer**: একটা টেস্ট প্রিন্টার যোগ করুন (প্রথমে "Windows built-in (IPP
  Class Driver)" নিন — ড্রাইভার আপলোড লাগে না)। প্রিন্টারের ড্রাইভার না থাকলে বা Mac থেকে প্রিন্ট না হলে:
  Printers → **Edit** — দেখুন [printer-drivers.md](../../docs/printer-drivers.md)।
- **Users**: ল্যাপটপের ইউজার যোগ করুন। username = ল্যাপটপের Windows username, password =
  ল্যাপটপের Windows password।

---

## পর্ব ২ — নতুন Windows ল্যাপটপ (ক্লায়েন্ট)

### ২.১ ল্যাপটপ কি সার্ভার পাচ্ছে?
ল্যাপটপে PowerShell-এ:
```powershell
ping SERVER-IP
ping printsrv
```
- দুটোই কাজ করলে → ঠিক আছে।
- শুধু IP কাজ করলে → নাম খুঁজে পাচ্ছে না। সাময়িক সমাধান: admin হিসেবে
  `C:\Windows\System32\drivers\etc\hosts` ফাইলে `SERVER-IP  printsrv` লাইন যোগ করুন।

### ২.২ প্রিন্টার ইনস্টল
1. খুলুন **https://printsrv:8631/pc-setup** (অথবা https://SERVER-IP:8631/pc-setup)।
2. **Windows setup (ZIP)** ডাউনলোড করে right-click → **Extract All**।
3. `printsrv-setup.exe`-এ ডাবল-ক্লিক → **Yes** (administrator)। উইন্ডোটা সার্ভার, প্রিন্টারের
   তালিকা আর ড্রাইভার যাচাই করে।
4. লগইন বক্স দেখালে ব্যক্তির **printsrv user** দিন (ড্যাশবোর্ড → Users)। এটা ড্যাশবোর্ডের
   `admin` **না**।
   - অ্যাকাউন্ট না থাকলে: **Create this printsrv user** টিক দিন, নতুন username আর password দিন,
     সাথে ড্যাশবোর্ড লগইন (`admin` + পাসওয়ার্ড)।
5. **Set up printers** ক্লিক করে **SUCCESS** আসা পর্যন্ত অপেক্ষা করুন। এরপর কী করতে হবে উইন্ডোই বলে দেবে।

**কোনো প্রিন্টারের vendor driver লাগলে** (যেমন Toshiba)? ধাপ ৫-এর আগে, IT-র PC-তে একবার: একই
প্রোগ্রামের **Printer drivers (admin)** ট্যাব:
1. ড্যাশবোর্ড লগইন।
2. প্রিন্টার বাছাই।
3. ড্রাইভার: এই PC-তে ইনস্টল করা, অথবা vendor-এর ড্রাইভার ফোল্ডার থেকে **Install from .inf …**।
4. Print-admin লগইন (`sudo /opt/printsrv/server/add-user.sh --printadmin <name>`)।
5. **Upload and link** ক্লিক।

অন্য PC-তে: একই ZIP (যেমন USB-তে), ধাপ ৩–৫। ইনস্টলার সার্ভার থেকে প্রিন্টারের বর্তমান তালিকা নেয়।
.exe ছাড়া: `setup-printers.bat`-এ right-click → **Run as administrator** (টেক্সট উইন্ডো)।

**Mac:**
1. Safari-তে খুলুন **https://printsrv.local:8631/pc-setup** (Mac-এ `.local` নাম লাগে;
   অথবা https://SERVER-IP:8631/pc-setup)। সার্টিফিকেটের সতর্কবার্তা এলে → **Show Details** →
   **visit this website**।
2. **Mac** অংশে **Copy** ক্লিক করুন।
3. **Terminal** খুলে paste করুন (⌘V), Enter চাপুন, Mac-এর পাসওয়ার্ড দিন → **SUCCESS**।
4. **System Settings → Printers & Scanners** থেকে প্রতিটা প্রিন্টারে টেস্ট পেজ প্রিন্ট করুন।

### ২.৩ যাচাই
- `check-printers.bat` চালান (admin লাগবে না) → **ALL OK** দেখাবে।
- Notepad থেকে একটা টেস্ট পেজ প্রিন্ট করুন।
- ড্যাশবোর্ডে: **Jobs**-এ জবটা দেখা যাবে, **Usage**-এ পেজ গোনা হবে।
- File Explorer-এ `S:` খুলুন (স্ক্যান ফোল্ডার)।
- Start menu → **printsrv** → **Printing problem - send report to IT**: রিপোর্টটা ড্যাশবোর্ডের
  **PC reports**-এ দেখা যাবে ([docs/print-reports.md](../../docs/print-reports.md))।
- ডেস্কটপের **Scan (printsrv)** আইকন: কপিয়ার পারলে PC থেকেই স্ক্যান ([docs/scanning.md](../../docs/scanning.md))।

### ২.৪ কোনো প্রিন্টার যোগ না হলে: হাতে যোগ করুন
সেটআপ নিজে প্রতিটি প্রিন্টার যোগ করে, আর Windows রাজি না হলে পরের পদ্ধতি চেষ্টা করে।
তবুও কোনো প্রিন্টার না হলে ওই ল্যাপটপে হাতে করুন (PowerShell **administrator হিসেবে**)।
ড্যাশবোর্ডের (Printers) প্রিন্টারের নাম ব্যবহার করুন, যেমন `EPSON-L805`।

**A — Windows-এর নিজের IPP ড্রাইভার (নতুন পদ্ধতি, আগে এটা):**
```
Add-Printer -Name "EPSON-L805 (printsrv)" -IppURL "http://SERVER-IP:631/printers/EPSON-L805"
```
অথবা: Settings → Bluetooth & devices → Printers & scanners → Add device → Add manually →
"Add a printer using an IP address or hostname" → Device type **IPP Device** →
`http://SERVER-IP:631/printers/EPSON-L805`।

**B — Windows-এর PostScript ড্রাইভার (পুরনো পদ্ধতি, A যদি বলে "The specified printer already exists"):**
```
Add-PrinterDriver -Name "Microsoft PS Class Driver"
Add-Printer -Name "EPSON-L805 (printsrv)" -DriverName "Microsoft PS Class Driver" -PortName "http://SERVER-IP:631/printers/EPSON-L805"
```
অথবা: Control Panel → Devices and Printers → Add a printer → "The printer that I want isn't listed" →
"Select a shared printer by name" → `http://SERVER-IP:631/printers/EPSON-L805` → Microsoft → **Microsoft PS Class Driver**।

**C — সার্ভার থেকে কোম্পানির ড্রাইভার** (শুধু যে প্রিন্টারে "driver from the server" দেওয়া):
Add a printer → "Select a shared printer by name" → `\\printsrv\TOSHIBA-STUDIO2329A`।

তিনটিই সার্ভারের মাধ্যমে প্রিন্ট করে (পাতা গোনা হয়)। পরে একটা টেস্ট পেজ প্রিন্ট করুন।
Windows যদি বলে নামটা আগেই আছে, পুরনোটা আগে মুছুন (Printers & scanners → প্রিন্টার → Remove)।
ড্যাশবোর্ডের **PC setup → "Add a printer by hand"** পেজে আপনার প্রিন্টারের নামসহ একই ধাপ আছে।

---

## পর্ব ৩ — নতুন ভার্সনে আপডেট

GitHub-এ পরিবর্তন push হওয়ার পর, সার্ভারে:
```bash
sudo /opt/printsrv/server/update.sh
```
PC-গুলোতে (শুধু Windows ফাইল বদলালে): ZIP আবার ডাউনলোড করে `printsrv-setup.exe` আবার চালান।
আবার চালানো সবসময় নিরাপদ।

## সমস্যা হলে কাজের কমান্ড
```bash
sudo systemctl status vcl-printdash cups smbd --no-pager
journalctl -u vcl-printdash -n 50 --no-pager
sudo tail -n 50 /var/log/cups/error_log
sudo ufw status
```
