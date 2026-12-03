//! printsrv-setup.exe - connects this Windows PC to the printsrv printers, and lets the IT person
//! put a printer's Windows driver on the server.
//!
//! Tab "Set up this PC":
//!   1. Checks: server reachable, current printer list from the server, drivers on the server, login.
//!   2. Asks for the printsrv username/password if this Windows user cannot log in.
//!   3. Sets everything up and tells the person what to do next.
//! Tab "Printer drivers (admin)":
//!   dashboard login -> printer -> driver (installed here, or from the vendor's .inf) ->
//!   print-admin login -> upload to \\server\print$, register, link to the printer.
//!
//! site.ini (server name/IP, dashboard certificate) comes in the dashboard's Windows setup ZIP.

#![windows_subsystem = "windows"]

mod admin;
mod drivers;
mod http;
mod setup;
mod win;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;

use admin::{DriverChoice, SharedApi};
use setup::{Checks, Config, Kind, Login, Msg, Reporter};

#[derive(Clone)]
enum DriverEntry {
    Local(String),
    Inf(PathBuf, String),
}

#[derive(Default)]
struct State {
    cfg: Option<Result<Config, String>>,
    checks: Checks,
    rx: Option<Receiver<Msg>>,
    log_text: [String; 2],
    busy: bool,
    done: bool,
    // admin tab
    api: SharedApi,
    printers: Vec<(String, String)>,
    driver_entries: Vec<DriverEntry>,
    local_drivers: Vec<String>,
    inf: Option<(PathBuf, Vec<String>)>,
}

#[derive(Default, NwgUi)]
pub struct App {
    #[nwg_resource(family: "Segoe UI", size: 26, weight: 700)]
    font_title: nwg::Font,

    #[nwg_resource(family: "Segoe UI", size: 17)]
    font: nwg::Font,

    #[nwg_resource(family: "Segoe UI", size: 18, weight: 700)]
    font_bold: nwg::Font,

    #[nwg_resource(family: "Consolas", size: 15)]
    font_log: nwg::Font,

    #[nwg_resource(title: "Choose the printer driver's .inf file (from the vendor's driver folder)",
        action: nwg::FileDialogAction::Open, filters: "Driver (*.inf)|All files (*.*)")]
    inf_dialog: nwg::FileDialog,

    #[nwg_control(size: (780, 720), center: true, title: "printsrv printer setup", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [App::exit], OnInit: [App::start])]
    window: nwg::Window,

    #[nwg_control(position: (6, 6), size: (768, 708), font: Some(&data.font))]
    tabs: nwg::TabsContainer,

    // ------------------------------------------------------------ tab 1: Set up this PC
    #[nwg_control(parent: tabs, text: "Set up this PC")]
    tab_setup: nwg::Tab,

    #[nwg_control(parent: tab_setup, text: "Set up the office printers on this PC", size: (730, 34), position: (12, 8), font: Some(&data.font_title), background_color: Some([255, 255, 255]))]
    title: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "Checking ...", size: (730, 22), position: (12, 44), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    info: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "", size: (730, 330), position: (12, 70), readonly: true, font: Some(&data.font_log),
        flags: "VISIBLE|VSCROLL|AUTOVSCROLL")]
    log: nwg::TextBox,

    #[nwg_control(parent: tab_setup, text: "", size: (730, 44), position: (12, 408), font: Some(&data.font_bold), background_color: Some([255, 255, 255]))]
    hint: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "printsrv username:", size: (150, 24), position: (12, 460), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    l_user: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "", size: (230, 26), position: (162, 457), font: Some(&data.font))]
    user: nwg::TextInput,

    #[nwg_control(parent: tab_setup, text: "Password:", size: (150, 24), position: (12, 494), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    l_pass: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "", size: (230, 26), position: (162, 491), font: Some(&data.font), password: Some('●'))]
    #[nwg_events(OnKeyEnter: [App::go])]
    pass: nwg::TextInput,

    #[nwg_control(parent: tab_setup, text: "The person's own printsrv login (dashboard, Users page). Asked once - Windows saves it.",
        size: (330, 60), position: (410, 460), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    l_help: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "Remove the old printsrv setup on this PC first (clean install)", size: (730, 26), position: (12, 532), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    clean: nwg::CheckBox,

    #[nwg_control(parent: tab_setup, text: "Set up printers", size: (200, 40), position: (12, 572), font: Some(&data.font_bold))]
    #[nwg_events(OnButtonClick: [App::go])]
    go_btn: nwg::Button,

    #[nwg_control(parent: tab_setup, text: "Close", size: (120, 40), position: (622, 572), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::exit])]
    close_btn: nwg::Button,

    // ------------------------------------------------------------ tab 2: Printer drivers (admin)
    #[nwg_control(parent: tabs, text: "Printer drivers (admin)")]
    tab_admin: nwg::Tab,

    #[nwg_control(parent: tab_admin, text: "Put a printer's Windows driver on the server", size: (730, 34), position: (12, 8), font: Some(&data.font_title), background_color: Some([255, 255, 255]))]
    a_title: nwg::Label,

    #[nwg_control(parent: tab_admin, text: "For the IT person, once per printer. Logins: the dashboard login (e.g. admin) and a \
        print-admin account (dashboard > Users, badge 'print admin'). Then every PC gets the driver with 'Set up this PC'.",
        size: (730, 44), position: (12, 44), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    a_note: nwg::Label,

    #[nwg_control(parent: tab_admin, text: "1. Dashboard login:", size: (170, 24), position: (12, 98), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    a_l1: nwg::Label,
    #[nwg_control(parent: tab_admin, text: "admin", size: (150, 26), position: (185, 95), font: Some(&data.font))]
    a_user: nwg::TextInput,
    #[nwg_control(parent: tab_admin, text: "", size: (150, 26), position: (345, 95), font: Some(&data.font), password: Some('●'))]
    #[nwg_events(OnKeyEnter: [App::admin_login])]
    a_pass: nwg::TextInput,
    #[nwg_control(parent: tab_admin, text: "Log in", size: (120, 30), position: (505, 93), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::admin_login])]
    a_login_btn: nwg::Button,

    #[nwg_control(parent: tab_admin, text: "2. Printer:", size: (170, 24), position: (12, 140), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    a_l2: nwg::Label,
    #[nwg_control(parent: tab_admin, size: (555, 30), position: (185, 136), font: Some(&data.font))]
    #[nwg_events(OnComboxBoxSelection: [App::printer_chosen])]
    a_printer: nwg::ComboBox<String>,

    #[nwg_control(parent: tab_admin, text: "3. Driver:", size: (170, 24), position: (12, 182), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    a_l3: nwg::Label,
    #[nwg_control(parent: tab_admin, size: (385, 30), position: (185, 178), font: Some(&data.font))]
    a_driver: nwg::ComboBox<String>,
    #[nwg_control(parent: tab_admin, text: "Install from .inf ...", size: (160, 30), position: (580, 178), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::pick_inf])]
    a_inf_btn: nwg::Button,

    #[nwg_control(parent: tab_admin, text: "4. Print-admin login:", size: (170, 24), position: (12, 224), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    a_l4: nwg::Label,
    #[nwg_control(parent: tab_admin, text: "", size: (150, 26), position: (185, 221), font: Some(&data.font))]
    pa_user: nwg::TextInput,
    #[nwg_control(parent: tab_admin, text: "", size: (150, 26), position: (345, 221), font: Some(&data.font), password: Some('●'))]
    pa_pass: nwg::TextInput,
    #[nwg_control(parent: tab_admin, text: "only needed to upload a new driver", size: (240, 24), position: (505, 224), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    a_l4b: nwg::Label,

    #[nwg_control(parent: tab_admin, text: "5. Upload and link", size: (240, 40), position: (12, 262), font: Some(&data.font_bold))]
    #[nwg_events(OnButtonClick: [App::admin_go])]
    a_go_btn: nwg::Button,
    #[nwg_control(parent: tab_admin, text: "Use Windows' own IPP driver instead", size: (300, 40), position: (265, 262), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::admin_ipp])]
    a_ipp_btn: nwg::Button,

    #[nwg_control(parent: tab_admin, text: "", size: (730, 340), position: (12, 314), readonly: true, font: Some(&data.font_log),
        flags: "VISIBLE|VSCROLL|AUTOVSCROLL")]
    a_log: nwg::TextBox,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::on_notice])]
    notice: nwg::Notice,

    state: RefCell<State>,
}

impl App {
    fn start(&self) {
        self.show_login(false);
        self.set_admin_enabled(false);
        self.state.borrow_mut().api = Arc::new(Mutex::new(None));
        self.state.borrow_mut().cfg = Some(setup::load_config());
        self.append(1, "Step 1: type the dashboard password and click Log in.");
        if std::env::args().any(|a| a == "--admin") {
            self.tabs.set_selected_tab(1);
            self.a_pass.set_focus();
        }
        self.run_checks();
    }

    // ---------------------------------------------------------------- helpers

    fn new_job(&self) -> Option<(std::sync::mpsc::Sender<Msg>, nwg::NoticeSender)> {
        let mut st = self.state.borrow_mut();
        if st.busy {
            return None;
        }
        let (tx, rx) = channel();
        st.rx = Some(rx);
        st.busy = true;
        Some((tx, self.notice.sender()))
    }

    fn cfg(&self) -> Option<Config> {
        match self.state.borrow().cfg.clone() {
            Some(Ok(c)) => Some(c),
            _ => None,
        }
    }

    fn target(&self) -> String {
        let st = self.state.borrow();
        if !st.checks.target.is_empty() {
            return st.checks.target.clone();
        }
        match &st.cfg {
            Some(Ok(c)) => c.server.clone(),
            _ => "printsrv".into(),
        }
    }

    fn append(&self, pane: usize, line: &str) {
        let text = {
            let mut st = self.state.borrow_mut();
            st.log_text[pane].push_str(line);
            st.log_text[pane].push_str("\r\n");
            st.log_text[pane].clone()
        };
        let tb = if pane == 0 { &self.log } else { &self.a_log };
        tb.set_text(&text);
        tb.scroll_lastline();
    }

    fn set_login_enabled(&self, on: bool) {
        self.user.set_enabled(on);
        self.pass.set_enabled(on);
    }

    /// The login boxes are shown only when the server wants a login from this PC.
    fn show_login(&self, on: bool) {
        for l in [&self.l_user, &self.l_pass, &self.l_help] {
            l.set_visible(on);
        }
        self.user.set_visible(on);
        self.pass.set_visible(on);
        self.set_login_enabled(on);
    }

    fn set_admin_enabled(&self, on: bool) {
        self.a_printer.set_enabled(on);
        self.a_driver.set_enabled(on);
        self.a_inf_btn.set_enabled(on);
        self.pa_user.set_enabled(on);
        self.pa_pass.set_enabled(on);
        self.a_go_btn.set_enabled(on);
        self.a_ipp_btn.set_enabled(on);
    }

    // ---------------------------------------------------------------- tab 1

    fn run_checks(&self) {
        let Some((tx, notice)) = self.new_job() else { return };
        let cfg = self.state.borrow().cfg.clone().unwrap();
        self.go_btn.set_enabled(false);
        self.hint.set_text("Checking the server ...");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, None);
            let (c, cfg) = setup::run_checks(&cfg, &mut r);
            r.send(Msg::Checked(c, cfg));
        });
    }

    fn go(&self) {
        let (busy, done, ok) = {
            let st = self.state.borrow();
            (st.busy, st.done, st.checks.ok)
        };
        if busy {
            return;
        }
        if done {
            self.exit();
            return;
        }
        if !ok {
            self.append(0, "");
            self.run_checks(); // "Retry"
            return;
        }
        let login_ok = self.state.borrow().checks.login_ok;
        let login = if login_ok {
            None
        } else {
            let user = self.user.text().trim().to_string();
            let pass = self.pass.text();
            if user.is_empty() || pass.is_empty() {
                self.hint.set_text("Please type the printsrv username and password first.");
                self.user.set_focus();
                return;
            }
            Some(Login { user, pass })
        };
        let clean = self.clean.check_state() == nwg::CheckBoxState::Checked;
        let Some(cfg) = self.cfg() else { return };
        let checks = self.state.borrow().checks.clone();
        let Some((tx, notice)) = self.new_job() else { return };
        self.set_login_enabled(false);
        self.clean.set_enabled(false);
        self.go_btn.set_enabled(false);
        self.close_btn.set_enabled(false);
        self.hint.set_text("Setting up - this takes 1 to 3 minutes. Please do not close this window.");
        self.append(0, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, setup::open_log());
            setup::run_setup(&cfg, &checks, login, clean, &mut r);
        });
    }

    fn after_checks(&self, c: Checks, cfg: Option<Config>) {
        {
            let mut st = self.state.borrow_mut();
            st.busy = false;
            st.checks = c.clone();
            if let Some(cfg) = cfg {
                st.cfg = Some(Ok(cfg));
            }
        }
        if !c.summary.is_empty() {
            self.info.set_text(&c.summary);
        }
        self.go_btn.set_enabled(true);
        if !c.ok {
            self.go_btn.set_text("Retry");
            self.hint.set_text("The setup cannot start yet - see the lines marked ✖ and what to do.");
            return;
        }
        self.go_btn.set_text("Set up printers");
        if c.unfinished {
            self.clean.set_check_state(nwg::CheckBoxState::Checked);
        }
        if c.login_ok {
            self.show_login(false);
            self.hint.set_text("Everything is ready. Click \"Set up printers\".");
            self.go_btn.set_focus();
        } else {
            self.show_login(true);
            self.hint.set_text("Type the printsrv username and password, then click \"Set up printers\".");
            self.user.set_focus();
        }
    }

    fn finished(&self, failures: u32) {
        {
            let mut st = self.state.borrow_mut();
            st.busy = false;
            st.done = true;
        }
        self.close_btn.set_enabled(true);
        self.go_btn.set_enabled(true);
        self.go_btn.set_text("Done");
        self.append(0, "");
        if failures == 0 {
            self.hint.set_text("SUCCESS - the printers are set up.");
            self.append(0, "WHAT TO DO NOW");
            self.append(0, "  1. Print a test page: Settings > Bluetooth & devices > Printers &");
            self.append(0, "     scanners > (a printer) > Printer properties > Print Test Page.");
            self.append(0, "  2. Sign out of Windows and in again: drive S: = scan folder.");
            self.append(0, "  3. Other people on this PC just sign in - printers come by themselves.");
            self.append(0, "  4. Problems later? Run check-printers.bat or this program again.");
        } else {
            self.hint.set_text(&format!("Finished with {failures} problem(s) - see the lines marked ✖ and what to do."));
            self.append(0, "WHAT TO DO NOW");
            self.append(0, "  1. Read the lines marked ✖ above: each one says what to do.");
            self.append(0, "  2. Then start this program again - it checks everything again.");
            self.append(0, "  3. Still not working? Tick \"Remove the old printsrv setup first\"");
            self.append(0, "     and run it again, or send a photo of this window and the log");
            self.append(0, &format!("     ({}) to the IT person.", setup::LOG_DIR));
        }
    }

    // ---------------------------------------------------------------- tab 2

    fn admin_login(&self) {
        let user = self.a_user.text().trim().to_string();
        let pass = self.a_pass.text();
        if user.is_empty() || pass.is_empty() {
            self.append(1, "   ! type the dashboard username and password first");
            return;
        }
        let cfg = self.cfg().unwrap_or_else(|| setup::load_config().unwrap());
        let host = self.target();
        let shared = self.state.borrow().api.clone();
        let Some((tx, notice)) = self.new_job() else { return };
        self.a_login_btn.set_enabled(false);
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, setup::open_admin_log());
            r.pane = 1;
            admin::login(&cfg, &host, &user, &pass, &shared, &mut r);
        });
    }

    fn admin_ready(&self, printers: Vec<(String, String)>, local: Vec<String>) {
        {
            let mut st = self.state.borrow_mut();
            st.busy = false;
            st.printers = printers.clone();
            st.local_drivers = local;
        }
        self.a_login_btn.set_enabled(true);
        self.a_pass.set_text("");
        let prev = self.a_printer.selection();
        self.a_printer.set_collection(printers.into_iter().map(|p| p.1).collect());
        self.fill_drivers();
        self.set_admin_enabled(true);
        if let Some(i) = prev {
            self.a_printer.set_selection(Some(i));
            self.printer_chosen();
        }
    }

    fn fill_drivers(&self) {
        let mut entries: Vec<DriverEntry> = vec![];
        let mut texts: Vec<String> = vec![];
        {
            let st = self.state.borrow();
            if let Some((inf, models)) = &st.inf {
                for m in models {
                    entries.push(DriverEntry::Inf(inf.clone(), m.clone()));
                    texts.push(format!("[install from .inf] {m}"));
                }
            }
            for d in &st.local_drivers {
                entries.push(DriverEntry::Local(d.clone()));
                texts.push(d.clone());
            }
        }
        if texts.is_empty() {
            texts.push("(no printer driver installed on this PC - use 'Install from .inf')".into());
        }
        self.state.borrow_mut().driver_entries = entries;
        self.a_driver.set_collection(texts);
    }

    fn printer_chosen(&self) {
        let Some(i) = self.a_printer.selection() else { return };
        let (name, names) = {
            let st = self.state.borrow();
            let name = st.printers.get(i).map(|p| p.0.clone()).unwrap_or_default();
            let names: Vec<String> = st
                .driver_entries
                .iter()
                .map(|e| match e {
                    DriverEntry::Local(n) | DriverEntry::Inf(_, n) => n.clone(),
                })
                .collect();
            (name, names)
        };
        if !names.is_empty() {
            self.a_driver.set_selection(Some(drivers::best_match(&name, &names)));
        }
    }

    fn pick_inf(&self) {
        if !self.inf_dialog.run(Some(&self.window)) {
            return;
        }
        let Ok(path) = self.inf_dialog.get_selected_item() else { return };
        let path = PathBuf::from(path);
        let models = drivers::inf_models(&path);
        if models.is_empty() {
            self.append(1, &format!("   ✖ no printer models found in {}", path.display()));
            self.append(1, "     Choose the .inf of the vendor's 64-bit PCL/PS driver (not a V4 driver).");
            return;
        }
        self.append(1, &format!("   ✔ {} model(s) in {}", models.len(), path.display()));
        self.state.borrow_mut().inf = Some((path, models));
        self.fill_drivers();
        self.printer_chosen();
    }

    fn admin_go(&self) {
        let Some(pi) = self.a_printer.selection() else {
            self.append(1, "   ! choose the printer (step 2)");
            return;
        };
        let Some(di) = self.a_driver.selection() else {
            self.append(1, "   ! choose the driver (step 3)");
            return;
        };
        let (printer, entry) = {
            let st = self.state.borrow();
            (st.printers.get(pi).map(|p| p.0.clone()), st.driver_entries.get(di).cloned())
        };
        let (Some(printer), Some(entry)) = (printer, entry) else {
            self.append(1, "   ! no driver to choose: click 'Install from .inf ...' first");
            return;
        };
        let choice = match entry {
            DriverEntry::Local(n) => DriverChoice::Local(n),
            DriverEntry::Inf(p, m) => DriverChoice::Inf(p, m),
        };
        let Some(cfg) = self.cfg() else { return };
        let target = self.target();
        let (u, p) = (self.pa_user.text().trim().to_string(), self.pa_pass.text());
        let shared = self.state.borrow().api.clone();
        let Some((tx, notice)) = self.new_job() else { return };
        self.set_admin_enabled(false);
        self.append(1, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, setup::open_admin_log());
            r.pane = 1;
            admin::upload_and_link(&cfg, &target, &printer, choice, &u, &p, &shared, &mut r);
        });
    }

    fn admin_ipp(&self) {
        let Some(pi) = self.a_printer.selection() else {
            self.append(1, "   ! choose the printer (step 2)");
            return;
        };
        let Some(printer) = self.state.borrow().printers.get(pi).map(|p| p.0.clone()) else { return };
        let shared = self.state.borrow().api.clone();
        let Some((tx, notice)) = self.new_job() else { return };
        self.set_admin_enabled(false);
        self.append(1, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, setup::open_admin_log());
            r.pane = 1;
            admin::use_ipp(&printer, &shared, &mut r);
        });
    }

    fn admin_done(&self, ok: bool) {
        self.state.borrow_mut().busy = false;
        self.a_login_btn.set_enabled(true);
        let logged_in = self.state.borrow().api.lock().map(|a| a.is_some()).unwrap_or(false);
        self.set_admin_enabled(logged_in);
        if ok && logged_in {
            // show the new state of the printers, and let tab 1 use the new driver
            let shared = self.state.borrow().api.clone();
            if let Some((tx, notice)) = self.new_job() {
                std::thread::spawn(move || {
                    let mut r = Reporter::new(tx, notice, None);
                    r.pane = 1;
                    admin::refresh(&shared, &mut r);
                });
            }
            let mut st = self.state.borrow_mut();
            if !st.done {
                st.checks.ok = false; // tab 1: "Retry" fetches the new printer list
            }
        }
        if ok && !self.state.borrow().done {
            self.go_btn.set_text("Retry");
            self.hint.set_text("The printers changed on the server: click Retry to check again.");
        }
    }

    // ---------------------------------------------------------------- messages from the workers

    fn on_notice(&self) {
        let msgs: Vec<Msg> = {
            let st = self.state.borrow();
            match &st.rx {
                Some(rx) => rx.try_iter().collect(),
                None => vec![],
            }
        };
        for m in msgs {
            match m {
                Msg::Line(pane, k, t) => {
                    let line = match k {
                        Kind::Step => format!("\r\n▶ {t}"),
                        Kind::Ok => format!("   ✔ {t}"),
                        Kind::Warn => format!("   ! {t}"),
                        Kind::Fail => format!("   ✖ {t}"),
                        Kind::Info => format!("     {t}"),
                    };
                    self.append(pane as usize, &line);
                }
                Msg::Checked(c, cfg) => self.after_checks(c, cfg),
                Msg::LoginRefused(why) => {
                    {
                        let mut st = self.state.borrow_mut();
                        st.busy = false;
                        st.checks.login_ok = false;
                    }
                    self.show_login(true);
                    self.clean.set_enabled(true);
                    self.go_btn.set_enabled(true);
                    self.close_btn.set_enabled(true);
                    self.pass.set_text("");
                    self.hint.set_text(&format!("Login refused: {why}. Type the printsrv username and password again."));
                    self.user.set_focus();
                }
                Msg::Finished(failures) => self.finished(failures),
                Msg::AdminReady(p, d) => self.admin_ready(p, d),
                Msg::AdminDone(ok) => self.admin_done(ok),
            }
        }
    }

    fn exit(&self) {
        let busy = self.state.borrow().busy && !self.state.borrow().done;
        if busy {
            // A setup half-way is cleaned up by the next run (unfinished flag) - but say so.
            let p = nwg::MessageParams {
                title: "printsrv setup",
                content: "Still working. Close anyway?\r\n(Run it again later - it cleans up.)",
                buttons: nwg::MessageButtons::YesNo,
                icons: nwg::MessageIcons::Warning,
            };
            if nwg::modal_message(&self.window, &p) != nwg::MessageChoice::Yes {
                return;
            }
        }
        nwg::stop_thread_dispatch();
    }
}

fn main() {
    nwg::init().expect("Failed to init Native Windows GUI");
    let mut font = nwg::Font::default();
    let _ = nwg::Font::builder().family("Segoe UI").size(17).build(&mut font);
    let _ = nwg::Font::set_global_default(Some(font));
    let _app = App::build_ui(Default::default()).expect("Failed to build UI");
    nwg::dispatch_thread_events();
}
