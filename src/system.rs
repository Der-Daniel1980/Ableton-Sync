//! Was Windows dazu tun muss: Kennwort sicher ablegen, Papierkorb, laufendes Live erkennen
use std::io;
use std::path::Path;

#[cfg(windows)]
mod innen {
    use super::*;
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::Security::Credentials::*;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    use windows::Win32::UI::Shell::{FILEOPERATION_FLAGS, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName};
    use windows::core::{HSTRING, PWSTR};

    fn fach(server: &str) -> HSTRING {
        HSTRING::from(format!("Ableton Sync: {server}"))
    }

    pub fn kennwort_ablegen(server: &str, login: &str, kennwort: &str) -> io::Result<()> {
        let (ziel, name, mut blob) = (fach(server), HSTRING::from(login), kennwort.as_bytes().to_vec());
        let c = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(ziel.as_ptr() as *mut _),
            UserName: PWSTR(name.as_ptr() as *mut _),
            CredentialBlob: blob.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            LastWritten: FILETIME::default(),
            ..Default::default()
        };
        unsafe { CredWriteW(&c, 0) }.map_err(io::Error::other)
    }

    pub fn kennwort_holen(server: &str) -> Option<String> {
        unsafe {
            let mut c = std::ptr::null_mut();
            CredReadW(&fach(server), CRED_TYPE_GENERIC, None, &mut c).ok()?;
            let r = &*c;
            let t = String::from_utf8(std::slice::from_raw_parts(r.CredentialBlob, r.CredentialBlobSize as usize).to_vec()).ok();
            CredFree(c as *const _);
            t
        }
    }

    pub fn kennwort_loeschen(server: &str) {
        let _ = unsafe { CredDeleteW(&fach(server), CRED_TYPE_GENERIC, None) };
    }

    /// Nur feste Laufwerke haben einen Papierkorb. Sonst würde Windows sofort endgültig löschen.
    pub fn hat_papierkorb(p: &Path) -> bool {
        const FEST: u32 = 3;
        let t = p.to_string_lossy();
        t.as_bytes().get(1) == Some(&b':') && unsafe { GetDriveTypeW(&HSTRING::from(format!("{}\\", &t[..2]))) } == FEST
    }

    pub fn papierkorb(p: &Path) -> io::Result<()> {
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let r = (|| {
                let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
                op.SetOperationFlags(FILEOPERATION_FLAGS(FOFX_RECYCLEONDELETE.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0 | FOF_SILENT.0))?;
                let ding: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(p), None)?;
                op.DeleteItem(&ding, None)?;
                op.PerformOperations()
            })();
            if com {
                CoUninitialize();
            }
            r.map_err(|e: windows::core::Error| io::Error::other(e))?;
        }
        if p.exists() { Err(io::Error::other("Windows konnte die Datei nicht in den Papierkorb legen")) } else { Ok(()) }
    }

    pub fn live_laeuft() -> bool {
        // Nur für Tests, im fertigen Programm nicht enthalten
        #[cfg(debug_assertions)]
        if std::env::var("ABLETON_SYNC_LIVE_OFFEN").as_deref() == Ok("nein") {
            return false;
        }
        unsafe {
            let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return true };
            let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let (mut da, mut weiter) = (false, Process32FirstW(h, &mut e).is_ok());
            while weiter && !da {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
                // „Ableton Live 12 Standard.exe“, aber nicht „Ableton Index.exe“ und nicht dieses Programm
                da = name.starts_with("ableton live") && name.ends_with(".exe");
                weiter = Process32NextW(h, &mut e).is_ok();
            }
            let _ = CloseHandle(h);
            da
        }
    }

    pub fn oeffnen(ziel: &str) {
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        unsafe { ShellExecuteW(None, windows::core::w!("open"), &HSTRING::from(ziel), None, None, SW_SHOWNORMAL) };
    }

    const START: windows::core::PCWSTR = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const WERT: windows::core::PCWSTR = windows::core::w!("Ableton Sync");

    fn startbefehl() -> Option<String> {
        Some(format!("\"{}\" --still", std::env::current_exe().ok()?.display()))
    }

    /// Startet Windows genau dieses Programm mit?
    pub fn autostart() -> bool {
        use windows::Win32::System::Registry::*;
        let (mut b, mut n) = ([0u16; 1024], 2048u32);
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, START, WERT, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as *mut _), Some(&mut n)) };
        r.is_ok() && startbefehl().is_some_and(|s| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]) == s)
    }

    pub fn autostart_setzen(an: bool) -> io::Result<()> {
        use windows::Win32::System::Registry::*;
        let r = unsafe {
            if an {
                let t: Vec<u16> = startbefehl().ok_or(io::ErrorKind::NotFound)?.encode_utf16().chain([0]).collect();
                RegSetKeyValueW(HKEY_CURRENT_USER, START, WERT, REG_SZ.0, Some(t.as_ptr() as *const _), t.len() as u32 * 2)
            } else {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, START, WERT)
            }
        };
        r.ok().map_err(io::Error::other)
    }

    pub fn rechner() -> String {
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
    }
}

/// Nur zum Testen unter Linux
#[cfg(not(windows))]
mod innen {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    static FACH: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    pub static LIVE: AtomicBool = AtomicBool::new(false);

    pub fn kennwort_ablegen(server: &str, _: &str, k: &str) -> io::Result<()> {
        FACH.lock().unwrap().get_or_insert_default().insert(server.into(), k.into());
        Ok(())
    }
    pub fn kennwort_holen(server: &str) -> Option<String> {
        FACH.lock().unwrap().as_ref()?.get(server).cloned()
    }
    pub fn kennwort_loeschen(server: &str) {
        FACH.lock().unwrap().get_or_insert_default().remove(server);
    }
    pub fn hat_papierkorb(_: &Path) -> bool {
        false
    }
    pub fn papierkorb(_: &Path) -> io::Result<()> {
        Err(io::Error::other("kein Papierkorb"))
    }
    pub fn live_laeuft() -> bool {
        LIVE.load(Relaxed)
    }
    pub fn oeffnen(ziel: &str) {
        let _ = std::process::Command::new("xdg-open").arg(ziel).spawn();
    }
    pub fn autostart() -> bool {
        false
    }
    pub fn autostart_setzen(_: bool) -> io::Result<()> {
        Ok(())
    }
    pub fn rechner() -> String {
        "Test-PC".into()
    }
}
pub use innen::*;

/// Kleine Meldung am Infobereich
pub fn hinweis(text: &str) {
    crate::tray::melden(text);
}

/// Legt eine Datei in den Papierkorb. Auf Laufwerken ohne Papierkorb kommt sie in einen eigenen Ordner neben den Projekten.
pub fn weglegen(datei: &Path, projekt: &Path) -> io::Result<()> {
    if hat_papierkorb(datei) {
        return papierkorb(datei);
    }
    let rest = datei.strip_prefix(projekt).map_err(io::Error::other)?;
    let (name, neben) = (projekt.file_name().unwrap_or_default(), projekt.parent().unwrap_or(projekt));
    for n in 0.. {
        let ziel = neben.join("_Gelöscht von Ableton Sync").join(if n == 0 { name.to_string_lossy().into_owned() } else { format!("{} ({n})", name.to_string_lossy()) }).join(rest);
        if !ziel.exists() {
            std::fs::create_dir_all(ziel.parent().unwrap())?;
            return std::fs::rename(datei, ziel);
        }
    }
    unreachable!()
}
