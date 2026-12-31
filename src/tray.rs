//! Symbol im Infobereich neben der Uhr. Läuft in einem eigenen Faden mit eigenem, unsichtbarem Fenster.
#[cfg(windows)]
mod innen {
    use crate::motor::Motor;
    use crate::update::Updater;
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
    use windows::Win32::UI::Shell::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{BOOL, HSTRING, PCWSTR, w};

    const KLASSE: PCWSTR = w!("AbletonSyncTray");
    const VOM_SYMBOL: u32 = WM_APP + 1;
    const ZEIGEN: u32 = WM_APP + 2;
    const MELDEN: u32 = WM_APP + 3;
    const OEFFNEN: usize = 1;
    const ABGLEICHEN: usize = 2;
    const BEENDEN: usize = 3;

    static FENSTER: AtomicIsize = AtomicIsize::new(0);
    static GEWUENSCHT: Mutex<bool> = Mutex::new(false);
    static WUNSCH: Condvar = Condvar::new();
    static NEUE_LEISTE: AtomicU32 = AtomicU32::new(0);
    static ERKLAERT: AtomicBool = AtomicBool::new(false);
    static MOTOR: OnceLock<(Motor, Updater)> = OnceLock::new();

    fn hwnd() -> Option<HWND> {
        let h = FENSTER.load(Relaxed);
        (h != 0).then_some(HWND(h as *mut _))
    }

    pub fn da() -> bool {
        hwnd().is_some()
    }

    /// Das große Fenster dieses Programms
    fn hauptfenster() -> Option<HWND> {
        unsafe extern "system" fn suche(h: HWND, l: LPARAM) -> BOOL {
            unsafe {
                let (mut pid, mut t) = (0, [0u16; 32]);
                GetWindowThreadProcessId(h, Some(&mut pid));
                let n = GetWindowTextW(h, &mut t) as usize;
                if pid == GetCurrentProcessId() && String::from_utf16_lossy(&t[..n]) == "Ableton Sync" && Some(h) != hwnd() {
                    *(l.0 as *mut Option<HWND>) = Some(h);
                    return false.into();
                }
                true.into()
            }
        }
        let mut aus: Option<HWND> = None;
        let _ = unsafe { EnumWindows(Some(suche), LPARAM(&mut aus as *mut _ as isize)) };
        aus
    }

    fn zeigen() {
        let Some(h) = hauptfenster() else {
            *GEWUENSCHT.lock().unwrap() = true;
            return WUNSCH.notify_all();
        };
        unsafe {
            let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(h);
        }
    }

    /// Nimmt das Fenster aus der Taskleiste, das Programm läuft neben der Uhr weiter
    pub fn verstecken() {
        let Some(h) = hauptfenster() else { return };
        let _ = unsafe { ShowWindow(h, SW_HIDE) };
        if !ERKLAERT.swap(true, Relaxed) {
            melden("Läuft hier neben der Uhr weiter. Beenden: Rechtsklick auf das Symbol.");
        }
    }

    /// Windows meldet, dass ein Fenster dieses Programms minimiert wird
    unsafe extern "system" fn minimiert(_: HWINEVENTHOOK, _: u32, h: HWND, _: i32, _: i32, _: u32, _: u32) {
        if Some(h) == hauptfenster() {
            verstecken();
        }
    }

    /// Wartet beim stillen Start, bis jemand das Fenster sehen will
    pub fn warten() {
        drop(WUNSCH.wait_while(GEWUENSCHT.lock().unwrap(), |g| !*g));
    }

    /// Bittet das schon laufende Programm, sich zu zeigen
    pub fn andere_zeigen() -> bool {
        unsafe {
            let Ok(h) = FindWindowW(KLASSE, None) else { return false };
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            PostMessageW(Some(h), ZEIGEN, WPARAM(0), LPARAM(0)).is_ok()
        }
    }

    pub fn melden(text: &str) {
        if let Some(h) = hwnd() {
            let t = Box::into_raw(Box::new(text.to_string()));
            if unsafe { PostMessageW(Some(h), MELDEN, WPARAM(0), LPARAM(t as isize)) }.is_err() {
                drop(unsafe { Box::from_raw(t) });
            }
        }
    }

    fn daten(h: HWND) -> NOTIFYICONDATAW {
        let mut n = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() };
        fuellen(&mut n.szTip, "Ableton Sync");
        n
    }

    fn fuellen(ziel: &mut [u16], t: &str) {
        let platz = ziel.len() - 1;
        for (z, c) in ziel[..platz].iter_mut().zip(HSTRING::from(t).iter()) {
            *z = *c;
        }
    }

    unsafe fn anlegen(h: HWND) {
        unsafe {
            let mut n = daten(h);
            n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
            n.uCallbackMessage = VOM_SYMBOL;
            // Dasselbe Symbol, das auch die Programmdatei trägt
            let modul = GetModuleHandleW(None).unwrap_or_default();
            n.hIcon = LoadImageW(Some(modul.into()), PCWSTR(1 as *const u16), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_SHARED)
                .map(|i| HICON(i.0))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default();
            let _ = Shell_NotifyIconW(NIM_ADD, &n);
        }
    }

    unsafe fn menue(h: HWND) {
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(m, MF_STRING, OEFFNEN, w!("Öffnen"));
            let _ = AppendMenuW(m, MF_STRING, ABGLEICHEN, w!("Jetzt abgleichen"));
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(m, MF_STRING, BEENDEN, w!("Beenden"));
            let _ = SetMenuDefaultItem(m, OEFFNEN as u32, 0);
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            // Ohne das schließt sich das Menü nicht, wenn man daneben klickt
            let _ = SetForegroundWindow(h);
            let wahl = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, h, None);
            let _ = DestroyMenu(m);
            match wahl.0 as usize {
                OEFFNEN => zeigen(),
                ABGLEICHEN => {
                    zeigen();
                    if let Some((m, _)) = MOTOR.get() {
                        m.auswahl_abgleichen();
                    }
                }
                BEENDEN => beenden(),
                _ => {}
            }
        }
    }

    /// Entfernt das Symbol
    pub fn weg() {
        if let Some(h) = hwnd() {
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &daten(h)) };
        }
    }

    pub fn beenden() {
        // Ein verstecktes Fenster bekommt das Schließen nicht zuverlässig mit. Darum hier: erst den Stand sichern, dann Schluss.
        if let Some((m, u)) = MOTOR.get() {
            m.beenden();
            u.laeuft();
        }
        weg();
        std::process::exit(0);
    }

    unsafe extern "system" fn botschaft(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            match m {
                VOM_SYMBOL => match l.0 as u32 {
                    WM_LBUTTONUP | NIN_BALLOONUSERCLICK => zeigen(),
                    WM_RBUTTONUP => menue(h),
                    _ => {}
                },
                ZEIGEN => zeigen(),
                MELDEN => {
                    let t = Box::from_raw(l.0 as *mut String);
                    let mut n = daten(h);
                    n.uFlags = NIF_INFO;
                    n.dwInfoFlags = NIIF_INFO;
                    fuellen(&mut n.szInfoTitle, "Ableton Sync");
                    fuellen(&mut n.szInfo, &t);
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &n);
                }
                // Der Explorer wurde neu gestartet
                _ if m == NEUE_LEISTE.load(Relaxed) && m != 0 => anlegen(h),
                _ => return DefWindowProcW(h, m, w, l),
            }
            LRESULT(0)
        }
    }

    pub fn starten(motor: Motor, update: Updater) {
        let _ = MOTOR.set((motor, update));
        std::thread::spawn(|| unsafe {
            let modul = GetModuleHandleW(None).unwrap_or_default();
            let k = WNDCLASSW { lpfnWndProc: Some(botschaft), hInstance: modul.into(), lpszClassName: KLASSE, ..Default::default() };
            RegisterClassW(&k);
            NEUE_LEISTE.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
            let Ok(h) = CreateWindowExW(Default::default(), KLASSE, None, WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(modul.into()), None) else { return };
            FENSTER.store(h.0 as isize, Relaxed);
            anlegen(h);
            SetWinEventHook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZESTART, None, Some(minimiert), GetCurrentProcessId(), 0, WINEVENT_OUTOFCONTEXT);
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        });
    }
}

#[cfg(not(windows))]
mod innen {
    pub fn starten(_: crate::motor::Motor, _: crate::update::Updater) {}
    pub fn beenden() {
        std::process::exit(0);
    }
    pub fn da() -> bool {
        false
    }
    pub fn verstecken() {}
    pub fn warten() {}
    pub fn andere_zeigen() -> bool {
        false
    }
    pub fn melden(_: &str) {}
    pub fn weg() {}
}
pub use innen::*;
