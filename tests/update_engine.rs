#[allow(dead_code)]
#[path = "../src/update/manifest.rs"]
mod manifest;
#[allow(dead_code)]
#[path = "../src/update/swap.rs"]
mod swap;
#[allow(dead_code)]
#[path = "../src/update/engine.rs"]
mod engine;

use ed25519_dalek::{Signer, SigningKey};
use engine::{ReleaseConfig, ReleaseTransport, check_release, combine_outcomes, available_version, needs_update};
use manifest::{hex, sha256_hex};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

struct FakeTransport {
    files: HashMap<String, Vec<u8>>,
}

impl ReleaseTransport for FakeTransport {
    fn fetch(&self, url: &str, dst: &Path) -> Result<(), String> {
        let bytes = self.files.get(url).ok_or_else(|| format!("missing mock url: {url}"))?;
        fs::write(dst, bytes).map_err(|e| e.to_string())
    }
}

fn temp_root(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("winrust-engine-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn build_release(base: &str, version: &str, assets: &[(&str, &[u8])]) -> (FakeTransport, String) {
    let key = SigningKey::from_bytes(&[11; 32]);
    let mut manifest_text = format!("winrust-manifest 1\nversion {version}\n");
    let mut files = HashMap::new();
    for &(name, body) in assets {
        manifest_text.push_str(&format!("{} {name}\n", sha256_hex(body)));
        files.insert(format!("{base}/download/{version}/{}", name.replace(' ', ".")), body.to_vec());
    }
    let sig = hex(&key.sign(manifest_text.as_bytes()).to_bytes());
    files.insert(format!("{base}/latest/download/manifest.txt"), manifest_text.into_bytes());
    files.insert(format!("{base}/latest/download/manifest.sig"), sig.into_bytes());
    (FakeTransport { files }, hex(key.verifying_key().as_bytes()))
}

fn copy_place(src: &Path, dst: &Path) -> Result<(), String> {
    fs::copy(src, dst).map(|_| ()).map_err(|e| e.to_string())
}

#[test]
fn swaps_outdated_exe_installs_companion_and_records_version() {
    let root = temp_root("ok");
    let (work, home, bar) = (root.join("work"), root.join("home"), root.join("topbar"));
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&bar).unwrap();
    fs::write(home.join("version.txt"), "v0.8.6").unwrap();
    fs::write(bar.join("topbar.exe"), b"old-topbar").unwrap();

    let base = "https://example.test/releases";
    let (transport, pubkey) = build_release(base, "v0.8.7", &[
        ("topbar.exe", b"new-topbar"),
        ("oxid-settings.exe", b"new-oxid"),
        ("purge.exe", b"not-installed"),
    ]);
    let resolve = |name: &str| match name {
        "topbar.exe" | "oxid-settings.exe" => vec![bar.join(name)],
        "purge.exe" => vec![root.join("purge").join(name)],
        _ => vec![],
    };

    let cfg = ReleaseConfig { base, work: &work, home: &home, running_own: None, key: &pubkey, approved: None };
    let msg = check_release(&cfg, &transport, &resolve, &copy_place).unwrap();
    assert!(msg.contains("topbar.exe") && msg.contains("oxid-settings.exe"));
    assert!(!msg.contains("purge.exe"));
    assert_eq!(fs::read(bar.join("topbar.exe")).unwrap(), b"new-topbar");
    assert_eq!(fs::read(bar.join("oxid-settings.exe")).unwrap(), b"new-oxid");
    assert!(!root.join("purge").join("purge.exe").exists());
    assert_eq!(fs::read_to_string(home.join("version.txt")).unwrap(), "v0.8.7");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn refuses_rollback_and_hash_mismatch_without_advancing_version_marker() {
    let root = temp_root("guards");
    let (work, home, bar) = (root.join("work"), root.join("home"), root.join("topbar"));
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&bar).unwrap();
    fs::write(home.join("version.txt"), "v0.8.7").unwrap();
    fs::write(bar.join("topbar.exe"), b"current").unwrap();

    let base = "https://example.test/releases";
    let (old_transport, pubkey) = build_release(base, "v0.8.6", &[("topbar.exe", b"downgrade")]);
    let resolve = |name: &str| if name == "topbar.exe" { vec![bar.join(name)] } else { vec![] };
    let cfg = ReleaseConfig { base, work: &work, home: &home, running_own: None, key: &pubkey, approved: None };
    assert!(check_release(&cfg, &old_transport, &resolve, &copy_place).is_err());
    assert_eq!(fs::read(bar.join("topbar.exe")).unwrap(), b"current");

    // Tampered asset fails SHA-256 check and must not advance version.txt
    let (mut bad_transport, pubkey) = build_release(base, "v0.8.8", &[("topbar.exe", b"good")]);
    bad_transport.files.insert(format!("{base}/download/v0.8.8/topbar.exe"), b"tampered".to_vec());
    let cfg = ReleaseConfig { base, work: &work, home: &home, running_own: None, key: &pubkey, approved: None };
    assert!(check_release(&cfg, &bad_transport, &resolve, &copy_place).is_err());
    assert_eq!(fs::read(bar.join("topbar.exe")).unwrap(), b"current");
    assert_eq!(fs::read_to_string(home.join("version.txt")).unwrap(), "v0.8.7");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn available_version_only_reports_strictly_newer_releases() {
    let root = temp_root("vercheck");
    let base = "https://example.test/releases";
    let (transport, pubkey) = build_release(base, "v0.8.8", &[]);
    assert_eq!(available_version(base, &root, &pubkey, "v0.8.7", &transport).unwrap().as_deref(), Some("v0.8.8"));
    assert_eq!(available_version(base, &root, &pubkey, "v0.8.8", &transport).unwrap(), None);
    assert_eq!(available_version(base, &root, &pubkey, "v0.8.9", &transport).unwrap(), None);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn unreadable_target_returns_error_and_does_not_advance_version_marker() {
    let root = temp_root("readerr");
    let (work, home, bar) = (root.join("work"), root.join("home"), root.join("topbar"));
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&home).unwrap();
    // A directory at the target path triggers a non-NotFound read error in fs::read
    fs::create_dir_all(bar.join("topbar.exe")).unwrap();
    fs::write(home.join("version.txt"), "v0.8.7").unwrap();

    assert!(needs_update("topbar.exe", &bar.join("topbar.exe"), &sha256_hex(b"new")).is_err());

    let base = "https://example.test/releases";
    let (transport, pubkey) = build_release(base, "v0.8.8", &[("topbar.exe", b"new")]);
    let resolve = |name: &str| if name == "topbar.exe" { vec![bar.join(name)] } else { vec![] };
    let cfg = ReleaseConfig { base, work: &work, home: &home, running_own: None, key: &pubkey, approved: None };
    assert!(check_release(&cfg, &transport, &resolve, &copy_place).is_err());
    assert_eq!(fs::read_to_string(home.join("version.txt")).unwrap(), "v0.8.7");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn combine_outcomes_preserves_stage1_message_and_surfaces_stage2_errors() {
    assert_eq!(combine_outcomes(Ok("v0.8.8: updated WinRust.exe".into()), Ok(String::new())), Ok("v0.8.8: updated WinRust.exe".into()));
    assert_eq!(combine_outcomes(Ok("v0.8.8: updated WinRust.exe".into()), Ok("v0.8.8: updated topbar.exe".into())), Ok("v0.8.8: updated WinRust.exe; v0.8.8: updated topbar.exe".into()));
    assert_eq!(combine_outcomes(Ok(String::new()), Ok("v0.8.8: updated topbar.exe".into())), Ok("v0.8.8: updated topbar.exe".into()));
    assert_eq!(combine_outcomes(Ok("v0.8.8: updated WinRust.exe".into()), Err("topbar.exe: busy".into())), Err("v0.8.8: updated WinRust.exe; topbar.exe: busy".into()));
    assert_eq!(combine_outcomes(Err("curl failed".into()), Ok(String::new())), Err("curl failed".into()));
}

#[test]
fn manual_check_requires_consent_and_pins_the_version() {
    let work = temp_root("manual");
    let base = "https://example.test/releases";
    let (transport, key) = build_release(base, "v0.8.8", &[]);
    let check = |current| engine::available_version(base, &work, &key, current, &transport);
    let never = |_: &str| -> Result<String, String> { panic!("unexpected installation") };
    assert!(engine::manual_update(check("v0.8.7"), |_| false, never).unwrap().is_none());
    assert!(engine::manual_update(check("v0.8.8"), |_| panic!(), never).unwrap().is_none());
    assert!(engine::manual_update(Err("offline".into()), |_| panic!(), never).is_err());
    assert_eq!(engine::manual_update(check("v0.8.7"), |_| true, |v| Ok(v.into())).unwrap().as_deref(), Some("v0.8.8"));
    let cfg = ReleaseConfig { base, work: &work, home: &work, running_own: None, key: &key, approved: Some("v0.8.9") };
    assert!(check_release(&cfg, &transport, &|_| panic!(), &copy_place).is_err());
    assert!(!work.join("version.txt").exists());
    fs::remove_dir_all(work).unwrap();
}
