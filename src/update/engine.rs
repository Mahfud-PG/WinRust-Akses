//! Release update orchestration separated from curl.exe and system paths behind `ReleaseTransport`.
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use winrust_common::tf;

use super::{manifest, swap};
use manifest::{Manifest, VersionAction, sha256_hex, ver, version_action, verify};
use swap::swap_all;

/// Downloads a release artifact from `url` into `dst`.
pub(crate) trait ReleaseTransport {
    fn fetch(&self, url: &str, dst: &Path) -> Result<(), String>;
}

/// Inputs for a single release check run.
pub(crate) struct ReleaseConfig<'a> {
    pub base: &'a str,
    pub work: &'a Path,
    pub home: &'a Path,
    pub running_own: Option<&'a [u64]>,
    pub approved: Option<&'a str>, // manual updates must match the version shown to the user
    pub key: &'a str,
}

/// Whether an installed target should be replaced, or (for newly bundled companions) installed alongside its host plugin.
/// Companion checks assume `resolve_targets` places each companion in the same directory as its host exe.
/// Non-NotFound read errors are surfaced so a locked file is retried rather than silently skipped.
pub(crate) fn needs_update(name: &str, t: &Path, sha: &str) -> Result<bool, String> {
    match fs::read(t) {
        Ok(b) => Ok(sha256_hex(&b) != sha),
        // a companion that a newer release added to an installed plugin (lives in the same folder as its host exe)
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(match name {
            "oxid-settings.exe" => t.parent().is_some_and(|d| d.join("topbar.exe").is_file()),
            "rs-wallpaper.exe" => t.parent().is_some_and(|d| d.join("rust-settings.exe").is_file()),
            _ => false,
        }),
        Err(e) => Err(format!("{}: {e}", t.display())),
    }
}

/// Combines Stage 1 (`check_release`) and Stage 2 (`from_self`) results without dropping either message or error.
pub(crate) fn combine_outcomes(first: Result<String, String>, second: Result<String, String>) -> Result<String, String> {
    match (first, second) {
        (Ok(a), Ok(b)) => {
            if b.is_empty() {
                Ok(a)
            } else if a.is_empty() {
                Ok(b)
            } else {
                Ok(format!("{a}; {b}"))
            }
        }
        (Err(a), Ok(b)) => Err(if b.is_empty() { a } else { format!("{a}; {b}") }),
        (Ok(a), Err(b)) => Err(if a.is_empty() { b } else { format!("{a}; {b}") }),
        (Err(a), Err(b)) => Err(format!("{a}; {b}")),
    }
}

/// Swaps existing targets atomically and copies any newly bundled companion target that is not yet on disk.
pub(crate) fn apply_targets(tmp: &Path, targets: &[PathBuf], place_missing: &impl Fn(&Path, &Path) -> Result<(), String>) -> Result<(), String> {
    let (existing, missing): (Vec<PathBuf>, Vec<PathBuf>) = targets.iter().cloned().partition(|t| t.exists());
    if !existing.is_empty() {
        swap_all(tmp, &existing)?;
    }
    for t in &missing {
        place_missing(tmp, t)?;
    }
    Ok(())
}

fn fetch_manifest(base: &str, work: &Path, key: &str, transport: &impl ReleaseTransport) -> Result<Manifest, String> {
    let (mt, ms) = (work.join("manifest.txt"), work.join("manifest.sig"));
    transport.fetch(&format!("{base}/latest/download/manifest.txt"), &mt)?;
    transport.fetch(&format!("{base}/latest/download/manifest.sig"), &ms)?;
    let text = fs::read(&mt).map_err(|e| e.to_string())?;
    let sig = fs::read_to_string(&ms).map_err(|e| e.to_string())?;
    verify(&text, &sig, key)
}

/// Fetches and verifies the latest signed manifest, returning its version string only when newer than `current_ver`.
pub(crate) fn available_version(base: &str, work: &Path, key: &str, current_ver: &str, transport: &impl ReleaseTransport) -> Result<Option<String>, String> {
    let m = fetch_manifest(base, work, key, transport)?;
    let parse = |v: &str| ver(v).ok_or_else(|| tf!("Неверная версия: {v}", "Invalid version: {v}", tw: "無法辨識版本 {v}"));
    Ok((parse(&m.version)? > parse(current_ver)?).then_some(m.version))
}

/// The read-only probe has no handle to the installer. Only an explicit Yes may enter the apply stage.
pub(crate) fn manual_update(
    probe: Result<Option<String>, String>,
    confirm: impl FnOnce(&str) -> bool,
    apply: impl FnOnce(&str) -> Result<String, String>,
) -> Result<Option<String>, String> {
    match probe? {
        Some(v) if confirm(&v) => apply(&v).map(Some),
        _ => Ok(None),
    }
}

/// Runs one signed-manifest release check and applies any outdated or companion targets.
pub(crate) fn check_release(
    cfg: &ReleaseConfig<'_>,
    transport: &impl ReleaseTransport,
    resolve_targets: &impl Fn(&str) -> Vec<PathBuf>,
    place_missing: &impl Fn(&Path, &Path) -> Result<(), String>,
) -> Result<String, String> {
    let m = fetch_manifest(cfg.base, cfg.work, cfg.key, transport)?;
    if cfg.approved.is_some_and(|v| v != m.version) {
        return Err(winrust_common::t!("Версия изменилась. Проверьте снова.", "Release changed. Check again.", tw: "可用的版本已變更，請重新檢查更新。").into());
    }
    // Only a newer release replaces anything: an older signed manifest is a rollback attack, an equal one would
    // overwrite a local build of the same version.
    let new_v = ver(&m.version).ok_or("manifest version is not like v1.2.3")?;
    let vfile = cfg.home.join("version.txt");
    let recorded = fs::read_to_string(&vfile).ok().and_then(|s| ver(s.trim()));
    match version_action(&new_v, recorded.as_deref(), cfg.running_own) {
        VersionAction::Rollback => {
            return Err(tf!("{}: релиз старше установленного, отказ", "{}: older than the installed release, refused", ja: "{}: インストール済みのリリースより古いため拒否しました", pt: "{}: mais antiga que a versão instalada, recusada", zh: "{}：比已安装的版本旧，已拒绝", es: "{}: es anterior a la versión instalada, rechazada", de: "{}: Version älter als die installierte, abgelehnt", fr: "{} : version antérieure à celle installée, mise à jour refusée", tr: "{}: kurulu sürümden eski; reddedildi", tw: "{}：版本舊於目前已安裝的發行版本，已拒絕", m.version));
        }
        VersionAction::UpToDate => {
            return Ok(tf!("{}: всё актуально", "{}: up to date", ja: "{}: 最新です", pt: "{}: atualizado", zh: "{}：已是最新", es: "{}: al día", de: "{}: auf dem neuesten Stand", fr: "{} : à jour", tr: "{}: güncel", tw: "{}：已是最新版本", m.version));
        }
        VersionAction::Proceed => {}
    }
    let (mut done, mut errs) = (vec![], vec![]);
    for (sha, name) in &m.files {
        let mut stale = vec![];
        let mut read_err = false;
        for t in resolve_targets(name) {
            match needs_update(name, &t, sha) {
                Ok(true) => stale.push(t),
                Ok(false) => {}
                Err(e) => {
                    errs.push(e);
                    read_err = true;
                }
            }
        }
        if read_err || stale.is_empty() {
            continue; // failed to read an installed target, not installed, or already this version
        }
        let tmp = cfg.work.join(name);
        // GitHub turns spaces in asset names into dots
        let got = transport.fetch(&format!("{}/download/{}/{}", cfg.base, m.version, name.replace(' ', ".")), &tmp).and_then(|_| {
            let b = fs::read(&tmp).map_err(|e| e.to_string())?;
            if sha256_hex(&b) == *sha { Ok(()) } else { Err(tf!("{name}: хеш не совпадает с манифестом", "{name}: hash does not match the manifest", ja: "{name}: ハッシュがマニフェストと一致しません", pt: "{name}: o hash não corresponde ao manifesto", zh: "{name}：哈希与清单不匹配", es: "{name}: el hash no coincide con el manifiesto", de: "{name}: Hash stimmt nicht mit dem Manifest überein", fr: "{name} : le hachage ne correspond pas au manifeste", tr: "{name}: hash değeri manifestoyla uyuşmuyor", tw: "{name}：雜湊值與資訊清單不符")) }
        });
        match got.and_then(|_| apply_targets(&tmp, &stale, place_missing)) {
            Ok(()) => done.push(name.as_str()),
            Err(e) => errs.push(e),
        }
    }
    let msg = if done.is_empty() { tf!("{}: всё актуально", "{}: up to date", ja: "{}: 最新です", pt: "{}: atualizado", zh: "{}：已是最新", es: "{}: al día", de: "{}: auf dem neuesten Stand", fr: "{} : à jour", tr: "{}: güncel", tw: "{}：已是最新版本", m.version) } else { tf!("{}: обновлено {}", "{}: updated {}", ja: "{}: {} を更新しました", pt: "{}: atualizado {}", zh: "{}：已更新 {}", es: "{}: actualizado {}", de: "{}: {} aktualisiert", fr: "{} : {} mis à jour", tr: "{}: {} güncellendi", tw: "{}：已更新 {}", m.version, done.join(", ")) };
    if errs.is_empty() {
        fs::write(&vfile, &m.version).map_err(|e| format!("{msg}; version.txt: {e}"))?; // failed files are retried: the version is recorded only when all went through
        Ok(msg)
    } else {
        Err(format!("{msg}; {}", errs.join("; ")))
    }
}
