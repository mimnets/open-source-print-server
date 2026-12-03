//! Colours for the window. Windows asks the parent of each label, checkbox and read-only text box
//! for its colours (WM_CTLCOLORSTATIC); the tabs answer here: white background everywhere,
//! a blue title, and a status line that turns green (success) or red (problems).

use std::cell::Cell;
use std::rc::Rc;

use native_windows_gui as nwg;
use winapi::shared::minwindef::{LPARAM, UINT, WPARAM};
use winapi::shared::windef::{HBRUSH, HDC, HWND};
use winapi::um::wingdi::{GetStockObject, SetBkColor, SetTextColor, WHITE_BRUSH};
use winapi::um::winuser::WM_CTLCOLORSTATIC;

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

pub const TEXT: u32 = rgb(0x20, 0x24, 0x2a);
pub const ACCENT: u32 = rgb(0x0b, 0x5c, 0xab); // titles
pub const GOOD: u32 = rgb(0x1b, 0x7f, 0x37);
pub const BAD: u32 = rgb(0xc4, 0x2b, 0x1c);
pub const BUSY: u32 = rgb(0x8a, 0x5a, 0x00);

#[derive(Clone, Default)]
pub struct Theme {
    /// controls drawn in the accent colour (titles)
    pub accent: Rc<Cell<Vec<isize>>>,
    /// the status line and its current colour
    pub status: Rc<Cell<(isize, u32)>>,
}

fn hwnd_of(h: &nwg::ControlHandle) -> isize {
    h.hwnd().map(|w| w as isize).unwrap_or(0)
}

impl Theme {
    pub fn set_accent(&self, controls: &[&nwg::ControlHandle]) {
        self.accent.set(controls.iter().map(|h| hwnd_of(h)).collect());
    }
    pub fn set_status_control(&self, h: &nwg::ControlHandle) {
        self.status.set((hwnd_of(h), ACCENT));
    }
    pub fn set_status_color(&self, color: u32) {
        let (h, _) = self.status.get();
        self.status.set((h, color));
    }

    /// Answers the colour questions of one tab's controls.
    pub fn bind(&self, parent: &nwg::ControlHandle, id: usize) -> Option<nwg::RawEventHandler> {
        let t = self.clone();
        nwg::bind_raw_event_handler(parent, id, move |_hwnd: HWND, msg: UINT, w: WPARAM, l: LPARAM| {
            if msg != WM_CTLCOLORSTATIC {
                return None;
            }
            let ctl = l as isize;
            let accent = t.accent.take();
            let is_accent = accent.contains(&ctl);
            t.accent.set(accent);
            let (status, status_color) = t.status.get();
            let color = if ctl == status { status_color } else if is_accent { ACCENT } else { TEXT };
            unsafe {
                let hdc = w as HDC;
                SetTextColor(hdc, color);
                SetBkColor(hdc, rgb(255, 255, 255));
                Some(GetStockObject(WHITE_BRUSH as i32) as HBRUSH as isize)
            }
        })
        .ok()
    }
}
