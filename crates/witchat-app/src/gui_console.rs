//! witchat.exe is one console-subsystem binary for the GUI and for `--scan`,
//! `--relay`, `--diag`. Started from Explorer, a shortcut, or autostart,
//! Windows gives it a console of its own, which then shows the stdout log
//! beside the window. Closing that console also ends the GUI without drop
//! code, so Bluetooth stays held. Let it go when no one else is attached.
//! Started from a shell, the console is shared and stays, logs included.

/// True when the console has no client other than this process, so it was
/// made for this launch and nobody is reading it.
#[cfg_attr(not(windows), allow(dead_code))]
fn console_is_ours_alone(attached_processes: u32) -> bool {
    attached_processes == 1
}

#[cfg(windows)]
pub fn release_if_unshared() {
    use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};

    let mut ids = [0u32; 2];
    // SAFETY: the buffer outlives the call. 0 means no console is attached.
    let attached = unsafe { GetConsoleProcessList(&mut ids) };
    if attached == 0 || !console_is_ours_alone(attached) {
        return;
    }
    // stdout writes after this are dropped by std (invalid handle); the log
    // file layer is unaffected.
    if let Err(err) = unsafe { FreeConsole() } {
        tracing::warn!(%err, "could not release the startup console; it stays open beside the window");
    }
}

/// Linux has no console a GUI launch creates on its own.
#[cfg(not(windows))]
pub fn release_if_unshared() {}

#[cfg(test)]
mod tests {
    use super::console_is_ours_alone;

    #[test]
    fn only_a_console_with_one_client_is_released() {
        assert!(console_is_ours_alone(1));
        assert!(!console_is_ours_alone(2), "launched from a shell: keep it");
        assert!(!console_is_ours_alone(3));
    }
}
