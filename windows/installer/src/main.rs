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
mod cleanup;
mod direct;
mod drivers;
mod http;
mod scan;
mod setup;
mod theme;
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

/// Install guide (server + PCs + drivers + troubleshooting) and the step-by-step setup guides.
const GUIDES_URL: &str = "https://github.com/mimnets/open-source-print-server#readme";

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
    log_text: [String; 3], // 0 = Set up this PC, 1 = Printer drivers, 2 = Scan folders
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
    #[nwg_resource(family: "Segoe UI Semibold", size: 30, weight: 600)]
    font_title: nwg::Font,

    #[nwg_resource(family: "Segoe UI", size: 18)]
    font: nwg::Font,

    #[nwg_resource(family: "Segoe UI Semibold", size: 18, weight: 600)]
    font_bold: nwg::Font,

    #[nwg_resource(family: "Consolas", size: 16)]
    font_log: nwg::Font,

    #[nwg_resource(title: "Choose the printer driver's .inf file (from the vendor's driver folder)",
        action: nwg::FileDialogAction::Open, filters: "Driver (*.inf)|All files (*.*)")]
    inf_dialog: nwg::FileDialog,

    #[nwg_control(size: (860, 780), center: true, title: "printsrv printer setup", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [App::exit], OnInit: [App::start])]
    window: nwg::Window,

    #[nwg_control(position: (6, 6), size: (848, 768), font: Some(&data.font_bold))]
    tabs: nwg::TabsContainer,

    // ------------------------------------------------------------ tab 1: Set up this PC
    #[nwg_control(parent: tabs, text: "Set up this PC")]
    tab_setup: nwg::Tab,

    #[nwg_control(parent: tab_setup, text: "Set up the office printers on this PC", size: (810, 34), position: (12, 8), font: Some(&data.font_title), background_color: Some([255, 255, 255]))]
    title: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "Checking ...", size: (810, 22), position: (12, 44), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    info: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "", size: (810, 302), position: (12, 70), readonly: true, font: Some(&data.font_log),
        flags: "VISIBLE|VSCROLL|AUTOVSCROLL")]
    log: nwg::TextBox,

    #[nwg_control(parent: tab_setup, text: "", size: (810, 44), position: (12, 378), font: Some(&data.font_bold), background_color: Some([255, 255, 255]))]
    hint: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "printsrv username:", size: (150, 24), position: (12, 428), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    l_user: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "", size: (230, 26), position: (162, 425), font: Some(&data.font))]
    user: nwg::TextInput,

    #[nwg_control(parent: tab_setup, text: "Password:", size: (150, 24), position: (12, 462), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    l_pass: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "", size: (230, 26), position: (162, 459), font: Some(&data.font), password: Some('●'))]
    #[nwg_events(OnKeyEnter: [App::go])]
    pass: nwg::TextInput,

    #[nwg_control(parent: tab_setup, text: "The person's own PRINTING account (dashboard > Users) - not the dashboard 'admin'. Asked once - Windows saves it.",
        size: (410, 60), position: (410, 425), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    l_help: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "No account yet? Create this printsrv user now (or give it this new password) - needs the dashboard login:",
        size: (810, 26), position: (12, 494), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    #[nwg_events(OnButtonClick: [App::create_toggled])]
    create_chk: nwg::CheckBox,

    #[nwg_control(parent: tab_setup, text: "Dashboard login:", size: (150, 24), position: (32, 526), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    l_dash: nwg::Label,

    #[nwg_control(parent: tab_setup, text: "admin", size: (150, 26), position: (182, 523), font: Some(&data.font))]
    d_user: nwg::TextInput,

    #[nwg_control(parent: tab_setup, text: "", size: (180, 26), position: (342, 523), font: Some(&data.font), password: Some('●'))]
    #[nwg_events(OnKeyEnter: [App::go])]
    d_pass: nwg::TextInput,

    #[nwg_control(parent: tab_setup, text: "Remove the old printers listed above that print past the server (after setup works)",
        size: (810, 26), position: (12, 562), font: Some(&data.font), background_color: Some([255, 255, 255]), check_state: nwg::CheckBoxState::Checked)]
    direct_chk: nwg::CheckBox,

    #[nwg_control(parent: tab_setup, text: "Remove the old printsrv setup on this PC first (clean install)", size: (440, 26), position: (12, 592), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    clean: nwg::CheckBox,

    #[nwg_control(parent: tab_setup, text: "Reset printing preferences (server defaults)", size: (362, 26), position: (460, 592), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    reset_chk: nwg::CheckBox,

    #[nwg_control(parent: tab_setup, text: "Set up printers", size: (170, 40), position: (12, 630), font: Some(&data.font_bold))]
    #[nwg_events(OnButtonClick: [App::go])]
    go_btn: nwg::Button,

    #[nwg_control(parent: tab_setup, text: "Check drivers again", size: (180, 40), position: (192, 630), font: Some(&data.font), enabled: false)]
    #[nwg_events(OnButtonClick: [App::recheck])]
    recheck_btn: nwg::Button,

    // only on a PC that already has the printsrv printers
    #[nwg_control(parent: tab_setup, text: "Scanner setup / fix", size: (180, 40), position: (382, 630), font: Some(&data.font_bold), flags: "NONE")]
    #[nwg_events(OnButtonClick: [App::scanner_setup])]
    scanner_btn: nwg::Button,

    #[nwg_control(parent: tab_setup, text: "Setup guides (web)", size: (150, 40), position: (572, 630), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::open_guides])]
    guides_btn: nwg::Button,

    #[nwg_control(parent: tab_setup, text: "Close", size: (90, 40), position: (732, 630), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::exit])]
    close_btn: nwg::Button,

    #[nwg_control(parent: tab_setup, size: (250, 30), position: (12, 682), font: Some(&data.font))]
    prefs_printer: nwg::ComboBox<String>,

    #[nwg_control(parent: tab_setup, text: "Printing preferences...", size: (190, 32), position: (272, 681), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::open_prefs])]
    prefs_btn: nwg::Button,

    #[nwg_control(parent: tab_setup, text: "Set as default", size: (140, 32), position: (472, 681), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::make_default])]
    default_btn: nwg::Button,

    #[nwg_control(parent: tab_setup, text: "Remove old printers...", size: (200, 32), position: (622, 681), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::remove_old])]
    old_btn: nwg::Button,

    // shown instead of the log while old printers are ticked; one click ticks, another unticks
    #[nwg_control(parent: tab_setup, size: (810, 302), position: (12, 70), font: Some(&data.font),
        flags: "MULTI_SELECT")]
    old_list: nwg::ListBox<String>,

    // ------------------------------------------------------------ tab 2: Scan folders
    #[nwg_control(parent: tabs, text: "Scan folders")]
    tab_scan: nwg::Tab,

    #[nwg_control(parent: tab_scan, text: "Scan folders - where the copiers' scans arrive", size: (810, 34), position: (12, 8),
        font: Some(&data.font_title), background_color: Some([255, 255, 255]))]
    s_title: nwg::Label,

    #[nwg_control(parent: tab_scan, text: "Copiers scan into the server's 'scan' folder, one folder per copier. On this PC that is drive S:. Check the folders, connect S: and see what to type into the copier.",
        size: (810, 44), position: (12, 44), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    s_note: nwg::Label,

    #[nwg_control(parent: tab_scan, text: "Check scan folders", size: (200, 36), position: (12, 96), font: Some(&data.font_bold))]
    #[nwg_events(OnButtonClick: [App::scan_check])]
    s_check_btn: nwg::Button,

    #[nwg_control(parent: tab_scan, text: "Connect drive S: now", size: (200, 36), position: (222, 96), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::scan_map])]
    s_map_btn: nwg::Button,

    #[nwg_control(parent: tab_scan, text: "Open S:", size: (140, 36), position: (432, 96), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::scan_open])]
    s_open_btn: nwg::Button,

    #[nwg_control(parent: tab_scan, size: (300, 30), position: (12, 144), font: Some(&data.font))]
    s_folder: nwg::ComboBox<String>,

    #[nwg_control(parent: tab_scan, text: "Open this folder", size: (180, 32), position: (322, 143), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::scan_open_folder])]
    s_open_folder_btn: nwg::Button,

    #[nwg_control(parent: tab_scan, text: "", size: (810, 526), position: (12, 188), readonly: true, font: Some(&data.font_log),
        flags: "VISIBLE|VSCROLL|AUTOVSCROLL")]
    s_log: nwg::TextBox,

    // ------------------------------------------------------------ tab 3: Printer drivers (admin)
    #[nwg_control(parent: tabs, text: "Printer drivers (admin)")]
    tab_admin: nwg::Tab,

    #[nwg_control(parent: tab_admin, text: "Put a printer's Windows driver on the server", size: (810, 34), position: (12, 8), font: Some(&data.font_title), background_color: Some([255, 255, 255]))]
    a_title: nwg::Label,

    #[nwg_control(parent: tab_admin, text: "For the IT person, once per printer. Logins: the dashboard login (e.g. admin) and a \
        print-admin account (dashboard > Users, badge 'print admin'). Then every PC gets the driver with 'Set up this PC'.",
        size: (810, 44), position: (12, 44), font: Some(&data.font), background_color: Some([255, 255, 255]))]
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
    #[nwg_control(parent: tab_admin, size: (635, 30), position: (185, 136), font: Some(&data.font))]
    #[nwg_events(OnComboxBoxSelection: [App::printer_chosen])]
    a_printer: nwg::ComboBox<String>,

    #[nwg_control(parent: tab_admin, text: "3. Driver:", size: (170, 24), position: (12, 182), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    a_l3: nwg::Label,
    #[nwg_control(parent: tab_admin, size: (465, 30), position: (185, 178), font: Some(&data.font))]
    a_driver: nwg::ComboBox<String>,
    #[nwg_control(parent: tab_admin, text: "Install from .inf ...", size: (160, 30), position: (660, 178), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::pick_inf])]
    a_inf_btn: nwg::Button,

    #[nwg_control(parent: tab_admin, text: "4. Print-admin login:", size: (170, 24), position: (12, 224), font: Some(&data.font), background_color: Some([255, 255, 255]))]
    a_l4: nwg::Label,
    #[nwg_control(parent: tab_admin, text: "", size: (150, 26), position: (185, 221), font: Some(&data.font))]
    pa_user: nwg::TextInput,
    #[nwg_control(parent: tab_admin, text: "", size: (150, 26), position: (345, 221), font: Some(&data.font), password: Some('●'))]
    pa_pass: nwg::TextInput,
    #[nwg_control(parent: tab_admin, text: "also set A4 as the default paper", size: (317, 26), position: (505, 221), font: Some(&data.font),
        background_color: Some([255, 255, 255]), check_state: nwg::CheckBoxState::Checked)]
    a_a4: nwg::CheckBox,

    #[nwg_control(parent: tab_admin, text: "5. Upload and link", size: (200, 40), position: (12, 262), font: Some(&data.font_bold))]
    #[nwg_events(OnButtonClick: [App::admin_go])]
    a_go_btn: nwg::Button,
    #[nwg_control(parent: tab_admin, text: "Printing defaults...", size: (190, 40), position: (222, 262), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::admin_defaults])]
    a_defaults_btn: nwg::Button,
    #[nwg_control(parent: tab_admin, text: "Use Windows' IPP driver", size: (225, 40), position: (422, 262), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::admin_ipp])]
    a_ipp_btn: nwg::Button,
    #[nwg_control(parent: tab_admin, text: "Guides (web)", size: (165, 40), position: (657, 262), font: Some(&data.font))]
    #[nwg_events(OnButtonClick: [App::open_guides])]
    a_guides_btn: nwg::Button,

    #[nwg_control(parent: tab_admin, text: "", size: (810, 400), position: (12, 314), readonly: true, font: Some(&data.font_log),
        flags: "VISIBLE|VSCROLL|AUTOVSCROLL")]
    a_log: nwg::TextBox,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::on_notice])]
    notice: nwg::Notice,

    state: RefCell<State>,
    theme: theme::Theme,
    color_handlers: RefCell<Vec<nwg::RawEventHandler>>,
}

impl App {
    fn start(&self) {
        self.theme.set_accent(&[&self.title.handle, &self.s_title.handle, &self.a_title.handle]);
        self.theme.set_status_control(&self.hint.handle);
        for (i, tab) in [&self.tab_setup, &self.tab_scan, &self.tab_admin].iter().enumerate() {
            if let Some(h) = self.theme.bind(&tab.handle, 0x1_0000 + i) {
                self.color_handlers.borrow_mut().push(h);
            }
        }
        self.show_login(false);
        self.direct_chk.set_visible(false);
        self.set_admin_enabled(false);
        self.state.borrow_mut().api = Arc::new(Mutex::new(None));
        self.state.borrow_mut().cfg = Some(setup::load_config());
        self.append(1, "Step 1: type the dashboard password and click Log in.");
        self.append(2, "Click 'Check scan folders' (after 'Set up this PC', which saves the login).");
        if std::env::args().any(|a| a == "--scan") {
            self.tabs.set_selected_tab(1);
        }
        if std::env::args().any(|a| a == "--admin") {
            self.tabs.set_selected_tab(2);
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
        let tb = match pane {
            0 => &self.log,
            1 => &self.a_log,
            _ => &self.s_log,
        };
        tb.set_text(&text);
        tb.scroll_lastline();
    }

    /// The status line under the log: green for success, red for problems, amber while working.
    fn say(&self, text: &str) {
        let t = text.to_lowercase();
        let color = if t.starts_with("success") {
            theme::GOOD
        } else if ["problem", "cannot", "refused", "wrong", "'admin' is", "please type", "to create the user"]
            .iter()
            .any(|w| t.contains(w))
        {
            theme::BAD
        } else if t.starts_with("setting up") || t.starts_with("checking") {
            theme::BUSY
        } else {
            theme::ACCENT
        };
        self.theme.set_status_color(color);
        self.hint.set_text(text);
    }

    fn set_login_enabled(&self, on: bool) {
        self.user.set_enabled(on);
        self.pass.set_enabled(on);
        self.create_chk.set_enabled(on);
        self.d_user.set_enabled(on);
        self.d_pass.set_enabled(on);
    }

    fn creating(&self) -> bool {
        self.create_chk.check_state() == nwg::CheckBoxState::Checked
    }

    /// "Create this user": the dashboard login boxes appear only when it is ticked.
    fn create_toggled(&self) {
        let on = self.creating() && self.create_chk.visible();
        self.l_dash.set_visible(on);
        self.d_user.set_visible(on);
        self.d_pass.set_visible(on);
        if on {
            self.l_user.set_text("New username:");
            self.l_pass.set_text("New password:");
            self.say("Type the new user's name and password, and the dashboard password, then click \"Set up printers\".");
            if self.user.text().trim().is_empty() { self.user.set_focus() } else { self.d_pass.set_focus() }
        } else {
            self.l_user.set_text("printsrv username:");
            self.l_pass.set_text("Password:");
        }
    }

    /// The login boxes are shown only when the server wants a login from this PC.
    fn show_login(&self, on: bool) {
        for l in [&self.l_user, &self.l_pass, &self.l_help] {
            l.set_visible(on);
        }
        self.user.set_visible(on);
        self.pass.set_visible(on);
        self.create_chk.set_visible(on);
        self.set_login_enabled(on);
        self.create_toggled();
    }

    fn set_admin_enabled(&self, on: bool) {
        self.a_printer.set_enabled(on);
        self.a_driver.set_enabled(on);
        self.a_inf_btn.set_enabled(on);
        self.pa_user.set_enabled(on);
        self.pa_pass.set_enabled(on);
        self.a_a4.set_enabled(on);
        self.a_go_btn.set_enabled(on);
        self.a_ipp_btn.set_enabled(on);
        self.a_defaults_btn.set_enabled(on);
    }

    // ---------------------------------------------------------------- tab 1

    fn run_checks(&self) {
        let Some((tx, notice)) = self.new_job() else { return };
        let cfg = self.state.borrow().cfg.clone().unwrap();
        self.go_btn.set_enabled(false);
        self.say("Checking the server ...");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, None);
            let (c, cfg) = setup::run_checks(&cfg, &mut r);
            r.send(Msg::Checked(c, cfg));
        });
    }

    /// The login typed in the window: Some(None) = not needed, None = something is missing (said so).
    fn typed_login(&self) -> Option<Option<Login>> {
        let login_ok = {
            let st = self.state.borrow();
            st.checks.login_ok || st.done
        };
        if login_ok {
            return Some(None);
        }
        let user = self.user.text().trim().to_lowercase();
        let pass = self.pass.text();
        if user.is_empty() || pass.is_empty() {
            if self.creating() {
                self.say("Type a name for the NEW printsrv user (e.g. rahim) and its new password -                         then the dashboard login (admin) and its password.");
            } else {
                self.say("Please type the printsrv username and password first.");
            }
            self.user.set_focus();
            return None;
        }
        if user == "admin" {
            self.say("'admin' is the dashboard login, not a printing account. Type the person's \
                printsrv user - or tick 'Create this printsrv user' to make one.");
            self.user.set_focus();
            return None;
        }
        let create = if self.creating() {
            let (du, dp) = (self.d_user.text().trim().to_string(), self.d_pass.text());
            if du.is_empty() || dp.is_empty() {
                self.say("To create the user, type the dashboard login (e.g. admin) and its password.");
                self.d_pass.set_focus();
                return None;
            }
            Some((du, dp))
        } else {
            None
        };
        Some(Some(Login { user, pass, create }))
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
        let Some(login) = self.typed_login() else { return };
        let clean = self.clean.check_state() == nwg::CheckBoxState::Checked;
        let reset_prefs = self.reset_chk.check_state() == nwg::CheckBoxState::Checked;
        let remove_direct = self.direct_chk.visible() && self.direct_chk.check_state() == nwg::CheckBoxState::Checked;
        let Some(cfg) = self.cfg() else { return };
        let checks = self.state.borrow().checks.clone();
        let Some((tx, notice)) = self.new_job() else { return };
        self.set_login_enabled(false);
        self.clean.set_enabled(false);
        self.reset_chk.set_enabled(false);
        self.direct_chk.set_enabled(false);
        self.go_btn.set_enabled(false);
        self.recheck_btn.set_enabled(false);
        self.scanner_btn.set_enabled(false);
        self.close_btn.set_enabled(false);
        self.say("Setting up - this takes 1 to 3 minutes. Please do not close this window.");
        self.append(0, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, setup::open_log());
            setup::run_setup(&cfg, &checks, login, clean, remove_direct, reset_prefs, &mut r);
        });
    }

    /// "Scanner setup / fix": only the scan parts; the printers on this PC are not touched.
    fn scanner_setup(&self) {
        if self.state.borrow().busy {
            return;
        }
        if !self.state.borrow().checks.ok {
            self.append(0, "   ! the server was not reached - click 'Retry' first");
            return;
        }
        let Some(login) = self.typed_login() else { return };
        let Some(cfg) = self.cfg() else { return };
        let checks = self.state.borrow().checks.clone();
        let Some((tx, notice)) = self.new_job() else { return };
        self.set_login_enabled(false);
        self.go_btn.set_enabled(false);
        self.recheck_btn.set_enabled(false);
        self.scanner_btn.set_enabled(false);
        self.close_btn.set_enabled(false);
        self.say("Setting up scanning - less than a minute. The printers are not changed.");
        self.append(0, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, setup::open_log());
            setup::run_scanner_setup(&cfg, &checks, login, &mut r);
        });
    }

    fn scanner_done(&self, failures: u32) {
        {
            let mut st = self.state.borrow_mut();
            st.busy = false;
            st.checks.login_ok = true; // it only gets this far with a working login
        }
        self.show_login(false);
        self.fill_prefs_list();
        self.go_btn.set_enabled(true);
        self.recheck_btn.set_enabled(true);
        self.close_btn.set_enabled(true);
        if failures == 0 {
            self.say("SUCCESS - scanning is set up. Use the desktop icon 'Scan (printsrv)'.");
            self.append(0, "     The 'New scan' notice starts at the next sign-in to Windows.");
        } else {
            self.say(&format!("Scanner setup finished with {failures} problem(s) - see the lines marked ✖."));
        }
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
        if c.summary.is_empty() {
            self.info.set_text("Server: not reached yet");
        } else {
            self.info.set_text(&c.summary);
        }
        self.go_btn.set_enabled(true);
        self.fill_prefs_list();
        if !c.ok {
            self.go_btn.set_text("Retry");
            self.say("The setup cannot start yet - see the lines marked ✖ and what to do.");
            return;
        }
        self.go_btn.set_text("Set up printers");
        self.recheck_btn.set_enabled(c.login_ok);
        self.direct_chk.set_visible(!c.direct.is_empty());
        if c.unfinished {
            self.clean.set_check_state(nwg::CheckBoxState::Checked);
        }
        if c.login_ok {
            self.show_login(false);
            if self.prefs_printer.len() > 0 {
                self.say("The printers are already on this PC. Only scanning: click \"Scanner setup / fix\". Everything again: \"Set up printers\".");
            } else {
                self.say("Everything is ready. Click \"Set up printers\" (printers and scanning).");
            }
            self.go_btn.set_focus();
        } else {
            self.show_login(true);
            self.say("Type the printsrv username and password, then click \"Set up printers\".");
            self.user.set_focus();
        }
    }

    /// "Check drivers again": printers still on Windows' basic driver get their vendor driver.
    fn recheck(&self) {
        let (ok, login_ok, done) = {
            let st = self.state.borrow();
            (st.checks.ok, st.checks.login_ok, st.done)
        };
        if !ok || !(login_ok || done) {
            self.append(0, "   ! first the checks and the login: click 'Set up printers'");
            return;
        }
        let Some(cfg) = self.cfg() else { return };
        let checks = self.state.borrow().checks.clone();
        let Some((tx, notice)) = self.new_job() else { return };
        self.go_btn.set_enabled(false);
        self.recheck_btn.set_enabled(false);
        self.close_btn.set_enabled(false);
        self.say("Checking the printer drivers on this PC ...");
        self.append(0, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, setup::open_log());
            setup::recheck_drivers(&cfg, &checks, &mut r);
        });
    }

    /// Fills the list next to "Printing preferences..." with the printsrv printers on this PC.
    fn fill_prefs_list(&self) {
        let Some(cfg) = self.cfg() else { return };
        let old = self.prefs_printer.selection_string();
        let list = setup::printsrv_printers(&cfg);
        self.scanner_btn.set_visible(!list.is_empty());
        self.scanner_btn.set_enabled(!self.state.borrow().busy);
        let sel = old
            .and_then(|o| list.iter().position(|n| *n == o))
            .or(if list.is_empty() { None } else { Some(0) });
        self.prefs_printer.set_collection(list);
        self.prefs_printer.set_selection(sel);
    }

    /// "Printing preferences...": the classic dialog with all of the vendor's tabs.
    fn open_prefs(&self) {
        self.fill_prefs_list();
        let Some(name) = self.prefs_printer.selection_string() else {
            self.append(0, "   ! no printsrv printer on this PC yet - click 'Set up printers' first");
            return;
        };
        self.append(0, &format!("Printing preferences of {name} ..."));
        match setup::open_preferences(&name) {
            Ok(()) => self.append(0, "   ✔ opened (the window can take a few seconds; it may open behind this one)"),
            Err(e) => self.append(0, &format!("   ! {e}")),
        }
    }

    /// "Set as default": this PC's own default printer (different laptops, different defaults).
    fn make_default(&self) {
        self.fill_prefs_list();
        let Some(name) = self.prefs_printer.selection_string() else {
            self.append(0, "   ! no printsrv printer on this PC yet - click 'Set up printers' first");
            return;
        };
        self.append(0, &format!("Default printer of this PC = {name} ..."));
        match setup::set_local_default(&name) {
            Ok(msg) => self.append(0, &format!("   ✔ {msg}")),
            Err(e) => self.append(0, &format!("   ✖ {e}")),
        }
    }

    /// "Remove old printers...": first click shows the printers to tick (instead of the log),
    /// second click ("Remove ticked") asks once more and removes them, then the unused drivers.
    fn remove_old(&self) {
        if self.state.borrow().busy {
            return;
        }
        let Some(cfg) = self.cfg() else { return };
        if !self.old_list.visible() {
            let list = cleanup::candidates(&cfg);
            if list.is_empty() {
                self.append(0, "Remove old printers: none on this PC (only printsrv's and Windows' own like PDF).");
                if self.confirm("No old printers on this PC.\r\n\r\nRemove the printer drivers no printer uses any more?\r\n(Not Windows' own, not the ones printsrv needs.)") {
                    self.start_cleanup(cfg, vec![]);
                }
                return;
            }
            self.old_list.set_collection(list);
            self.log.set_visible(false);
            self.old_list.set_visible(true);
            self.old_btn.set_text("Remove ticked");
            self.go_btn.set_enabled(false);
            self.say("Click the printers to remove (click again to untick), then \"Remove ticked\". Nothing ticked = back.");
            return;
        }
        let picked: Vec<String> = {
            let all = self.old_list.collection();
            self.old_list.multi_selection().into_iter().filter_map(|i| all.get(i).cloned()).collect()
        };
        self.old_list.set_visible(false);
        self.log.set_visible(true);
        self.old_btn.set_text("Remove old printers...");
        self.go_btn.set_enabled(true);
        if picked.is_empty() {
            self.say("Nothing ticked - nothing removed.");
            return;
        }
        let names = picked.iter().map(|n| format!("   {n}")).collect::<Vec<_>>().join("\r\n");
        if !self.confirm(&format!(
            "Remove these printers from this PC?\r\n\r\n{names}\r\n\r\nPrinter drivers no printer uses any more are removed too \
             (not Windows' own, not the ones printsrv needs)."
        )) {
            self.say("Nothing removed.");
            return;
        }
        self.start_cleanup(cfg, picked);
    }

    fn confirm(&self, text: &str) -> bool {
        let p = nwg::MessageParams {
            title: "printsrv setup",
            content: text,
            buttons: nwg::MessageButtons::YesNo,
            icons: nwg::MessageIcons::Question,
        };
        nwg::modal_message(&self.window, &p) == nwg::MessageChoice::Yes
    }

    fn start_cleanup(&self, cfg: Config, printers: Vec<String>) {
        let Some((tx, notice)) = self.new_job() else { return };
        self.go_btn.set_enabled(false);
        self.recheck_btn.set_enabled(false);
        self.close_btn.set_enabled(false);
        self.old_btn.set_enabled(false);
        self.say("Removing - please wait ...");
        self.append(0, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, setup::open_log());
            cleanup::remove(&cfg, &printers, &mut r);
        });
    }

    fn cleaned_up(&self, failures: u32) {
        let login = {
            let mut st = self.state.borrow_mut();
            st.busy = false;
            st.checks.login_ok || st.done
        };
        self.fill_prefs_list();
        self.go_btn.set_enabled(true);
        self.recheck_btn.set_enabled(login);
        self.close_btn.set_enabled(true);
        self.old_btn.set_enabled(true);
        if failures == 0 {
            self.say("Old printers removed - see the list above.");
        } else {
            self.say(&format!("Removed, with {failures} problem(s) - see the lines marked ✖."));
        }
    }

    fn rechecked(&self, failures: u32) {
        self.state.borrow_mut().busy = false;
        self.fill_prefs_list();
        self.go_btn.set_enabled(true);
        self.recheck_btn.set_enabled(true);
        self.close_btn.set_enabled(true);
        if failures == 0 {
            self.say("Drivers checked - see the list above.");
        } else {
            self.say(&format!("Drivers checked with {failures} problem(s) - see the lines marked ✖."));
        }
    }

    fn finished(&self, failures: u32) {
        {
            let mut st = self.state.borrow_mut();
            st.busy = false;
            st.done = true;
        }
        self.fill_prefs_list();
        self.close_btn.set_enabled(true);
        self.go_btn.set_enabled(true);
        self.recheck_btn.set_enabled(true);
        self.go_btn.set_text("Done");
        self.append(0, "");
        if failures == 0 {
            self.say("SUCCESS - the printers are set up.");
            self.append(0, "WHAT TO DO NOW");
            self.append(0, "  1. Print a test page: Settings > Bluetooth & devices > Printers &");
            self.append(0, "     scanners > (a printer) > Printer properties > Print Test Page.");
            self.append(0, "  2. Sign out of Windows and in again: drive S: = scan folder.");
            self.append(0, "  3. Other people on this PC just sign in - printers come by themselves.");
            self.append(0, "  4. Printer settings (paper, duplex, finishing ...): choose the printer");
            self.append(0, "     below and click 'Printing preferences...'.");
            self.append(0, "  5. Problems later? Run check-printers.bat or this program again.");
        } else {
            self.say(&format!("Finished with {failures} problem(s) - see the lines marked ✖ and what to do."));
            self.append(0, "WHAT TO DO NOW");
            self.append(0, "  1. Read the lines marked ✖ above: each one says what to do.");
            self.append(0, "  2. Then start this program again - it checks everything again.");
            self.append(0, "  3. Still not working? Tick \"Remove the old printsrv setup first\"");
            self.append(0, "     and run it again, or send a photo of this window and the log");
            self.append(0, &format!("     ({}) to the IT person.", setup::LOG_DIR));
            self.append(0, "  4. Help: button 'Setup guides (web)' - Troubleshooting section.");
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
        let a4 = self.a_a4.check_state() == nwg::CheckBoxState::Checked;
        let shared = self.state.borrow().api.clone();
        let Some((tx, notice)) = self.new_job() else { return };
        self.set_admin_enabled(false);
        self.append(1, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, setup::open_admin_log());
            r.pane = 1;
            admin::upload_and_link(&cfg, &target, &printer, choice, &u, &p, a4, &shared, &mut r);
        });
    }

    /// Opens the vendor's settings of the chosen printer on the server (Printing Defaults).
    fn admin_defaults(&self) {
        let Some(pi) = self.a_printer.selection() else {
            self.append(1, "   ! choose the printer (step 2)");
            return;
        };
        let Some(printer) = self.state.borrow().printers.get(pi).map(|p| p.0.clone()) else { return };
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
            admin::printing_defaults(&cfg, &target, &printer, &u, &p, &shared, &mut r);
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
            self.say("The printers changed on the server: click Retry to check again.");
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
                        st.done = false; // ask for the login again
                    }
                    self.show_login(true);
                    self.go_btn.set_text("Set up printers");
                    self.clean.set_enabled(true);
                    self.reset_chk.set_enabled(true);
                    self.go_btn.set_enabled(true);
                    self.scanner_btn.set_enabled(true);
                    self.close_btn.set_enabled(true);
                    self.pass.set_text("");
                    self.d_pass.set_text("");
                    self.say(&format!("{why}. Try again - no account yet? Tick 'Create this printsrv user'."));
                    self.user.set_focus();
                }
                Msg::Finished(failures) => self.finished(failures),
                Msg::Rechecked(failures) => self.rechecked(failures),
                Msg::ScannerDone(failures) => self.scanner_done(failures),
                Msg::CleanedUp(failures) => self.cleaned_up(failures),
                Msg::AdminReady(p, d) => self.admin_ready(p, d),
                Msg::AdminDone(ok) => self.admin_done(ok),
                Msg::ScanDone(f) => self.scan_done(f),
            }
        }
    }

    // ---------------------------------------------------------------- tab: Scan folders

    fn scan_cfg(&self) -> Config {
        self.cfg().unwrap_or_else(|| setup::load_config().unwrap())
    }

    fn set_scan_enabled(&self, on: bool) {
        self.s_check_btn.set_enabled(on);
        self.s_map_btn.set_enabled(on);
    }

    fn scan_check(&self) {
        let (cfg, target) = (self.scan_cfg(), self.target());
        let Some((tx, notice)) = self.new_job() else { return };
        self.set_scan_enabled(false);
        self.append(2, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, None);
            r.pane = 2;
            scan::check(&cfg, &target, &mut r);
        });
    }

    fn scan_map(&self) {
        let (cfg, target) = (self.scan_cfg(), self.target());
        let Some((tx, notice)) = self.new_job() else { return };
        self.set_scan_enabled(false);
        self.append(2, "");
        std::thread::spawn(move || {
            let mut r = Reporter::new(tx, notice, None);
            r.pane = 2;
            scan::connect(&cfg, &target, &mut r);
        });
    }

    fn scan_open(&self) {
        let d = self.scan_cfg().scan_drive;
        let d = if d.is_empty() { "S".to_string() } else { d };
        // S: if it is connected for this user, else the share itself
        if scan::remembered(&d).is_some_and(|p| p.to_lowercase().ends_with(r"\scan")) {
            let unc = format!(r"\\{}\scan", self.target());
            // the scheduled task takes a few seconds: not on the window's thread
            std::thread::spawn(move || scan::open_drive(&d, &unc));
        } else {
            scan::open(&format!(r"\\{}\scan", self.target()));
        }
    }

    fn scan_open_folder(&self) {
        let Some(f) = self.s_folder.selection_string() else {
            self.append(2, "   ! click 'Check scan folders' first, then choose a folder");
            return;
        };
        scan::open(&format!(r"\\{}\scan\{f}", self.target()));
    }

    fn scan_done(&self, folders: Vec<String>) {
        self.state.borrow_mut().busy = false;
        self.set_scan_enabled(true);
        let first = !folders.is_empty();
        self.s_folder.set_collection(folders);
        if first {
            self.s_folder.set_selection(Some(0));
        }
    }

    /// Opens the install and setup guides on GitHub (server install, PCs, drivers, troubleshooting).
    /// Started through Explorer, so the browser does not run with administrator rights.
    fn open_guides(&self) {
        let res = win::run("explorer.exe", &[GUIDES_URL], 10);
        let _ = res;
        let pane = [0, 2, 1].get(self.tabs.selected_tab()).copied().unwrap_or(0); // tab -> log
        self.append(pane, &format!("     Guides: {GUIDES_URL}"));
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
