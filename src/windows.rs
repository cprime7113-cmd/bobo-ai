use crate::{Event, Tx};
use std::{
    path::Path,
    ptr::null_mut,
    sync::{
        OnceLock,
        atomic::{AtomicIsize, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::*,
    System::{Console::*, LibraryLoader::GetModuleHandleW, Threading::*},
    UI::{Shell::*, WindowsAndMessaging::*},
};
static EVENTS: OnceLock<Tx> = OnceLock::new();
static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HANDLE: AtomicIsize = AtomicIsize::new(0);
pub fn local_time() -> String {
    let mut t = SYSTEMTIME::default();
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
/// Canonicalize exactly one HTTP(S) destination without invoking the OS or DNS.
/// Browser opening is a user action, not authorization for a web-tool request.
fn checked_browser_url(raw: &str) -> Option<String> {
    if raw.len() > 8_192
        || raw.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '\\' | '"' | '\'' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                        | '\u{2060}'..='\u{2069}' | '\u{feff}'
                )
        })
    {
        return None;
    }

    let (scheme, rest) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || !authority.is_ascii()
        || authority.contains(['%', '@'])
        || !crate::web::public_target_url(raw)
    {
        return None;
    }

    let request = ureq::get(raw).request_url().ok()?;
    let url = request.as_url();
    let host = url.host_str()?.trim_end_matches('.');
    if host == "home.arpa"
        || [".home.arpa", ".lan", ".home", ".corp", ".intranet"]
            .iter()
            .any(|suffix| host.ends_with(suffix))
    {
        return None;
    }
    Some(url.to_string())
}

pub(crate) fn public_url(url: &str) -> bool {
    checked_browser_url(url).is_some()
}

pub(crate) fn open_public_url(url: &str) -> crate::Result<()> {
    let url = checked_browser_url(url).ok_or("Somente links HTTP(S) públicos são permitidos.")?;
    let verb = wide("open");
    let destination = wide(&url);
    // Pass only a validated URL as a document. No command line, parameters, or working directory.
    let status = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            destination.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if status <= 32 {
        return Err(format!("O Windows não abriu o link no navegador (código {status}).").into());
    }
    Ok(())
}

// The legacy message window and mutex keep older launchers single-instance.
fn name() -> Vec<u16> {
    wide(&format!("{}.Rust.Window.1", crate::engine::LEGACY_PROFILE))
}
pub fn unique() -> bool {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    static INSTANCE: OnceLock<OwnedHandle> = OnceLock::new();
    unsafe {
        let m = CreateMutexW(null_mut(), 0, wide(&format!("Local\\{}.Rust.1", crate::engine::LEGACY_PROFILE)).as_ptr());
        if m.is_null() {
            return false;
        }
        let duplicate = GetLastError() == ERROR_ALREADY_EXISTS;
        let mutex = OwnedHandle::from_raw_handle(m);
        if duplicate {
            let h = FindWindowExW(HWND_MESSAGE, null_mut(), name().as_ptr(), null_mut());
            if !h.is_null() {
                PostMessageW(h, WM_APP + 2, 0, 0);
            }
            return false;
        }
        INSTANCE.set(mutex).is_ok()
    }
}
fn emit(s: &str) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send(Event::Action(s.into()));
    }
}
unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_APP + 2 {
            emit("restore");
            return 0;
        }
        if msg == WM_APP + 1 {
            if l as u32 == WM_LBUTTONUP {
                emit("restore");
            }
            if l as u32 == WM_RBUTTONUP {
                let menu = CreatePopupMenu();
                let mut pt = POINT::default();
                GetCursorPos(&mut pt);
                for (i, s) in [
                    "Abrir janela",
                    "Ligar Basalt",
                    "Desligar Basalt",
                    "Liberar VRAM",
                    "Sair",
                ]
                .iter()
                .enumerate()
                {
                    AppendMenuW(menu, MF_STRING, i + 1, wide(s).as_ptr());
                }
                SetForegroundWindow(h);
                let i = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    pt.x,
                    pt.y,
                    0,
                    h,
                    null_mut(),
                );
                DestroyMenu(menu);
                if i > 0 && i <= 5 {
                    emit(["restore", "start", "off", "free", "exit"][i as usize - 1]);
                }
            }
            return 0;
        }
        if msg == WM_CLOSE {
            PostQuitMessage(0);
            return 0;
        }
        DefWindowProcW(h, msg, w, l)
    }
}
pub fn tray(tx: Tx) -> std::thread::JoinHandle<()> {
    let _ = EVENTS.set(tx);
    std::thread::spawn(|| unsafe {
        let class = name();
        let inst = GetModuleHandleW(null_mut());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            lpszClassName: class.as_ptr(),
            hInstance: inst,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let h = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            inst,
            null_mut(),
        );
        if h.is_null() {
            return;
        }
        let mut n = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as _,
            hWnd: h,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP + 1,
            hIcon: LoadIconW(inst, 1 as _),
            ..Default::default()
        };
        if n.hIcon.is_null() {
            n.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        let title = wide("Gume");
        n.szTip[..title.len()].copy_from_slice(&title);
        if Shell_NotifyIconW(NIM_ADD, &n) == 0 {
            DestroyWindow(h);
            return;
        }
        HANDLE.store(h as isize, Ordering::SeqCst);
        if CLOSING.load(Ordering::SeqCst) {
            PostQuitMessage(0);
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        HANDLE.store(0, Ordering::SeqCst);
        Shell_NotifyIconW(NIM_DELETE, &n);
        DestroyWindow(h);
    })
}
pub fn untray() {
    unsafe {
        CLOSING.store(true, Ordering::SeqCst);
        let h = HANDLE.load(Ordering::SeqCst) as HWND;
        if !h.is_null() {
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    }
}
pub fn signal(pid: u32, root: &Path) -> bool {
    struct Console;
    impl Drop for Console {
        fn drop(&mut self) {
            unsafe {
                FreeConsole();
            }
        }
    }
    if pid == 0 || pid == u32::MAX || pid == std::process::id() {
        return false;
    }
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return false;
        }
        let mut buf = [0u16; 2048];
        let mut len = 2048;
        let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(p);
        if ok == 0
            || !String::from_utf16_lossy(&buf[..len as usize])
                .eq_ignore_ascii_case(&root.join("bin").join("basalt.exe").to_string_lossy())
        {
            return false;
        }
        FreeConsole();
        if AttachConsole(pid) == 0 {
            return false;
        }
        let _console = Console;
        let mut ids = [0; 64];
        let n = GetConsoleProcessList(ids.as_mut_ptr(), 64) as usize;
        if n == 0 || n >= 64 || !ids[..n].contains(&pid) {
            return false;
        }
        for &id in &ids[..n] {
            if id == pid || id == std::process::id() {
                continue;
            }
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
            if p.is_null() {
                return false;
            }
            len = 2048;
            let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(p);
            if ok == 0
                || !String::from_utf16_lossy(&buf[..len as usize])
                    .to_lowercase()
                    .ends_with("\\python.exe")
            {
                return false;
            }
        }
        SetConsoleCtrlHandler(None, 1) != 0 && GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) != 0
    }
}

pub fn spawn_job(
    command: &mut std::process::Command,
) -> std::io::Result<(std::process::Child, std::os::windows::io::OwnedHandle)> {
    spawn_job_checked(command, || Ok(()))
}

// The primary thread cannot create descendants before job membership.
pub fn spawn_job_checked(
    command: &mut std::process::Command,
    check: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<(std::process::Child, std::os::windows::io::OwnedHandle)> {
    use std::io::Error;
    use std::os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    };
    use windows_sys::Win32::System::{Diagnostics::ToolHelp::*, JobObjects::*};
    unsafe {
        let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if h.is_null() {
            return Err(Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(h);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            h,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        ) == 0
        {
            return Err(Error::last_os_error());
        }
        let mut child = command
            .creation_flags(crate::engine::HIDDEN | CREATE_SUSPENDED)
            .spawn()?;
        let resume = || -> std::io::Result<()> {
            if AssignProcessToJobObject(h, child.as_raw_handle()) == 0 {
                return Err(Error::last_os_error());
            }
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(Error::last_os_error());
            }
            let _snapshot = OwnedHandle::from_raw_handle(snapshot);
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = size_of_val(&entry) as u32;
            let mut ok = Thread32First(snapshot, &mut entry);
            while ok != 0 {
                if entry.th32OwnerProcessID == child.id() {
                    let thread = OpenThread(
                        THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                        0,
                        entry.th32ThreadID,
                    );
                    if thread.is_null() {
                        return Err(Error::last_os_error());
                    }
                    let _thread = OwnedHandle::from_raw_handle(thread);
                    if GetProcessIdOfThread(thread) != child.id() {
                        return Err(Error::other("Thread inválida"));
                    }
                    // Recheck the reviewed policy at the last point before execution.
                    check()?;
                    if ResumeThread(thread) == u32::MAX {
                        return Err(Error::last_os_error());
                    }
                    return Ok(());
                }
                ok = Thread32Next(snapshot, &mut entry);
            }
            Err(Error::other("Thread inicial do processo não localizada"))
        };
        if let Err(err) = resume() {
            let _ = child.kill();
            drop(job);
            let _ = child.wait();
            return Err(err);
        }
        Ok((child, job))
    }
}

/// Best-effort interruption of an executor-owned reader after its Job closes.
/// The caller must still check that the reader exited; this API only requests cancellation.
pub(crate) fn cancel_synchronous_io(thread: &std::thread::JoinHandle<()>) {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CancelSynchronousIo(thread: HANDLE) -> i32;
    }
    // SAFETY: the join handle holds a live OS thread handle for this call.
    let _ = unsafe { CancelSynchronousIo(thread.as_raw_handle()) };
}

/// Check the opened handle, not just the path supplied by the caller.
pub fn regular(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0
        || info.nNumberOfLinks != 1
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Use um arquivo regular sem links",
        ));
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suspended_job_propagates_pre_resume_denial() {
        let mut command = std::process::Command::new(r"C:\Windows\System32\cmd.exe");
        command.args(["/D", "/C", "exit 0"]);
        let denial = spawn_job_checked(&mut command, || {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "pre-resume fixture denied",
            ))
        })
        .unwrap_err();
        assert_eq!(denial.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(denial.to_string(), "pre-resume fixture denied");
    }

    #[test]
    fn browser_links_are_http_only_and_preserve_anchors() {
        for url in [
            "https://doc.rust-lang.org/1.85.0/std/option/enum.Option.html#method.map",
            "HTTP://example.org:8080/docs?q=Rust%20Slint",
            "https://docs.rs/",
        ] {
            assert!(public_url(url));
        }
        assert_eq!(
            checked_browser_url("HTTPS://EXAMPLE.ORG/docs#latest").as_deref(),
            Some("https://example.org/docs#latest")
        );
        for url in [
            "",
            "file:///C:/arquivo.txt",
            r"C:\Users\example\arquivo.txt",
            r"\\server\docs",
            "javascript:void(0)",
            "ms-msdt:",
            "https://example.org/a b",
            "https://example.org/\"file\"",
            "https://example.org/\nvalue",
            "https://example.org/\0value",
            "https://example.org/\u{202e}value",
            "https://user:pass@example.org/",
            "https://@example.org/",
            "https:///example.org/",
            "http://localhost/",
            "http://127.0.0.1/",
            "http://[::1]/",
            "http://printer.home.arpa/",
        ] {
            assert!(!public_url(url), "{url:?}");
        }
    }

    #[test]
    fn no_signal_to_self_or_parent_console() {
        for pid in [0, u32::MAX, std::process::id()] {
            assert!(!signal(pid, Path::new(".")));
        }
    }
}
