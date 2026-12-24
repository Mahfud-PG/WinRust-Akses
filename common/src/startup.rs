//! Windows Run keys, Startup folders, and Task Manager's StartupApproved flag codec.
use std::{collections::HashSet, path::PathBuf};

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN32_KEY: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
pub const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

const REG_BINARY: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    HkcuRun,
    HklmRun,
    HklmRun32,
    HkcuStartupFolder,
    HklmStartupFolder,
}

impl Scope {
    pub fn is_hklm(self) -> bool {
        matches!(self, Self::HklmRun | Self::HklmRun32 | Self::HklmStartupFolder)
    }

    pub fn run_path(self) -> Option<String> {
        match self {
            Self::HkcuRun => Some(format!(r"HKCU\{RUN_KEY}")),
            Self::HklmRun => Some(format!(r"HKLM\{RUN_KEY}")),
            Self::HklmRun32 => Some(format!(r"HKLM\{RUN32_KEY}")),
            Self::HkcuStartupFolder | Self::HklmStartupFolder => None,
        }
    }

    pub fn approved_path(self) -> String {
        let hive = if self.is_hklm() { "HKLM" } else { "HKCU" };
        let sub = match self {
            Self::HkcuRun | Self::HklmRun => "Run",
            Self::HklmRun32 => "Run32",
            Self::HkcuStartupFolder | Self::HklmStartupFolder => "StartupFolder",
        };
        format!(r"{hive}\{APPROVED_KEY}\{sub}")
    }

    pub fn folder_path(self) -> Option<PathBuf> {
        let var = match self {
            Self::HkcuStartupFolder => "APPDATA",
            Self::HklmStartupFolder => "ProgramData",
            _ => return None,
        };
        std::env::var_os(var).map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    }
}

/// StartupApproved entries are enabled when missing or when their first byte is even (02, 06).
pub fn is_flag_enabled(flag: Option<u8>) -> bool {
    flag.is_none_or(|b| b & 1 == 0)
}

/// Encodes a 12-byte StartupApproved value: flag (02 enabled / 03 disabled) and disable FILETIME.
pub fn encode_approved(enabled: bool, filetime: u64) -> [u8; 12] {
    let mut v = [0u8; 12];
    v[0] = if enabled { 2 } else { 3 };
    if !enabled {
        v[4..].copy_from_slice(&filetime.to_le_bytes());
    }
    v
}

/// `(name, command)` pairs from a Run key's `reg::values`; whitespace-only commands are dropped.
pub fn parse_run_values(vals: &[(String, u32, Vec<u8>)]) -> Vec<(String, String)> {
    vals.iter()
        .filter_map(|(n, ty, b)| Some((n.clone(), crate::reg::text(*ty, b)?.trim().to_string())).filter(|(_, v)| !v.is_empty()))
        .collect()
}

/// Lowercased names disabled in Task Manager's Startup tab (`REG_BINARY` with odd first byte).
pub fn parse_disabled(vals: &[(String, u32, Vec<u8>)]) -> HashSet<String> {
    vals.iter()
        .filter(|(_, ty, b)| *ty == REG_BINARY && !is_flag_enabled(b.first().copied()))
        .map(|(n, _, _)| n.to_lowercase())
        .collect()
}

/// Deduplicates startup commands case-insensitively while preserving the first occurrence.
pub fn dedup_commands(mut cmds: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    cmds.retain(|c| seen.insert(c.to_lowercase()));
    cmds
}

pub fn is_approved(scope: Scope, name: &str) -> bool {
    let flag = crate::reg::raw(&scope.approved_path(), Some(name))
        .filter(|(ty, _)| *ty == REG_BINARY)
        .and_then(|(_, b)| b.first().copied());
    is_flag_enabled(flag)
}

pub fn disabled_names(scope: Scope) -> HashSet<String> {
    parse_disabled(&crate::reg::values(&scope.approved_path()))
}

pub fn set_approved(scope: Scope, name: &str, enabled: bool) -> Result<(), u32> {
    use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    let mut ft = unsafe { std::mem::zeroed() };
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    let filetime = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    let value = encode_approved(enabled, filetime);
    crate::reg::set_value(&scope.approved_path(), name, REG_BINARY, &value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_paths_match_windows_layout() {
        assert!(!Scope::HkcuRun.is_hklm());
        assert_eq!(Scope::HkcuRun.run_path().as_deref(), Some(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run"));
        assert_eq!(Scope::HkcuRun.approved_path(), r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
        assert!(Scope::HklmRun.is_hklm());
        assert_eq!(Scope::HklmRun.run_path().as_deref(), Some(r"HKLM\Software\Microsoft\Windows\CurrentVersion\Run"));
        assert_eq!(Scope::HklmRun.approved_path(), r"HKLM\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
        assert!(Scope::HklmRun32.is_hklm());
        assert_eq!(Scope::HklmRun32.run_path().as_deref(), Some(r"HKLM\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run"));
        assert_eq!(Scope::HklmRun32.approved_path(), r"HKLM\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32");
        assert!(!Scope::HkcuStartupFolder.is_hklm());
        assert_eq!(Scope::HkcuStartupFolder.run_path(), None);
        assert_eq!(Scope::HkcuStartupFolder.approved_path(), r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder");
        assert!(Scope::HklmStartupFolder.is_hklm());
        assert_eq!(Scope::HklmStartupFolder.run_path(), None);
        assert_eq!(Scope::HklmStartupFolder.approved_path(), r"HKLM\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder");
    }

    #[test]
    fn approved_flags_round_trip() {
        let filetime = 0x0102_0304_0506_0708u64;
        let disabled = encode_approved(false, filetime);
        assert_eq!(disabled[..4], [3, 0, 0, 0]);
        assert_eq!(disabled[4..], filetime.to_le_bytes());
        assert!(!is_flag_enabled(disabled.first().copied()));

        let enabled = encode_approved(true, filetime);
        assert_eq!(enabled, [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(is_flag_enabled(enabled.first().copied()));
        assert!(is_flag_enabled(Some(6)));
        assert!(!is_flag_enabled(Some(7)));
        assert!(is_flag_enabled(None));
    }

    #[test]
    fn reads_run_values_and_drops_empty_or_non_string() {
        let sz = |n: &str, ty: u32, s: &str| (n.to_string(), ty, s.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>());
        let vals = [sz("Foo", 1, "  foo.exe --x  "), sz("Bar", 2, r"%APPDATA%\bar.exe"), sz("Empty", 1, " "), ("Bin".into(), 3, vec![1, 2])];
        assert_eq!(
            parse_run_values(&vals),
            [("Foo".to_string(), "foo.exe --x".to_string()), ("Bar".to_string(), r"%APPDATA%\bar.exe".to_string())]
        );
    }

    #[test]
    fn parses_disabled_binary_entries() {
        let b = |n: &str, d: &[u8]| (n.to_string(), REG_BINARY, d.to_vec());
        let vals = [b("Discord", &[3, 0, 0, 0, 0x6A]), b("OneDrive", &[2, 0, 0, 0]), b("Spotify Web", &[7, 0, 0, 0, 0xFF]), b("Odd", &[6]), b("Junk", &[]), ("Sz".into(), 1, vec![3, 0])];
        let off = parse_disabled(&vals);
        assert!(off.contains("discord") && off.contains("spotify web"));
        assert!(!off.contains("onedrive") && !off.contains("odd") && !off.contains("junk") && !off.contains("sz"));
    }

    #[test]
    fn dedup_commands_keeps_first_case_insensitively() {
        let cmds = vec!["App.exe --a".to_string(), "APP.EXE --a".to_string(), "Other.exe".to_string(), "other.exe".to_string()];
        assert_eq!(dedup_commands(cmds), ["App.exe --a", "Other.exe"]);
    }
}
