use std::path::{Path, PathBuf};

use anyhow::Result;

#[cfg(windows)]
pub use windows::{guard, launch, show, touch};

#[cfg(not(windows))]
pub fn show() -> Result<()> {
    anyhow::bail!("Please open Holst Desktop manually on this system")
}

pub fn locate() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("HOLST_DESKTOP_EXE") {
        return executable(PathBuf::from(path));
    }
    #[cfg(windows)]
    for (variable, directory) in [
        ("LOCALAPPDATA", "Programs"),
        ("LOCALAPPDATA", ""),
        ("ProgramFiles", ""),
        ("ProgramFiles(x86)", ""),
    ] {
        let Some(root) = std::env::var_os(variable) else {
            continue;
        };
        let base = PathBuf::from(root).join(directory);
        for name in [
            "holst-desktop-app",
            "Holst",
            "Holst Desktop",
            "holst-desktop",
        ] {
            let folder = base.join(name);
            // Earlier CLI installers used Programs/Holst/holst.exe too.
            if !folder.join("resources/app.asar").is_file() {
                continue;
            }
            for file in ["Holst.exe", "Holst Desktop.exe"] {
                if let Some(path) = executable(folder.join(file)) {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn executable(path: PathBuf) -> Option<PathBuf> {
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    #[cfg(windows)]
    if !path
        .extension()?
        .eq_ignore_ascii_case(std::ffi::OsStr::new("exe"))
    {
        return None;
    }
    let current = std::env::current_exe().ok()?.canonicalize().ok()?;
    (path.canonicalize().ok()? != current).then_some(path)
}

#[cfg(not(windows))]
pub fn launch(_: &Path) -> Result<()> {
    anyhow::bail!("Automatic launch requires Windows. Start Holst Desktop manually and retry.")
}

#[cfg(not(windows))]
pub fn touch() {}

#[cfg(not(windows))]
pub fn guard(_: u32, _: u64) -> Result<()> {
    Ok(())
}

#[cfg(windows)]
mod windows {
    use super::*;
    use anyhow::Context;
    use std::cell::Cell;
    use std::ffi::{OsStr, OsString};
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::ptr::{null, null_mut};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::{
        Foundation::*,
        System::{Diagnostics::ToolHelp::*, Threading::*},
        UI::{Accessibility::*, WindowsAndMessaging::*},
    };

    const ACTIVITY: &str = r"Local\holst-cli-desktop-activity-v1";
    const OWNER: &str = "HOLST_CLI_GUARD_OWNER";
    const IDLE: Duration = Duration::from_secs(15 * 60);

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain([0]).collect()
    }

    // Only called with newly acquired, caller-owned kernel handles.
    fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    fn image(process: &OwnedHandle) -> Option<PathBuf> {
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        if unsafe {
            QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len)
        } == 0
        {
            return None;
        }
        PathBuf::from(OsString::from_wide(&path[..len as usize]))
            .canonicalize()
            .ok()
    }

    fn created(process: &OwnedHandle) -> Option<u64> {
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        let ok = unsafe {
            GetProcessTimes(
                process.as_raw_handle(),
                &mut start,
                &mut end,
                &mut kernel,
                &mut user,
            )
        };
        (ok != 0)
            .then_some((u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime))
    }

    fn running(path: &Path) -> Result<bool> {
        Ok(!pids(path)?.is_empty())
    }
    fn pids(path: &Path) -> Result<Vec<u32>> {
        let mut matches = Vec::new();
        let target = path.canonicalize()?;
        let name = target
            .file_name()
            .context("Missing Desktop executable name")?;
        let snapshot = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
        while next != 0 {
            let len = entry
                .szExeFile
                .iter()
                .position(|&n| n == 0)
                .unwrap_or(entry.szExeFile.len());
            if OsString::from_wide(&entry.szExeFile[..len]).eq_ignore_ascii_case(name) {
                let handle = owned(unsafe {
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID)
                })?;
                let actual =
                    image(&handle).context("Cannot identify a running Desktop candidate")?;
                if actual == target {
                    matches.push(entry.th32ProcessID);
                }
            }
            next = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
            return Err(error.into());
        }
        Ok(matches)
    }

    pub fn show() -> Result<()> {
        let path = locate().context("Install Holst Desktop from https://holst.so/download")?;
        if !running(&path)? {
            Command::new(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            return Ok(());
        }
        for pid in pids(&path)? {
            let mut state = Windows {
                pid,
                showing: true,
                ..Default::default()
            };
            unsafe { EnumWindows(Some(inspect), (&mut state as *mut Windows) as LPARAM) };
            if let Some(window) = state.main {
                unsafe {
                    ShowWindowAsync(window, SW_RESTORE);
                    SetForegroundWindow(window);
                }
                return Ok(());
            }
        }
        anyhow::bail!("Holst window not ready. Retry 'holst show' after startup.")
    }

    #[test]
    fn compares_executable_paths_even_if_names_match() {
        let current = std::env::current_exe().unwrap();
        assert!(running(&current).unwrap());
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join(current.file_name().unwrap());
        std::fs::write(&other, b"fixture").unwrap();
        assert!(!running(&other).unwrap());
    }

    pub fn launch(path: &Path) -> Result<()> {
        let path = executable(path.into())
            .context("Set HOLST_DESKTOP_EXE to the absolute Desktop executable path")?;
        // Keep the name alive across the process snapshot and CreateProcessW.
        // Concurrent CLI calls can proceed directly to waiting for MCP.
        let name = wide(OsStr::new(r"Local\holst-cli-desktop-launch-v1"));
        let _launch = owned(unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) })?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        if running(&path)
            .context("Cannot check Desktop processes. Start Holst Desktop manually and retry")?
        {
            touch();
            return Ok(());
        }
        let exe = wide(path.as_os_str());
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            dwFlags: STARTF_USESHOWWINDOW,
            wShowWindow: SW_HIDE as u16,
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        let before = unsafe { GetForegroundWindow() };
        // Windows passes SW_HIDE to the initial ShowWindow. Desktop can override it.
        if unsafe {
            CreateProcessW(
                exe.as_ptr(),
                null_mut(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW,
                null(),
                null(),
                &startup,
                &mut info,
            )
        } == 0
        {
            return Err(io::Error::last_os_error())
                .context("Cannot start Holst Desktop. Check HOLST_DESKTOP_EXE");
        }
        let process = owned(info.hProcess)?;
        drop(owned(info.hThread)?);
        if let (Some(start), Ok(cli)) = (created(&process), std::env::current_exe()) {
            let pid = info.dwProcessId;
            // Cleanup is optional. Losing the guard must leave the app running.
            let _guard = Command::new(cli)
                .arg("internal-guard")
                .arg(pid.to_string())
                .arg(start.to_string())
                .env(OWNER, format!("{pid}/{start}"))
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
        restore_startup_focus(before, info.dwProcessId);
        Ok(())
    }

    // Electron can activate its invisible widget even with SW_HIDE. Restore only
    // the previous foreground window, and stop if a third window takes focus.
    fn restore_startup_focus(before: HWND, pid: u32) {
        if before.is_null() {
            return;
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            unsafe {
                let active = GetForegroundWindow();
                if !active.is_null() && active != before {
                    let mut owner = 0;
                    GetWindowThreadProcessId(active, &mut owner);
                    if owner == pid
                        && IsWindowVisible(active) == 0
                        && IsWindowVisible(before) != 0
                        && GetForegroundWindow() == active
                    {
                        SetForegroundWindow(before);
                    }
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    pub fn touch() {
        let name = wide(OsStr::new(ACTIVITY));
        if let Ok(event) = owned(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) }) {
            unsafe { SetEvent(event.as_raw_handle()) };
        }
    }

    thread_local! {
        static INTERACTED: Cell<bool> = const { Cell::new(false) };
    }

    fn can_close(owner: u32, launched: u32, visible: bool, interacted: bool) -> bool {
        owner == launched && !visible && !interacted
    }

    #[test]
    fn hidden_startup_focus_is_not_a_user_session() {
        assert!(can_close(42, 42, false, false));
        assert!(!can_close(42, 42, true, false));
        assert!(!can_close(42, 42, false, true));
        assert!(!can_close(42, 43, false, false));
    }

    // Out-of-context events are delivered to this guard's message pump.
    unsafe extern "system" fn foreground(
        _: HWINEVENTHOOK,
        _: u32,
        window: HWND,
        _: i32,
        _: i32,
        _: u32,
        _: u32,
    ) {
        if unsafe { IsWindowVisible(window) != 0 } {
            INTERACTED.set(true);
        }
    }

    #[derive(Default)]
    struct Windows {
        showing: bool,
        pid: u32,
        main: Option<HWND>,
        disarmed: bool,
    }

    unsafe extern "system" fn inspect(window: HWND, data: LPARAM) -> i32 {
        // EnumWindows calls synchronously, with the pointer supplied by scan.
        let state = unsafe { &mut *(data as *mut Windows) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        if state.pid != pid {
            return 1;
        }
        if !state.showing && unsafe { IsWindowVisible(window) != 0 } {
            state.disarmed = true;
            return 0;
        }
        let mut class = [0u16; 128];
        let len = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
        if class[..len as usize]
            .iter()
            .copied()
            .eq("Chrome_WidgetWin_1".encode_utf16())
            && unsafe { GetWindow(window, GW_OWNER) }.is_null()
            && (!state.showing || unsafe { GetWindowTextLengthW(window) } > 0)
            && state.main.replace(window).is_some()
        {
            state.disarmed = true;
            return 0;
        }
        1
    }

    fn scan(pid: u32) -> Windows {
        let mut state = Windows {
            pid,
            ..Default::default()
        };
        if unsafe { EnumWindows(Some(inspect), (&mut state as *mut Windows) as LPARAM) } == 0 {
            state.disarmed = true;
        }
        state
    }

    pub fn guard(pid: u32, started: u64) -> Result<()> {
        if std::env::var(OWNER).ok() != Some(format!("{pid}/{started}")) {
            return Ok(());
        }
        let process = owned(unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        })?;
        let Some(path) = locate() else { return Ok(()) };
        if created(&process) != Some(started) || image(&process) != Some(path.canonicalize()?) {
            return Ok(());
        }
        let name = wide(OsStr::new(ACTIVITY));
        let event = owned(unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) })?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                Some(foreground),
                pid,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_null() {
            return Ok(());
        }
        monitor(&process, &event, pid);
        unsafe { UnhookWinEvent(hook) };
        Ok(())
    }

    fn monitor(process: &OwnedHandle, event: &OwnedHandle, pid: u32) {
        let mut last = Instant::now();
        let mut previous = None;
        loop {
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                if msg.message == WM_QUIT {
                    return;
                }
            }
            let state = scan(pid);
            if INTERACTED.get() || state.disarmed || (previous.is_some() && state.main != previous)
            {
                return;
            }
            if unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != WAIT_TIMEOUT {
                return;
            }
            match unsafe { WaitForSingleObject(event.as_raw_handle(), 0) } {
                WAIT_OBJECT_0 => last = Instant::now(),
                WAIT_TIMEOUT => (),
                _ => return,
            }
            if last.elapsed() >= IDLE {
                if let Some(window) = previous {
                    let mut owner = 0;
                    unsafe {
                        GetWindowThreadProcessId(window, &mut owner);
                        if can_close(owner, pid, IsWindowVisible(window) != 0, INTERACTED.get()) {
                            PostMessageW(window, WM_CLOSE, 0, 0);
                        }
                    }
                }
                return;
            }
            previous = state.main;
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_relative_paths_and_cli_recursion() {
        assert!(executable("holst.exe".into()).is_none());
        assert!(executable(std::env::current_exe().unwrap()).is_none());
    }

    #[test]
    fn accepts_an_existing_absolute_file_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Desktop.exe");
        assert!(executable(file.clone()).is_none());
        std::fs::write(&file, b"fixture").unwrap();
        assert_eq!(executable(file.clone()), Some(file));
    }

    #[test]
    fn manual_guard_does_nothing() {
        guard(std::process::id(), 0).unwrap();
    }
}
