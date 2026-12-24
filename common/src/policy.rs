//! Group Policy (GPO) values that WinRust must honor.
//!
//! WinRust replaces parts of the Windows shell (Explorer as folder handler / shell, the taskbar).
//! When an administrator has set these through GPO, WinRust must not fight them: it leaves the
//! GPO-managed value in place and tells the user.
//!
//! The registry paths follow the documented policy locations:
//! - `HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\System\Shell` (Custom User Interface)
//! - `HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer\NoSetTaskbar`

/// What the GPO says about the shell and the taskbar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShellPolicy {
    /// The shell program a GPO prescribes (e.g. "explorer.exe" or a custom exe). None when unset.
    pub custom_shell: Option<String>,
    /// True when the "Prevent changes to Taskbar and Start Menu Settings" policy is on.
    pub no_set_taskbar: bool,
}

/// Reads the policy values for the signed-in user (honors WINRUST_SID like the rest of winrust-common).
pub fn read_shell_policy() -> ShellPolicy {
    let custom_shell = crate::reg::get_text(
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\System",
        "Shell",
    )
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
    let no_set_taskbar = crate::reg::get_dword(
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer",
        "NoSetTaskbar",
    )
    .map(|v| v != 0)
    .unwrap_or(false);
    ShellPolicy {
        custom_shell,
        no_set_taskbar,
    }
}

/// True when a GPO pins the shell to a program other than Explorer: WinRust must not replace it.
pub fn shell_is_gpo_managed(policy: &ShellPolicy) -> bool {
    match policy.custom_shell.as_deref() {
        None => false,
        Some(s) => {
            let s = s.trim().trim_matches('"').to_ascii_lowercase();
            !s.is_empty() && s != "explorer.exe" && s != "explorer"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_policy_is_not_managed() {
        let p = ShellPolicy::default();
        assert!(!shell_is_gpo_managed(&p));
        assert!(!p.no_set_taskbar);
    }

    #[test]
    fn explorer_shell_is_not_managed() {
        let p = ShellPolicy {
            custom_shell: Some("explorer.exe".into()),
            no_set_taskbar: false,
        };
        assert!(!shell_is_gpo_managed(&p));
    }

    #[test]
    fn quoted_explorer_is_not_managed() {
        let p = ShellPolicy {
            custom_shell: Some("\"explorer.exe\"".into()),
            no_set_taskbar: false,
        };
        assert!(!shell_is_gpo_managed(&p));
    }

    #[test]
    fn custom_shell_is_managed() {
        let p = ShellPolicy {
            custom_shell: Some(r"C:\kiosk\app.exe".into()),
            no_set_taskbar: true,
        };
        assert!(shell_is_gpo_managed(&p));
        assert!(p.no_set_taskbar);
    }

    #[test]
    fn empty_shell_is_not_managed() {
        let p = ShellPolicy {
            custom_shell: Some("   ".into()),
            no_set_taskbar: false,
        };
        assert!(!shell_is_gpo_managed(&p));
    }
}
