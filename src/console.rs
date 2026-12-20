//! Cross-platform console setup.
//!
//! On Windows, legacy `cmd.exe` / PowerShell consoles need two things to render KUMO properly:
//! UTF-8 output (for Persian text, box drawing and emoji) and virtual-terminal processing
//! (for ANSI colours). Modern Windows Terminal already enables ANSI, but double-clicking the
//! executable uses the classic console host, so we opt in programmatically. No external crates.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    type Handle = *mut c_void;
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5; // (DWORD)-11
    const INVALID_HANDLE_VALUE: isize = -1;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    const UTF8_CODE_PAGE: u32 = 65_001;

    #[link(name = "kernel32")]
    #[allow(non_snake_case)]
    extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> Handle;
        fn GetConsoleMode(h_console: Handle, lp_mode: *mut u32) -> i32;
        fn SetConsoleMode(h_console: Handle, dw_mode: u32) -> i32;
        fn SetConsoleOutputCP(w_code_page_id: u32) -> i32;
        fn SetConsoleCP(w_code_page_id: u32) -> i32;
    }

    static ANSI_ENABLED: AtomicBool = AtomicBool::new(false);

    pub fn init() {
        // SAFETY: plain Win32 calls with valid pointers/constants; failures are non-fatal.
        unsafe {
            let _ = SetConsoleOutputCP(UTF8_CODE_PAGE);
            let _ = SetConsoleCP(UTF8_CODE_PAGE);
            let handle = GetStdHandle(STD_OUTPUT_HANDLE);
            if !handle.is_null() && handle as isize != INVALID_HANDLE_VALUE {
                let mut mode: u32 = 0;
                if GetConsoleMode(handle, &mut mode) != 0
                    && SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
                {
                    ANSI_ENABLED.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    pub fn ansi_enabled() -> bool {
        ANSI_ENABLED.load(Ordering::Relaxed)
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn init() {}
    pub fn ansi_enabled() -> bool {
        false
    }
}

/// Enable UTF-8 console output and ANSI colours where possible (Windows only; no-op elsewhere).
pub fn init() {
    imp::init();
}

/// Whether ANSI escape sequences can be used on this console.
pub fn ansi_enabled() -> bool {
    imp::ansi_enabled()
}
