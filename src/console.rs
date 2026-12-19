//! Keeps Windows console windows out of the way of the graphical app.
//! The program stays a console executable so `--send`, `--render` and `--mcp-stdio` work in a terminal.

/// Starts a command-line helper (FFmpeg, nvidia-smi, tasklist) without flashing a console window.
pub fn quiet_command(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
}

/// Closes the console Windows opened for a double-clicked launch. A terminal the user started
/// the app from is shared with the shell, so it is left alone.
#[cfg(windows)]
pub fn detach_if_own_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn GetStdHandle(kind: u32) -> isize;
        fn SetStdHandle(kind: u32, handle: isize) -> i32;
        fn GetConsoleMode(handle: isize, mode: *mut u32) -> i32;
        fn FreeConsole() -> i32;
    }
    let mut ids = [0u32; 2];
    unsafe {
        if GetConsoleProcessList(ids.as_mut_ptr(), 2) != 1 {
            return;
        }
        // Clear only console handles (redirected files keep working) so a later file cannot
        // reuse a stale handle value and receive log text.
        for kind in [-10i32 as u32, -11i32 as u32, -12i32 as u32] {
            let mut mode = 0;
            if GetConsoleMode(GetStdHandle(kind), &mut mode) != 0 {
                SetStdHandle(kind, 0);
            }
        }
        FreeConsole();
    }
}
#[cfg(not(windows))]
pub fn detach_if_own_console() {}

/// Reports a failed window start, which would otherwise be invisible without a console.
#[cfg(windows)]
pub fn show_error(text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(window: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, caption) = (wide(text), wide("Dynamics Lab"));
    unsafe { MessageBoxW(0, text.as_ptr(), caption.as_ptr(), 0x10) };
}
#[cfg(not(windows))]
pub fn show_error(_text: &str) {}
