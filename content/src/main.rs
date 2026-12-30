//! The content indexer: "pounce-content <process>" works for as long as that process runs. The search window starts it.
#![windows_subsystem = "windows"]

use pounce_content::{
    end,
    crawl::{Crawler, Places},
    store::{Store, folder},
};
use std::{env, thread, time::Duration};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::{
            CreateMutexW, GetCurrentProcess, GetCurrentThread, IDLE_PRIORITY_CLASS, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, SetPriorityClass, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, WaitForSingleObject,
        },
    },
    core::w,
};

fn main() {
    let Some(parent) = env::args().nth(1).and_then(|a| a.parse().ok()) else { end(1) };
    unsafe {
        let _mutex = CreateMutexW(None, false, w!(r"Local\PounceContent"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            end(4);
        }
        let Ok(parent) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent) else { end(0) };
        let parent = parent.0 as usize;
        thread::spawn(move || {
            WaitForSingleObject(windows::Win32::Foundation::HANDLE(parent as *mut _), INFINITE);
            end(0);
        });
        let _ = SetPriorityClass(GetCurrentProcess(), IDLE_PRIORITY_CLASS);
        // also lets everyone else use the drives first
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
    let Ok(store) = Store::create(&folder()) else { end(2) };
    let mut c = Crawler::new(store, Places::of_this_pc(), true);
    c.end_when_stuck();
    loop {
        if c.look_around().and_then(|()| c.follow(None)).is_err() {
            thread::sleep(Duration::from_secs(60)); // a full drive, for example
            end(2);
        }
    }
}
