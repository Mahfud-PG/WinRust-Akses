//! rust-explorer: Ctrl+Z / Ctrl+Y — undo and redo file operations made through this window
//! (rename, new folder / file, delete to the Recycle Bin, and paste when the destination is known).
//! (split out of main.rs; shares its items through `super::*`).

use super::*;
use std::cell::Cell;

const MAX: usize = 64;

#[derive(Clone)]
pub(super) enum UndoAction {
    Rename { from: PathBuf, to: PathBuf }, // undo: to -> from; redo: from -> to
    Recycle(Vec<recycle::Item>), // undo: put the $R files back; redo: delete the originals again
    Created { path: PathBuf, dir: bool }, // undo: remove; redo: create the same kind again
    Move(Vec<(PathBuf, PathBuf)>), // (original, now): undo moves back; redo moves forward
    Copy(Vec<(PathBuf, PathBuf)>), // (source, destination): undo deletes destinations; redo copies again
}

struct UndoStack<T> {
    items: Vec<T>,
    redo: Vec<T>,
    blocked: bool,
    generation: u64, // bumped when an unsupported operation clears the undo history
    redo_generation: u64, // bumped whenever a new operation/unsupported op invalidates redo
}

enum Take<T> {
    Empty,
    Unsupported,
    Action { index: usize, generation: u64, action: T },
}

impl<T> UndoStack<T> {
    const fn new() -> Self {
        Self { items: Vec::new(), redo: Vec::new(), blocked: false, generation: 0, redo_generation: 0 }
    }

    fn record(&mut self, action: T) {
        self.items.push(action);
        if self.items.len() > MAX { self.items.remove(0); }
        self.redo.clear();
        self.redo_generation = self.redo_generation.wrapping_add(1);
    }

    fn record_unsupported(&mut self) {
        self.items.clear();
        self.redo.clear();
        self.blocked = true;
        self.generation = self.generation.wrapping_add(1);
        self.redo_generation = self.redo_generation.wrapping_add(1);
    }

    fn push_undo(&mut self, action: T) {
        self.items.push(action);
        if self.items.len() > MAX { self.items.remove(0); }
    }

    fn push_redo(&mut self, action: T) {
        self.redo.push(action);
        if self.redo.len() > MAX { self.redo.remove(0); }
    }

    fn take(&mut self) -> Take<T> {
        if let Some(action) = self.items.pop() {
            return Take::Action { index: self.items.len(), generation: self.generation, action };
        }
        if self.blocked {
            self.blocked = false;
            self.items.clear();
            self.redo.clear();
            self.redo_generation = self.redo_generation.wrapping_add(1);
            return Take::Unsupported;
        }
        Take::Empty
    }

    fn restore(&mut self, index: usize, generation: u64, action: T) {
        // An unsupported operation finished while this one was executing: it cleared everything, including us.
        if generation != self.generation { return; }
        self.items.insert(index.min(self.items.len()), action);
        while self.items.len() > MAX { self.items.remove(0); }
    }

    fn take_redo(&mut self) -> Take<T> {
        if let Some(action) = self.redo.pop() {
            return Take::Action { index: self.redo.len(), generation: self.redo_generation, action };
        }
        Take::Empty
    }

    fn restore_redo(&mut self, index: usize, generation: u64, action: T) {
        // A new operation (or an unsupported one) happened while this redo was executing: its redo history is gone.
        if generation != self.redo_generation { return; }
        self.redo.insert(index.min(self.redo.len()), action);
        while self.redo.len() > MAX { self.redo.remove(0); }
    }
}

enum HistoryEvent {
    Action(UndoAction),
    Unsupported,
}

thread_local! {
    static STACK: RefCell<UndoStack<UndoAction>> = const { RefCell::new(UndoStack::new()) };
    static OPERATING: Cell<bool> = const { Cell::new(false) }; // undo or redo is pumping Shell messages
    static PENDING: RefCell<Vec<HistoryEvent>> = const { RefCell::new(Vec::new()) };
}

/// Apply history changes produced while an undo/redo was pumping messages (a background job can finish then).
fn drain_pending() {
    let events = PENDING.with_borrow_mut(std::mem::take);
    for event in events {
        match event {
            HistoryEvent::Action(action) => STACK.with_borrow_mut(|s| s.record(action)),
            HistoryEvent::Unsupported => STACK.with_borrow_mut(|s| s.record_unsupported()),
        }
    }
}

pub(super) fn record(action: UndoAction) {
    if OPERATING.get() {
        PENDING.with_borrow_mut(|p| p.push(HistoryEvent::Action(action)));
    } else {
        STACK.with_borrow_mut(|s| s.record(action));
    }
}

/// An operation we cannot reverse: clear the older history and redo immediately, and remember that the next
/// Ctrl+Z should explain why nothing older can be undone.
pub(super) fn record_unsupported() {
    if OPERATING.get() {
        PENDING.with_borrow_mut(|p| p.push(HistoryEvent::Unsupported));
    } else {
        STACK.with_borrow_mut(|s| s.record_unsupported());
    }
}

pub(super) fn record_created(path: &Path, dir: bool) {
    record(UndoAction::Created { path: path.to_path_buf(), dir });
}

fn rename_action(from: &Path, new: &str) -> Option<UndoAction> {
    from.file_name().is_some_and(|n| n != std::ffi::OsStr::new(new)).then(|| UndoAction::Rename { from: from.to_path_buf(), to: from.with_file_name(new) })
}

pub(super) fn record_rename(from: &Path, new: &str) {
    if let Some(action) = rename_action(from, new) {
        record(action);
    }
}

/// `paths` moved / copied into `dir` by the shell; remembers the destinations when the result is unambiguous
/// (local paths, no name clash: the shell asks about those, so the new name is not known here).
/// true = all of it was done; false = the shell failed or the user cancelled.
pub(super) fn shell_paste(h: HWND, cut: bool, paths: &[PathBuf], dir: &Path) -> bool {
    let plan: Vec<(PathBuf, PathBuf)> = if jobs::clashes(paths, dir) {
        Vec::new()
    } else {
        paths.iter().filter_map(|p| p.file_name().map(|n| (p.clone(), dir.join(n)))).collect()
    };
    let outcome = sh::fileop(h, if cut { sh::Op::Move } else { sh::Op::Copy }, paths, &dir.to_path_buf());
    let done = matches!(outcome, sh::Outcome::Done);
    match outcome {
        sh::Outcome::Done => {
            if plan.len() == paths.len() && plan.iter().all(|(src, dst)| !pins::same_path(src, dst) && fs::symlink_metadata(dst).is_ok()) {
                if cut { record(UndoAction::Move(plan)); }
                else { record(UndoAction::Copy(plan)); }
            } else {
                record_unsupported();
            }
        }
        sh::Outcome::Cancelled => {} // the user cancelled the shell prompt: nothing happened, nothing to record
        sh::Outcome::Failed(_) => {
            // The shell reports its own failure, but it may have completed part of the batch before failing.
            if plan.iter().any(|(src, dst)| fs::symlink_metadata(dst).is_ok() || (cut && fs::symlink_metadata(src).is_err())) {
                record_unsupported();
            }
        }
    }
    done
}

/// Moves items into a folder through the shell and records the undo (drag onto a folder icon, a tab, ...).
pub(super) fn move_to(h: HWND, paths: &[PathBuf], dir: &Path) {
    shell_paste(h, true, paths, dir);
}

/// Delete to the Recycle Bin through the shell. The progress sink reports the recycle-bin items created by this
/// operation, so there is no full "scan every drive before and after" on the UI thread.
/// true = all of it was deleted; false = the shell failed or the user cancelled. Blocks: only for a drop, which has to
/// tell its source what happened; everything else uses `delete_in_background`.
pub(super) fn delete_to_bin(h: HWND, paths: &[PathBuf], _dir: &Path) -> bool {
    let (done, history) = recycle_paths(h, paths);
    match history {
        Some(HistoryEvent::Action(action)) => record(action),
        Some(HistoryEvent::Unsupported) => record_unsupported(),
        None => {}
    }
    done
}

/// A synchronous recycle-bin delete with no dialog (a drop onto the bin, redo of a recycle action).
fn recycle_delete_once(h: HWND, paths: &[PathBuf]) -> sh::DeleteResult {
    use std::sync::atomic::{AtomicBool, AtomicU64};
    let flag = || std::sync::Arc::new(AtomicBool::new(false));
    let count = || std::sync::Arc::new(AtomicU64::new(0));
    sh::delete_recycle(h, paths, flag(), flag(), count())
}

/// The delete itself, on the calling thread: whether all of it was done, and what the undo history should remember.
fn recycle_paths(h: HWND, paths: &[PathBuf]) -> (bool, Option<HistoryEvent>) {
    let r = recycle_delete_once(h, paths);
    if matches!(r.outcome, sh::Outcome::Cancelled) {
        return (false, None);
    }
    let mut fresh: Vec<recycle::Item> = r.new_paths.iter().filter_map(|p| recycle::item_for_data(p)).collect();
    if fresh.is_empty() && !r.deleted.is_empty() {
        // Some shell versions do not expose the new recycle-bin item to the sink: look only on the involved volumes.
        fresh = recycle::list_for(&r.deleted);
    }
    let history = if !fresh.is_empty() {
        Some(HistoryEvent::Action(UndoAction::Recycle(fresh)))
    } else if !r.deleted.is_empty() || (matches!(r.outcome, sh::Outcome::Done) && paths.iter().any(|p| fs::symlink_metadata(p).is_err())) {
        Some(HistoryEvent::Unsupported) // went somewhere we cannot put back (a phone, a permanent delete)
    } else {
        None
    };
    (matches!(r.outcome, sh::Outcome::Done), history)
}

/// Delete to the Recycle Bin on a background thread with the progress dialog: pause, resume and cancel reach the
/// shell through the operation's progress sink; WM_JOB records the undo and reloads.
pub(super) fn delete_in_background(h: HWND, paths: &[PathBuf]) {
    // A phone or camera has no Recycle Bin: asking the shell to recycle a device item fails with
    // "The parameter is incorrect". Windows deletes those for good and asks its own "delete permanently?"
    // question, so the portable paths go through the shell's plain delete while the local ones still go to the bin.
    let (portable, local): (Vec<PathBuf>, Vec<PathBuf>) = paths.iter().cloned().partition(|p| sh::is_portable(p));
    if !local.is_empty() {
        let _ = jobs::recycle_delete(h as isize, local);
    }
    if !portable.is_empty() {
        let _ = sh::fileop(h, sh::Op::Erase, &portable, &PathBuf::new());
        reload(h);
    }
}

/// The last window closed while files are still being deleted: the process stays until they are done.
pub(super) fn wait_for_deletes() {
    while jobs::busy() {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn already_exists_text(path: &Path) -> String {
    tf!("Уже существует: {}", "Already exists: {}", ja: "既に存在します: {}", pt: "Já existe: {}", zh: "已存在：{}", es: "Ya existe: {}", de: "Bereits vorhanden: {}", fr: "Existe déjà : {}", tr: "Zaten var: {}", tw: "已存在：{}", ko: "이미 있습니다: {}", path.display())
}

fn not_found_text(path: &Path) -> String {
    tf!("Не найдено: {}", "Not found: {}", ja: "見つかりません: {}", pt: "Não encontrado: {}", zh: "找不到：{}", es: "No encontrado: {}", de: "Nicht gefunden: {}", fr: "Introuvable : {}", tr: "Bulunamadı: {}", tw: "找不到：{}", ko: "찾을 수 없습니다: {}", path.display())
}

fn moved_missing_text(path: &Path) -> String {
    tf!("Перемещённый объект не найден: {}", "The moved item is no longer there: {}", ja: "移動した項目はもうありません: {}", pt: "O item movido não está mais lá: {}", zh: "找不到被移动的项目：{}", es: "El elemento movido ya no está ahí: {}", de: "Das verschobene Element ist nicht mehr vorhanden: {}", fr: "L’élément déplacé n’est plus là : {}", tr: "Taşınan öğe artık orada değil: {}", tw: "找不到被移動的項目：{}", ko: "이동한 항목이 더 이상 없습니다: {}", path.display())
}

/// Removes a folder / empty file made by New folder / New text document, never anything that has been filled in
/// or replaced by a link since.
fn remove_created(path: &Path) -> Result<(), String> {
    let md = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let kind = md.file_type();
    if kind.is_symlink() {
        return Err(tf!("Объект {} теперь является ссылкой и не был удалён", "The item {} is now a link and was not removed", ja: "項目 {} はリンクになったため削除されませんでした", pt: "O item {} agora é um link e não foi removido", zh: "项目 {} 现在是一个链接，因此未删除", es: "El elemento {} ahora es un vínculo y no se eliminó", de: "Das Element {} ist jetzt eine Verknüpfung und wurde nicht entfernt", fr: "L’élément {} est maintenant un lien et n’a pas été supprimé", tr: "{} artık bir bağlantı olduğu için kaldırılmadı", tw: "項目 {} 現在是連結，因此未刪除", ko: "항목 {}이(가) 이제 링크이므로 삭제하지 않았습니다", path.display()));
    }
    if kind.is_dir() {
        let empty = fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?.next().is_none();
        if !empty { return Err(tf!("Папка {} не пуста", "The folder {} is not empty", ja: "フォルダー {} は空ではありません", pt: "A pasta {} não está vazia", zh: "文件夹 {} 不为空", es: "La carpeta {} no está vacía", de: "Der Ordner {} ist nicht leer", fr: "Le dossier {} n’est pas vide", tr: "{} klasörü boş değil", tw: "資料夾 {} 不是空的", ko: "{} 폴더가 비어 있지 않습니다", path.display())); }
        fs::remove_dir(path).map_err(|e| format!("{}: {e}", path.display()))
    } else if kind.is_file() {
        if md.len() != 0 { return Err(tf!("Файл {} был изменён", "The file {} has been changed", ja: "ファイル {} は変更されています", pt: "O arquivo {} foi alterado", zh: "文件 {} 已被修改", es: "El archivo {} ha cambiado", de: "Die Datei {} wurde geändert", fr: "Le fichier {} a été modifié", tr: "{} dosyası değiştirildi", tw: "檔案 {} 已被修改", ko: "{} 파일이 변경되었습니다", path.display())); }
        fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))
    } else {
        Err(tf!("Объект {} больше не является обычным файлом или папкой", "The item {} is no longer a regular file or folder", ja: "項目 {} は通常のファイルまたはフォルダーではなくなりました", pt: "O item {} não é mais um arquivo ou pasta comum", zh: "项目 {} 不再是普通文件或文件夹", es: "El elemento {} ya no es un archivo o carpeta normal", de: "Das Element {} ist kein normaler Datei- oder Ordner mehr", fr: "L’élément {} n’est plus un fichier ou dossier ordinaire", tr: "{} artık normal bir dosya veya klasör değil", tw: "項目 {} 不再是普通檔案或資料夾", ko: "항목 {}이(가) 더 이상 일반 파일이나 폴더가 아닙니다", path.display()))
    }
}

fn recreate_created(path: &Path, dir: bool) -> Result<(), String> {
    let r = if dir {
        fs::create_dir(path)
    } else {
        fs::OpenOptions::new().write(true).create_new(true).open(path).map(drop)
    };
    r.map_err(|e| format!("{}: {e}", path.display()))
}

/// Same-volume undo/redo move without MOVEFILE_REPLACE_EXISTING: a file that appeared at the destination must never be overwritten.
fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let ok = unsafe { MoveFileExW(wide(from).as_ptr(), wide(to).as_ptr(), 0) };
    if ok != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

enum Step {
    Done,
    Cancelled,
    Failed(String),
}

fn move_back_one(h: HWND, orig: &Path, cur: &Path) -> Step {
    if fs::symlink_metadata(orig).is_ok() { return Step::Failed(already_exists_text(orig)); }
    if fs::symlink_metadata(cur).is_err() { return Step::Failed(moved_missing_text(cur)); }
    let Some(parent) = orig.parent() else { return Step::Failed(orig.display().to_string()); };
    if let Err(e) = fs::create_dir_all(parent) { return Step::Failed(format!("{}: {e}", parent.display())); }
    if jobs::same_volume(cur, orig) {
        match move_no_replace(cur, orig) {
            Ok(()) => Step::Done,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Step::Failed(already_exists_text(orig)),
            Err(e) => Step::Failed(format!("{}: {e}", orig.display())),
        }
    } else {
        // Shell move with the exact destination name: no intermediate "cur_name" that could collide in `parent`.
        match sh::move_as(h, cur, orig) {
            sh::Outcome::Done => Step::Done,
            sh::Outcome::Cancelled => Step::Cancelled,
            sh::Outcome::Failed(e) => Step::Failed(e),
        }
    }
}

fn move_forward_one(h: HWND, orig: &Path, cur: &Path) -> Step {
    if fs::symlink_metadata(orig).is_err() { return Step::Failed(not_found_text(orig)); }
    if fs::symlink_metadata(cur).is_ok() { return Step::Failed(already_exists_text(cur)); }
    let Some(parent) = cur.parent() else { return Step::Failed(cur.display().to_string()); };
    if fs::symlink_metadata(parent).is_err() { return Step::Failed(not_found_text(parent)); }
    if jobs::same_volume(orig, cur) {
        match move_no_replace(orig, cur) {
            Ok(()) => Step::Done,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Step::Failed(already_exists_text(cur)),
            Err(e) => Step::Failed(format!("{}: {e}", cur.display())),
        }
    } else {
        match sh::move_as(h, orig, cur) {
            sh::Outcome::Done => Step::Done,
            sh::Outcome::Cancelled => Step::Cancelled,
            sh::Outcome::Failed(e) => Step::Failed(e),
        }
    }
}

fn move_back(h: HWND, pairs: &[(PathBuf, PathBuf)]) -> UndoOutcome {
    let mut completed = Vec::new();
    let mut remaining = Vec::new();
    let mut errors = Vec::new();
    for (i, pair) in pairs.iter().enumerate() {
        let (orig, cur) = pair;
        match move_back_one(h, orig, cur) {
            Step::Done => completed.push(pair.clone()),
            Step::Cancelled => {
                remaining.extend_from_slice(&pairs[i..]);
                return UndoOutcome { remaining: Some(UndoAction::Move(remaining)), completed: (!completed.is_empty()).then_some(UndoAction::Move(completed)), error: None };
            }
            Step::Failed(e) => {
                errors.push(e);
                remaining.push(pair.clone());
            }
        }
    }
    UndoOutcome {
        remaining: (!remaining.is_empty()).then_some(UndoAction::Move(remaining)),
        completed: (!completed.is_empty()).then_some(UndoAction::Move(completed)),
        error: (!errors.is_empty()).then(|| tf!("Не удалось переместить обратно:\n{}", "Couldn't move back:\n{}", ja: "元に戻せませんでした:\n{}", pt: "Não foi possível mover de volta:\n{}", zh: "无法移回：\n{}", es: "No se pudo mover de vuelta:\n{}", de: "Konnte nicht zurückverschoben werden:\n{}", fr: "Impossible de remettre en place :\n{}", tr: "Geri taşınamadı:\n{}", tw: "無法移回：\n{}", ko: "다시 이동할 수 없습니다:\n{}", errors.join("\n"))),
    }
}

fn move_forward(h: HWND, pairs: &[(PathBuf, PathBuf)]) -> UndoOutcome {
    let mut completed = Vec::new();
    let mut remaining = Vec::new();
    let mut errors = Vec::new();
    for (i, pair) in pairs.iter().enumerate() {
        let (orig, cur) = pair;
        match move_forward_one(h, orig, cur) {
            Step::Done => completed.push(pair.clone()),
            Step::Cancelled => {
                remaining.extend_from_slice(&pairs[i..]);
                return UndoOutcome { remaining: Some(UndoAction::Move(remaining)), completed: (!completed.is_empty()).then_some(UndoAction::Move(completed)), error: None };
            }
            Step::Failed(e) => {
                errors.push(e);
                remaining.push(pair.clone());
            }
        }
    }
    UndoOutcome {
        remaining: (!remaining.is_empty()).then_some(UndoAction::Move(remaining)),
        completed: (!completed.is_empty()).then_some(UndoAction::Move(completed)),
        error: (!errors.is_empty()).then(|| errors.join("\n")),
    }
}

fn copy_forward_one(h: HWND, src: &Path, dst: &Path) -> Step {
    if fs::symlink_metadata(src).is_err() { return Step::Failed(not_found_text(src)); }
    if fs::symlink_metadata(dst).is_ok() { return Step::Failed(already_exists_text(dst)); }
    let Some(parent) = dst.parent() else { return Step::Failed(dst.display().to_string()); };
    if fs::symlink_metadata(parent).is_err() { return Step::Failed(not_found_text(parent)); }
    match sh::copy_as(h, src, dst) {
        sh::Outcome::Done => Step::Done,
        sh::Outcome::Cancelled => Step::Cancelled,
        sh::Outcome::Failed(e) => Step::Failed(e),
    }
}

fn copy_forward(h: HWND, pairs: &[(PathBuf, PathBuf)]) -> UndoOutcome {
    let mut completed = Vec::new();
    let mut remaining = Vec::new();
    let mut errors = Vec::new();
    for (i, pair) in pairs.iter().enumerate() {
        let (src, dst) = pair;
        match copy_forward_one(h, src, dst) {
            Step::Done => completed.push(pair.clone()),
            Step::Cancelled => {
                remaining.extend_from_slice(&pairs[i..]);
                return UndoOutcome { remaining: Some(UndoAction::Copy(remaining)), completed: (!completed.is_empty()).then_some(UndoAction::Copy(completed)), error: None };
            }
            Step::Failed(e) => {
                errors.push(e);
                remaining.push(pair.clone());
            }
        }
    }
    UndoOutcome {
        remaining: (!remaining.is_empty()).then_some(UndoAction::Copy(remaining)),
        completed: (!completed.is_empty()).then_some(UndoAction::Copy(completed)),
        error: (!errors.is_empty()).then(|| errors.join("\n")),
    }
}

struct UndoOutcome {
    remaining: Option<UndoAction>,
    completed: Option<UndoAction>,
    error: Option<String>,
}

fn done(completed: UndoAction) -> UndoOutcome { UndoOutcome { remaining: None, completed: Some(completed), error: None } }
fn noop() -> UndoOutcome { UndoOutcome { remaining: None, completed: None, error: None } }
fn cancelled(remaining: UndoAction) -> UndoOutcome { UndoOutcome { remaining: Some(remaining), completed: None, error: None } }
fn failed(remaining: UndoAction, error: String) -> UndoOutcome { UndoOutcome { remaining: Some(remaining), completed: None, error: Some(error) } }

fn perform_undo(h: HWND, action: &UndoAction) -> UndoOutcome {
    match action {
        UndoAction::Rename { from, to } => {
            let name = match from.file_name() {
                Some(n) => n.to_string_lossy().into_owned(),
                None => return failed(action.clone(), from.display().to_string()),
            };
            if fs::symlink_metadata(to).is_err() { return failed(action.clone(), not_found_text(to)); }
            match sh::rename(h, to, &name) {
                sh::Outcome::Done => done(action.clone()),
                sh::Outcome::Cancelled => cancelled(action.clone()),
                sh::Outcome::Failed(e) => failed(action.clone(), e),
            }
        }
        UndoAction::Recycle(items) => {
            let mut completed = Vec::new();
            let mut remaining = Vec::new();
            let mut failed_text = Vec::new();
            for it in items {
                if let Err(e) = recycle::restore(it) {
                    failed_text.push(format!("{}: {e}", it.orig.display()));
                    remaining.push(it.clone());
                } else {
                    completed.push(it.clone());
                }
            }
            UndoOutcome {
                remaining: (!remaining.is_empty()).then_some(UndoAction::Recycle(remaining)),
                completed: (!completed.is_empty()).then_some(UndoAction::Recycle(completed)),
                error: (!failed_text.is_empty()).then(|| tf!("Не удалось восстановить:\n{}", "Couldn't restore:\n{}", ja: "元に戻せませんでした:\n{}", pt: "Não foi possível restaurar:\n{}", zh: "无法还原：\n{}", es: "No se pudo restaurar:\n{}", de: "Konnte nicht wiederhergestellt werden:\n{}", fr: "Impossible de restaurer :\n{}", tr: "Geri yüklenemedi:\n{}", tw: "無法還原：\n{}", ko: "복원할 수 없습니다:\n{}", failed_text.join("\n"))),
            }
        }
        UndoAction::Created { path, dir: _ } => match remove_created(path) {
            Ok(()) => done(action.clone()),
            Err(e) => failed(action.clone(), e),
        },
        UndoAction::Move(pairs) => move_back(h, pairs),
        UndoAction::Copy(pairs) => {
            let before: Vec<(PathBuf, PathBuf)> = pairs.iter().filter(|(_, dst)| fs::symlink_metadata(dst).is_ok()).cloned().collect();
            if before.is_empty() { return noop(); }
            let dests: Vec<PathBuf> = before.iter().map(|(_, dst)| dst.clone()).collect();
            let unused = PathBuf::new();
            let outcome = sh::fileop(h, sh::Op::Delete, &dests, &unused);
            let completed: Vec<(PathBuf, PathBuf)> = before.iter().filter(|(_, dst)| fs::symlink_metadata(dst).is_err()).cloned().collect();
            let remaining: Vec<(PathBuf, PathBuf)> = before.iter().filter(|(_, dst)| fs::symlink_metadata(dst).is_ok()).cloned().collect();
            let error = match outcome { sh::Outcome::Failed(e) => Some(e), _ => None };
            UndoOutcome {
                remaining: (!remaining.is_empty()).then_some(UndoAction::Copy(remaining)),
                completed: (!completed.is_empty()).then_some(UndoAction::Copy(completed)),
                error,
            }
        }
    }
}

fn perform_redo(h: HWND, action: &UndoAction) -> UndoOutcome {
    match action {
        UndoAction::Rename { from, to } => {
            let name = match to.file_name() {
                Some(n) => n.to_string_lossy().into_owned(),
                None => return failed(action.clone(), to.display().to_string()),
            };
            if fs::symlink_metadata(from).is_err() { return failed(action.clone(), not_found_text(from)); }
            match sh::rename(h, from, &name) {
                sh::Outcome::Done => done(action.clone()),
                sh::Outcome::Cancelled => cancelled(action.clone()),
                sh::Outcome::Failed(e) => failed(action.clone(), e),
            }
        }
        UndoAction::Recycle(items) => {
            let paths: Vec<PathBuf> = items.iter().map(|it| it.orig.clone()).collect();
            let r = recycle_delete_once(h, &paths);
            let mut fresh: Vec<recycle::Item> = r.new_paths.iter().filter_map(|p| recycle::item_for_data(p)).collect();
            if fresh.is_empty() && !r.deleted.is_empty() {
                fresh = recycle::list_for(&r.deleted);
            }
            let remaining: Vec<recycle::Item> = items.iter().filter(|it| {
                !r.deleted.iter().any(|p| pins::same_path(p, &it.orig)) && !fresh.iter().any(|n| pins::same_path(&n.orig, &it.orig))
            }).cloned().collect();
            let error = match r.outcome { sh::Outcome::Failed(e) => Some(e), _ => None };
            UndoOutcome {
                remaining: (!remaining.is_empty()).then_some(UndoAction::Recycle(remaining)),
                completed: (!fresh.is_empty()).then_some(UndoAction::Recycle(fresh)),
                error,
            }
        }
        UndoAction::Created { path, dir } => match recreate_created(path, *dir) {
            Ok(()) => done(action.clone()),
            Err(e) => failed(action.clone(), e),
        },
        UndoAction::Move(pairs) => move_forward(h, pairs),
        UndoAction::Copy(pairs) => copy_forward(h, pairs),
    }
}

fn unsupported_text() -> &'static str {
    t!("Это действие нельзя отменить", "This action can't be undone", ja: "この操作は元に戻せません", pt: "Esta ação não pode ser desfeita", zh: "此操作无法撤销", es: "Esta acción no se puede deshacer", de: "Diese Aktion kann nicht rückgängig gemacht werden", fr: "Cette action ne peut pas être annulée", tr: "Bu işlem geri alınamaz", tw: "此操作無法復原", ko: "이 작업은 실행 취소할 수 없습니다")
}

fn wait_text() -> &'static str {
    t!("Дождитесь окончания текущей операции", "Wait for the current file operation to finish", ja: "現在のファイル操作が終わるまでお待ちください", pt: "Aguarde o término da operação de arquivo atual", zh: "请等待当前文件操作完成", es: "Espere a que termine la operación de archivo actual", de: "Warten Sie, bis der aktuelle Dateivorgang beendet ist", fr: "Attendez la fin de l’opération de fichier en cours", tr: "Mevcut dosya işleminin bitmesini bekleyin", tw: "請等待目前的檔案操作完成", ko: "현재 파일 작업이 끝날 때까지 기다리세요")
}

/// Ctrl+Z: undo the last operation recorded by this window.
pub(super) fn undo_last(h: HWND) {
    if jobs::busy() {
        warn(h, wait_text());
        return;
    }
    if OPERATING.replace(true) { return; }
    match STACK.with_borrow_mut(|s| s.take()) {
        Take::Empty => {}
        Take::Unsupported => {
            STACK.with_borrow_mut(|s| s.items.clear()); // an unsupported operation cleared the history already
            warn(h, unsupported_text());
        }
        Take::Action { index, generation, action } => {
            let outcome = perform_undo(h, &action);
            if let Some(remaining) = outcome.remaining {
                // Keep a failed/partial action at its old position rather than pushing it over newer history.
                STACK.with_borrow_mut(|s| s.restore(index, generation, remaining));
            }
            if let Some(completed) = outcome.completed {
                STACK.with_borrow_mut(|s| s.push_redo(completed));
            }
            if let Some(text) = outcome.error {
                warn(h, &text);
            }
            reload(h);
        }
    }
    OPERATING.set(false);
    drain_pending();
}

/// Ctrl+Y: redo the last undone operation, as long as no new operation has replaced the redo history.
pub(super) fn redo_last(h: HWND) {
    if jobs::busy() {
        warn(h, wait_text());
        return;
    }
    if OPERATING.replace(true) { return; }
    match STACK.with_borrow_mut(|s| s.take_redo()) {
        Take::Empty | Take::Unsupported => {}
        Take::Action { index, generation, action } => {
            let outcome = perform_redo(h, &action);
            if let Some(remaining) = outcome.remaining {
                STACK.with_borrow_mut(|s| s.restore_redo(index, generation, remaining));
            }
            if let Some(completed) = outcome.completed {
                STACK.with_borrow_mut(|s| s.push_undo(completed));
            }
            if let Some(text) = outcome.error {
                warn(h, &text);
            }
            reload(h);
        }
    }
    OPERATING.set(false);
    drain_pending();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack_of(values: &[i32]) -> UndoStack<i32> {
        let mut stack = UndoStack::new();
        for &v in values { stack.record(v); }
        stack
    }

    #[test]
    fn stack_keeps_the_newest_64_entries() {
        let stack = stack_of(&(0..65).collect::<Vec<_>>());
        assert_eq!(stack.items.len(), MAX);
        assert_eq!(stack.items[0], 1);
        assert_eq!(*stack.items.last().unwrap(), 64);
    }

    #[test]
    fn unsupported_clears_older_history_and_prompts_once() {
        let mut stack = stack_of(&[1, 2]);
        stack.push_redo(9);
        stack.record_unsupported();
        assert!(stack.items.is_empty() && stack.redo.is_empty() && stack.blocked);

        // Supported work done after the barrier is still undoable.
        stack.record(3);
        assert!(matches!(stack.take(), Take::Action { action: 3, .. }));
        assert!(matches!(stack.take(), Take::Unsupported));
        assert!(matches!(stack.take(), Take::Empty));
        assert!(stack.items.is_empty() && !stack.blocked);
    }

    #[test]
    fn a_failed_undo_is_put_back_below_a_newer_action() {
        let mut stack = stack_of(&[1, 2]);
        let Take::Action { index, generation, action } = stack.take() else { panic!("expected action") };
        assert_eq!((index, action), (1, 2));
        stack.record(3); // finished while the Shell pumped messages
        stack.restore(index, generation, 22);
        assert_eq!(stack.items, [1, 22, 3]);

        let mut popped = Vec::new();
        while let Take::Action { action, .. } = stack.take() { popped.push(action); }
        assert_eq!(popped, [3, 22, 1]);
    }

    #[test]
    fn an_unsupported_operation_during_undo_discards_the_failed_action() {
        let mut stack = stack_of(&[1, 2]);
        let Take::Action { index, generation, .. } = stack.take() else { panic!("expected action") };
        stack.record_unsupported();
        stack.restore(index, generation, 2);
        assert!(stack.items.is_empty() && stack.redo.is_empty() && stack.blocked);
        assert!(matches!(stack.take(), Take::Unsupported));
    }

    #[test]
    fn a_new_operation_clears_redo_history() {
        let mut stack = stack_of(&[1]);
        stack.push_redo(10);
        stack.record(2);
        assert!(stack.redo.is_empty());
        assert_eq!(stack.items, [1, 2]);
    }

    #[test]
    fn redo_failure_is_put_back_at_its_old_position() {
        let mut stack = UndoStack::new();
        stack.push_redo(10);
        stack.push_redo(20);
        let Take::Action { index, generation, action } = stack.take_redo() else { panic!("expected redo") };
        assert_eq!((index, action), (1, 20));
        stack.push_undo(5);
        stack.restore_redo(index, generation, 22);
        assert_eq!(stack.redo, [10, 22]);
        assert_eq!(stack.items, [5]);
    }

    #[test]
    fn a_new_operation_during_redo_invalidates_the_restored_redo() {
        let mut stack = UndoStack::new();
        stack.push_redo(10);
        let Take::Action { index, generation, .. } = stack.take_redo() else { panic!("expected redo") };
        stack.record(7); // finished while the Shell pumped messages
        stack.restore_redo(index, generation, 10);
        assert!(stack.redo.is_empty());
        assert_eq!(stack.items, [7]);
    }

    #[test]
    fn redo_success_leaves_older_redo_entries() {
        let mut stack = UndoStack::new();
        stack.push_redo(10);
        stack.push_redo(20);
        let Take::Action { action, .. } = stack.take_redo() else { panic!("expected redo") };
        assert_eq!(action, 20);
        stack.push_undo(action);
        assert_eq!(stack.items, [20]);
        assert_eq!(stack.redo, [10]);
    }

    #[test]
    fn rename_to_the_same_name_is_not_recorded() {
        assert!(rename_action(Path::new(r"C:\a\b.txt"), "b.txt").is_none());
        assert!(rename_action(Path::new(r"C:\a\b.txt"), "c.txt").is_some());
    }

    #[test]
    fn paths_compare_with_unicode_case_folding() {
        assert!(pins::same_path(Path::new(r"C:\A\файл"), Path::new(r"c:\a\ФАЙЛ")));
        assert!(!pins::same_path(Path::new(r"C:\a"), Path::new(r"C:\b")));
    }

    #[test]
    fn created_is_removed_only_while_empty() {
        let d = std::env::temp_dir().join(format!("rx-undo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let dir = d.join("new folder");
        fs::create_dir(&dir).unwrap();
        assert!(remove_created(&dir).is_ok() && !dir.exists());
        assert!(recreate_created(&dir, true).is_ok() && dir.is_dir());
        fs::write(dir.join("kept.txt"), "x").unwrap();
        assert!(remove_created(&dir).is_err() && dir.exists());
        fs::remove_dir_all(&dir).unwrap();
        let file = d.join("new.txt");
        fs::write(&file, "").unwrap();
        assert!(remove_created(&file).is_ok() && !file.exists());
        assert!(recreate_created(&file, false).is_ok() && file.is_file());
        fs::write(&file, "text").unwrap();
        assert!(remove_created(&file).is_err() && file.exists());
        let target = d.join("target.txt");
        fs::write(&target, "").unwrap();
        let link = d.join("new-link.txt");
        let linked = std::os::windows::fs::symlink_file(&target, &link).is_ok();
        if linked {
            assert!(remove_created(&link).is_err() && fs::symlink_metadata(&link).is_ok());
        }
        let _ = fs::remove_dir_all(&d);
    }
}
