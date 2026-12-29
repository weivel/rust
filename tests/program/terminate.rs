//! The platform's terminate signal, sent to a program a test started: SIGTERM on POSIX systems and Ctrl+Break on
//! Windows, which reaches the processes of the sender's console alone, so the child has a console of its own and the
//! test joins it for the moment of the sending.

use std::process::{Child, Command};

#[cfg(unix)]
pub fn on_a_console_of_its_own(command: &mut Command) -> &mut Command {
    command
}

pub fn terminate(child: &Child) {
    Turn::take().terminate(child);
}

/// The turn to send the signal, one test's at a time where the system wants that, kept by a test whose second signal
/// must not wait for another test's.
pub struct Turn {
    /// The test process can be on one child's console alone.
    #[cfg(windows)]
    _alone: std::sync::MutexGuard<'static, ()>,
}

#[cfg(unix)]
impl Turn {
    pub fn take() -> Turn {
        Turn {}
    }

    pub fn terminate(&self, child: &Child) {
        let killed = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .expect("kill runs");
        assert!(killed.success());
    }
}

#[cfg(windows)]
mod console {
    pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    pub const CTRL_BREAK_EVENT: u32 = 1;

    pub type Handler = unsafe extern "system" fn(u32) -> i32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn AttachConsole(process: u32) -> i32;
        pub fn FreeConsole() -> i32;
        pub fn GenerateConsoleCtrlEvent(event: u32, group: u32) -> i32;
        pub fn SetConsoleCtrlHandler(handler: Option<Handler>, add: i32) -> i32;
    }

    pub unsafe extern "system" fn swallow(event: u32) -> i32 {
        i32::from(event == CTRL_BREAK_EVENT)
    }
}

#[cfg(windows)]
pub fn on_a_console_of_its_own(command: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    command.creation_flags(console::CREATE_NO_WINDOW)
}

#[cfg(windows)]
impl Turn {
    pub fn take() -> Turn {
        static ON_A_CHILDS_CONSOLE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        Turn {
            _alone: ON_A_CHILDS_CONSOLE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        }
    }

    pub fn terminate(&self, child: &Child) {
        // SAFETY: each call takes numbers and a handler that stays valid for the life of the process.
        let sent = unsafe {
            console::FreeConsole();
            let sent = console::AttachConsole(child.id()) != 0
                && console::SetConsoleCtrlHandler(Some(console::swallow), 1) != 0
                && console::GenerateConsoleCtrlEvent(console::CTRL_BREAK_EVENT, 0) != 0;
            std::thread::sleep(std::time::Duration::from_millis(200));
            console::FreeConsole();
            sent
        };
        assert!(sent, "the child could not be sent Ctrl+Break");
    }
}
