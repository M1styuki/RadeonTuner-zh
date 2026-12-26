use anyhow::{Result, ensure};
use std::collections::{BTreeSet, HashSet};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::WindowsAndMessaging::*,
};

pub type Entry = (String, String);
pub fn running() -> Result<Vec<Entry>> {
    unsafe extern "system" fn window(hwnd: HWND, param: LPARAM) -> i32 {
        if unsafe { IsWindowVisible(hwnd) } != 0 && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null() {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            let pids = unsafe { &mut *(param as *mut HashSet<u32>) };
            pids.insert(pid);
        }
        1
    }
    let mut pids = HashSet::<u32>::new();
    ensure!(
        unsafe { EnumWindows(Some(window), (&mut pids as *mut HashSet<u32>) as isize) } != 0,
        "读取运行窗口失败"
    );
    let own = std::env::current_exe()?
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let mut names = BTreeSet::new();
    for (pid, name) in crate::profiles::process_list()? {
        let lower = name.to_lowercase();
        if pids.contains(&pid)
            && lower != own
            && lower != "explorer.exe"
            && lower != "radeontuner.exe"
        {
            names.insert((name.clone(), name));
        }
    }
    Ok(names.into_iter().collect())
}
