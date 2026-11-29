//! Shows a folder or a text file to the user with Windows' own Explorer and Notepad, started by
//! their full path in the Windows folders: a bare program name is looked for beside this program
//! first, where another file of that name could be waiting.

use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};

/// `name` in the Windows folder, or with `system` in its System32 folder.
fn windows_program(name: &str, system: bool) -> Option<PathBuf> {
    let mut buffer = [0u16; 260];
    // Safety: the buffer is passed with its length and outlives the call.
    let n = unsafe { if system { GetSystemDirectoryW(Some(&mut buffer)) } else { GetWindowsDirectoryW(Some(&mut buffer)) } } as usize;
    (n > 0 && n < buffer.len()).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buffer[..n])).join(name))
}

/// Opens `dir` in Explorer.
pub fn folder(dir: &Path) {
    if let Some(explorer) = windows_program("explorer.exe", false) {
        let _ = Command::new(explorer).arg(dir).spawn();
    }
}

/// Opens the folder of `file` in Explorer with the file selected.
pub fn select(file: &Path) {
    if let Some(explorer) = windows_program("explorer.exe", false) {
        // Explorer takes the path quoted after the comma, not the switch quoted whole.
        let _ = Command::new(explorer).raw_arg(format!("/select,\"{}\"", file.display())).spawn();
    }
}

/// Opens `path` in Notepad.
pub fn text_file(path: &Path) {
    if let Some(notepad) = windows_program("notepad.exe", true) {
        let _ = Command::new(notepad).arg(path).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::windows_program;

    #[test]
    fn programs_are_in_the_windows_folders() {
        for (name, system) in [("explorer.exe", false), ("notepad.exe", true)] {
            let path = windows_program(name, system).expect("Windows folder");
            assert!(path.is_absolute() && path.is_file(), "{}", path.display());
        }
    }
}
