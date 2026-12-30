//! The content index of Pounce: finds words inside text, code, PDF and Office files, pictures and scans. One low-priority
//! program without admin rights writes it (`crawl`), the search window reads it (`store`).

pub mod crawl;
pub mod eyes;
pub mod store;
pub mod text;

use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

/// Ends this program at once. The libraries of Windows that draw PDFs and recognise text could crash when they are told to
/// end in the middle of a page. The index stays whole.
pub fn end(code: u32) -> ! {
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), code) };
    std::process::abort()
}
