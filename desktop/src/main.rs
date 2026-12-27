//! Rust desktop preview. Reuses the existing manuscript engine and journal.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[path = "../../rust/src/editor.rs"]
mod editor;
#[path = "../../rust/src/journal.rs"]
mod journal;
#[path = "../../rust/src/export_docx.rs"]
mod export_docx;
#[path = "../../rust/src/export_hwpx.rs"]
mod export_hwpx;
#[path = "../../rust/src/export_pdf.rs"]
mod export_pdf;
#[path = "../../rust/src/zip_writer.rs"]
mod zip_writer;
mod document;
mod theme;
mod rich_markdown;
mod printing;
#[cfg(feature = "gui-smoke")]
mod smoke;

use std::{collections::HashSet, fs, io::Write, path::{Path, PathBuf}, time::Duration};
use eframe::egui::{self, Color32, Key, Modifiers, RichText, TextEdit};
use editor::EditorBuffer;
use journal::{HistoryItem, Journal};
use repo_core::{ObjectEngine, ProjectLayout, parse_line, extract_explicit_objects, ElementKind};
use repo_core::export::{export_clean_text, ExportOptions};

// Find one minimal replacement using UTF-8 scalar boundaries, not byte indices
// into Korean text. This keeps unchanged text out of the SQLite edit journal.
fn replacement(old: &str, new: &str) -> (usize, usize, usize) {
    let prefix: usize = old.chars().zip(new.chars())
        .take_while(|(a,b)| a == b).map(|(c,_)| c.len_utf8()).sum();
    let suffix: usize = old[prefix..].chars().rev().zip(new[prefix..].chars().rev())
        .take_while(|(a,b)| a == b).map(|(c,_)| c.len_utf8()).sum();
    (prefix, old.len()-suffix, new.len()-suffix)
}

// Color the raw text without changing its contents or cursor offsets.
fn manuscript_layout(text: &str, font: egui::FontId, default: Color32, dark: bool) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for line in text.split_inclusive('\n') {
        let kind = parse_line(line.trim_end_matches(['\r', '\n'])).kind;
        let color = match kind {
            ElementKind::Scene => if dark { Color32::from_rgb(240, 190, 100) } else { Color32::from_rgb(125, 75, 12) },
            ElementKind::Dialogue => if dark { Color32::from_rgb(135, 195, 255) } else { Color32::from_rgb(25, 75, 155) },
            ElementKind::Description => if dark { Color32::from_rgb(185, 190, 205) } else { Color32::from_rgb(80, 85, 100) },
            ElementKind::Narration => if dark { Color32::from_rgb(145, 205, 145) } else { Color32::from_rgb(25, 110, 55) },
            ElementKind::Note => if dark { Color32::from_gray(145) } else { Color32::from_gray(100) },
            _ => default,
        };
        job.append(line, 0.0, egui::TextFormat {
            font_id: font.clone(), color,
            italics: matches!(kind, ElementKind::Description | ElementKind::Note),
            ..Default::default()
        });
    }
    job
}

// egui 0.31's TextEdit applies preedit to the supplied buffer. The working
// manuscript is durable, so feed it only the native IME's committed text.
// The platform's candidate window stays anchored by TextEdit's IME output;
// the current prediction is rendered separately, outside the edit journal.
#[derive(Default)]
struct ManuscriptIme {
    preedit: String,
}

impl ManuscriptIme {
    fn filter(&mut self, events: &mut Vec<egui::Event>, owns_focus: bool) -> bool {
        use egui::{Event, ImeEvent};
        if !owns_focus {
            self.preedit.clear();
            return false;
        }

        // A key may be delivered before the IME event that settles its
        // composition (e.g. Return selects a candidate, not a newline).
        let composing_frame = !self.preedit.is_empty() || events.iter().any(|event| {
            matches!(event, Event::Ime(ImeEvent::Preedit(text) | ImeEvent::Commit(text))
                if !text.is_empty())
        });
        let mut output = Vec::with_capacity(events.len());
        for event in events.drain(..) {
            match event {
                Event::Ime(ImeEvent::Enabled) => {}
                Event::Ime(ImeEvent::Disabled) => self.preedit.clear(),
                Event::Ime(ImeEvent::Preedit(text)) => self.preedit = text,
                Event::Ime(ImeEvent::Commit(text)) => {
                    self.preedit.clear();
                    if !text.is_empty() {
                        output.push(Event::Text(text));
                    }
                }
                Event::Key { key, modifiers, .. } if composing_frame &&
                    (modifiers.command || matches!(key,
                        Key::Enter | Key::Escape | Key::Tab | Key::Backspace | Key::Delete |
                        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight |
                        Key::Home | Key::End | Key::PageUp | Key::PageDown | Key::F6)) => {}
                other => output.push(other),
            }
        }
        *events = output;
        composing_frame
    }
}

fn char_to_byte(text: &str, index: usize) -> usize {
    text.char_indices().nth(index).map(|(i, _)| i).unwrap_or(text.len())
}

fn next_mention(engine: &ObjectEngine, text: &str, id: &str, cursor: usize) -> Option<(usize, usize)> {
    let mut mentions = engine.scan_document(text).into_iter().filter(|m| m.object_id == id);
    let first = mentions.next()?;
    let selected = if first.char_offset >= cursor { first }
        else { mentions.find(|m| m.char_offset >= cursor).unwrap_or(first) };
    Some((selected.char_offset, selected.char_offset + selected.matched_name.chars().count()))
}

fn disk_text(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

// A separate SQLite lock database holds an OS-managed exclusive lock for the
// lifetime of this desktop project. A process crash releases it automatically.
// Legacy GUI/TUI binaries do not participate; the TXT conflict check remains.
fn acquire_writer(root: &Path) -> Result<rusqlite::Connection, String> {
    let db = rusqlite::Connection::open(root.join(".repo-desktop-writer.sqlite"))
        .map_err(|e| format!("작품 잠금 파일 오류: {e}"))?;
    db.busy_timeout(std::time::Duration::from_millis(0)).map_err(|e| e.to_string())?;
    db.execute_batch("BEGIN EXCLUSIVE").map_err(|e| format!("작품 쓰기 잠금 실패. 다른 Rust GUI에서 열려 있는지 확인하세요: {e}"))?;
    Ok(db)
}

// Native Swift/Win32 use the same legacy schema. Import only recognized
// metadata once; never insert legacy revisions into the active replay chain.
fn table_has(db: &rusqlite::Connection, table: &str, required: &[&str]) -> Result<bool, String> {
    // Callers supply only constant table names.
    let mut stmt = db.prepare(&format!("PRAGMA table_info({table})")).map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1)).map_err(|e| e.to_string())?;
    let names = rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    Ok(required.iter().all(|name| names.iter().any(|n| n.as_str() == *name)))
}

fn import_legacy_metadata(path: &Path) -> Result<(), String> {
    let mut db = rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
    db.busy_timeout(std::time::Duration::from_secs(2)).map_err(|e| e.to_string())?;
    let tx = db.transaction().map_err(|e| e.to_string())?;
    let done: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM repo_project_meta WHERE key='legacy-native-import-v1')",
        [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if done { return Ok(()); }
    let has_meta = table_has(&tx, "project_meta", &["key", "value"])?;
    let has_objects = table_has(&tx, "objects", &["id", "name", "type", "deleted"])?;
    if has_meta {
        tx.execute("INSERT OR IGNORE INTO repo_project_meta(key,value)
                    SELECT 'title',value FROM project_meta WHERE key='title' AND value IS NOT NULL",
            []).map_err(|e| e.to_string())?;
    }
    if has_objects {
        // Keep existing Rust objects and their IDs. A legacy ID has its own
        // prefix, so newly allocated Rust IDs cannot collide with it.
        tx.execute("INSERT OR IGNORE INTO repo_objects(id,canonical_name,category)
                    SELECT 'LEGACY-' || CAST(o.id AS TEXT), trim(o.name),
                           COALESCE(NULLIF(trim(o.type),''),'character')
                    FROM objects o WHERE o.deleted=0 AND trim(o.name)<>''
                    AND NOT EXISTS(SELECT 1 FROM repo_objects r
                                   WHERE r.canonical_name=trim(o.name) COLLATE NOCASE)
                    ORDER BY o.id", []).map_err(|e| e.to_string())?;
    }
    if has_meta || has_objects {
        tx.execute("INSERT INTO repo_project_meta(key,value) VALUES('legacy-native-import-v1','1')",
            []).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

fn legacy_history(path: &Path, limit: usize) -> Result<Vec<HistoryItem>, String> {
    let db = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    if !table_has(&db, "revisions", &["id", "document_id", "content", "reason", "created_at"])? {
        return Ok(Vec::new());
    }
    let mut stmt = db.prepare("SELECT id,content,reason,created_at FROM revisions
        WHERE document_id='script/main.txt' ORDER BY id DESC LIMIT ?1").map_err(|e| e.to_string())?;
    let rows = stmt.query_map([limit as i64], |r| Ok(HistoryItem::Snapshot {
        id: r.get(0)?, content: r.get(1)?,
        reason: format!("기존 GUI · {}", r.get::<_, String>(2)?), timestamp: r.get(3)?,
    })).map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

struct Project {
    _write_lock: rusqlite::Connection,
    layout: ProjectLayout,
    buffer: EditorBuffer,
    journal: Journal,
    engine: ObjectEngine,
    indexed_markers: HashSet<(String, String, Option<String>)>,
    last_disk: Option<String>,
    title: String,
    recovery: bool,
}

impl Project {
    fn open(root: &Path, create: bool) -> Result<Self, String> {
        if !root.is_dir() { return Err("작품 폴더를 선택하세요.".into()); }
        let write_lock = acquire_writer(root)?;
        let layout = ProjectLayout::new(root);
        let last_disk = disk_text(&layout.main_txt)?;
        if create && (last_disk.is_some() || layout.database.exists()) {
            return Err("이미 작품 데이터가 있습니다. 작품 열기를 사용하세요.".into());
        }
        if !create && last_disk.is_none() && !layout.database.exists() {
            return Err("작품 파일이 없습니다. 새 작품을 사용하세요.".into());
        }
        let (journal, restored, recovery) =
            Journal::open(&layout.database, last_disk.as_deref().unwrap_or(""))?;
        if recovery {
            if let Some(original) = &last_disk {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
                let backup = layout.script_dir.join(format!("main.txt.pre-recovery-{stamp}.bak"));
                let mut file = fs::OpenOptions::new().write(true).create_new(true)
                    .open(backup).map_err(|e| format!("복구 백업 실패: {e}"))?;
                file.write_all(original.as_bytes()).and_then(|_| file.sync_all())
                    .map_err(|e| format!("복구 백업 실패: {e}"))?;
            }
        }
        import_legacy_metadata(&layout.database)?;
        let title = journal.title()?.unwrap_or_else(||
            root.file_name().and_then(|s| s.to_str()).unwrap_or("새 작품").to_owned());
        let mut project = Self { _write_lock: write_lock, layout, buffer: EditorBuffer::new(restored), journal,
            engine: ObjectEngine::new(), indexed_markers: HashSet::new(), last_disk, title, recovery };
        project.reindex()?;
        Ok(project)
    }

    fn reindex(&mut self) -> Result<(), String> {
        let mut engine = ObjectEngine::new();
        for object in self.journal.load_objects()? {
            engine.register_with_id(&object.id, &object.name, &object.category);
            for alias in object.aliases { engine.add_alias(&object.id, &alias); }
        }
        self.engine = engine;
        self.indexed_markers.clear();
        self.index_objects()
    }

    // The journal is the source of persistent IDs. Objects survive deletion
    // of a mention. Only previously unseen declarations need a DB transaction.
    fn index_objects(&mut self) -> Result<(), String> {
        for line in self.buffer.text.lines().filter(|line| line.contains("[[")) {
            for object in extract_explicit_objects(line) {
                let key = (object.name, object.object_type, object.alias);
                if self.indexed_markers.contains(&key) { continue; }
                let (name, category, alias) = &key;
                let existing = self.engine.lookup(name).map(str::to_owned);
                let id = self.engine.register(name, category);
                let new_alias = alias.as_deref().is_some_and(|a| self.engine.lookup(a).is_none());
                // Persist before recording the marker. If the DB fails, reload
                // the persistent engine before the next attempt.
                if existing.is_none() || new_alias {
                    if let Err(error) = self.journal.save_object(&id, name, category, alias.as_deref()) {
                        self.engine = ObjectEngine::new();
                        for object in self.journal.load_objects()? {
                            self.engine.register_with_id(&object.id, &object.name, &object.category);
                            for a in object.aliases { self.engine.add_alias(&object.id, &a); }
                        }
                        self.indexed_markers.clear();
                        return Err(error);
                    }
                }
                if let Some(alias) = alias { self.engine.add_alias(&id, alias); }
                self.indexed_markers.insert(key);
            }
        }
        Ok(())
    }

    fn edit(&mut self, new: &str) -> Result<(), String> {
        if self.buffer.text == new { return Ok(()); }
        let (start, end, new_end) = replacement(&self.buffer.text, new);
        self.buffer.change(&mut self.journal, start, end, &new[start..new_end])?;
        self.index_objects()
    }

    fn restore_deleted(&mut self, at: usize, deleted: &str) -> Result<usize, String> {
        // Insert at a Unicode character position. Never replace the selection.
        let offset = char_to_byte(&self.buffer.text, at);
        let mut text = self.buffer.text.clone();
        text.insert_str(offset, deleted);
        self.edit(&text)?;
        Ok(text[..offset + deleted.len()].chars().count())
    }

    fn restore_snapshot(&mut self, content: &str) -> Result<(), String> {
        // Keep a separate recovery point before a whole-document replacement.
        self.journal.snapshot(&self.buffer.text, "before-desktop-restore")?;
        self.edit(content)
    }

    fn undo(&mut self) -> Result<(), String> {
        self.buffer.undo(&mut self.journal)?;
        self.index_objects()
    }

    fn redo(&mut self) -> Result<(), String> {
        self.buffer.redo(&mut self.journal)?;
        self.index_objects()
    }

    fn dirty(&self) -> bool {
        self.last_disk.as_deref() != Some(self.buffer.text.as_str())
    }

    fn save(&mut self) -> Result<(), String> {
        // Never overwrite a file edited externally since the project was opened.
        if disk_text(&self.layout.main_txt)? != self.last_disk {
            return Err("외부에서 원고가 변경되었습니다. 덮어쓰기를 중단합니다. SQLite 저널은 보존됩니다.".into());
        }
        self.journal.snapshot(&self.buffer.text, "desktop-save")?;
        self.layout.save_manuscript_atomic(&self.buffer.text).map_err(|e| e.to_string())?;
        self.last_disk = Some(self.buffer.text.clone());
        self.recovery = false;
        Ok(())
    }

    fn export(&self, format: &str, path: &Path) -> Result<(), String> {
        let text = &self.buffer.text;
        let bytes = match format {
            "docx" => export_docx::generate_docx(text, &self.title),
            "hwpx" => export_hwpx::generate_hwpx(text, &self.title),
            "pdf" => export_pdf::generate_pdf(text, &self.title),
            "txt" => export_clean_text(text, ExportOptions::default()).into_bytes(),
            _ => return Err("지원하지 않는 형식".into()),
        };
        // Export is not allowed to replace manuscript or project database.
        // create_new also rejects existing files, symlinks and hard links.
        let mut file = fs::OpenOptions::new().create_new(true).write(true)
            .open(path).map_err(|e| format!("새 파일로 내보내기 실패: {e}"))?;
        file.write_all(&bytes).and_then(|_| file.sync_all()).map_err(|e| e.to_string())
    }
}

fn draft_directory() -> Result<PathBuf, String> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from).ok_or_else(|| "사용자 홈 폴더를 찾을 수 없습니다.".to_owned())?;
    // Application data avoids the macOS Documents-folder access dialog.
    let base = if cfg!(target_os="macos") { home.join("Library/Application Support") }
        else if cfg!(windows) { std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(||home.join("AppData/Local")) }
        else { std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(||home.join(".local/share")) };
    Ok(base.join("REPO").join("Drafts"))
}

fn new_draft(base: &Path) -> Result<Project, String> {
    fs::create_dir_all(base).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?.as_millis();
    let root = base.join(format!("Draft-{stamp}-{}", std::process::id()));
    fs::create_dir(&root).map_err(|e| e.to_string())?;
    let mut project = Project::open(&root, true)?;
    project.journal.set_title("새 작품")?;
    project.title = "새 작품".into();
    // A blank draft is clean: opening Markdown or another project is allowed.
    project.save()?;
    Ok(project)
}

#[derive(Default)]
struct HoldGuide { start: Option<f64>, blocked: bool }
impl HoldGuide {
    fn update(&mut self, now: f64, held: bool, alone: bool, focused: bool) -> Option<f64> {
        if !held { self.start = None; self.blocked = false; return None; }
        if !alone || !focused { self.start = None; self.blocked = true; }
        if self.blocked { return None; }
        let start = *self.start.get_or_insert(now);
        Some((3.0 - (now-start)).max(0.0))
    }
}

fn guide_contents(ui: &mut egui::Ui, markdown: bool) {
    let key = if cfg!(target_os="macos") { "⌘" } else { "Ctrl" };
    ui.heading(if markdown { "Markdown 사용법" } else { "시나리오 사용법" });
    ui.label(format!("{key} 키만 3초간 누르면 이 안내가 나타납니다. F1로 고정합니다."));
    egui::Grid::new("guide-keys").striped(true).show(ui, |ui| {
        for (action, suffix) in [("저장", "S"), ("실행 취소 / 다시 실행", "Z / Shift+Z"), ("인쇄 / PDF", "P")] {
            ui.label(action); ui.monospace(format!("{key}+{suffix}")); ui.end_row();
        }
        if !markdown {
            for (action, suffix) in [("새 작품 / 작품 열기", "N / O"), ("제목 수정", "T"), ("선택한 이름 등록", "Shift+O"), ("선택 오브젝트 다음 등장", "G"), ("미리보기 / 이력", "Shift+P / Shift+H")] {
                ui.label(action); ui.monospace(format!("{key}+{suffix}")); ui.end_row();
            }
        }
        ui.label("메뉴 열기 / 닫기"); ui.monospace("F2"); ui.end_row();
        if !markdown { ui.label("정보 패널 전환"); ui.monospace("F6"); ui.end_row(); }
        ui.label("삽입 / 덮어쓰기"); ui.monospace("Insert"); ui.end_row();
    });
    if !markdown {
        ui.separator();
        ui.strong("원고 문법 · 입력 예");
        egui::Grid::new("guide-syntax").striped(true).show(ui, |ui| {
            for (name, example) in [("장면", "# INT. 역 - 밤"), ("대사", "@@ 기다렸어? @@"), ("지문", "## 문이 열린다. ##"), ("나레이션", "₩₩ 그날 밤. ₩₩"), ("내보내기 제외 메모", "// 다음 장면 검토")] {
                ui.label(name); ui.monospace(example); ui.end_row();
            }
        });
        ui.separator();
        ui.strong("오브젝트 연결");
        ui.monospace("[[민준]]   [[장소:서울역]]");
        ui.monospace("[[준|민준]]   [[물건:열쇠]]");
        ui.label("이름을 선택하고 등록 단축키를 누르거나 위 문법을 입력합니다.");
        ui.label("정보 패널을 열고 오브젝트를 선택합니다. 등록 이름과 별칭의 등장 위치를 볼 수 있습니다.");
    } else {
        ui.label("메뉴를 열어 MD 소스, 표, 글꼴, 페이지 설정을 변경합니다.");
    }
}

#[derive(Default)]
struct Desktop {
    project: Option<Project>,
    status: String,
    selected: Option<String>,
    filter: String,
    preview: bool,
    history: Option<Vec<HistoryItem>>,
    help: bool,
    pane: usize,
    title_dialog: Option<String>,
    project_session: u64,
    confirm_save: bool,
    confirm_close: bool,
    allow_close: bool,
    selection: (usize, usize),
    pending_selection: Option<(usize, usize)>,
    history_restore: Option<HistoryItem>,
    manuscript_ime: ManuscriptIme,
    markdown: Option<document::Markdown>,
    continuous: bool,
    scenario_page: usize,
    md_close: bool,
    print_dialog: bool,
    print_options: printing::Options,
    print_page: usize,
    print_subset: bool,
    print_first: usize,
    print_last: usize,
    print_direct_confirm: bool,
    dropped_markdown: Option<PathBuf>,
    drop_notice: Option<String>,
    page_settings: document::PageSettings,
    scenario_rich: rich_markdown::State,
    focus_mode: bool,
    menu_hidden: bool,
    hold_guide: HoldGuide,
    held_help: bool,
}

impl Desktop {
    fn open(&mut self, create: bool) {
        if self.project.as_ref().is_some_and(Project::dirty) {
            self.status = "현재 원고를 먼저 저장하세요.".into();
            return;
        }
        let mut dialog=rfd::FileDialog::new();
        if !create { if let Ok(dir)=draft_directory() { if dir.is_dir() {dialog=dialog.set_directory(dir);} } }
        if let Some(root) = dialog.pick_folder() {
            if let Err(error) = self.open_path(&root, create) {
                self.status = error;
            }
        }
    }

    fn open_path(&mut self, root: &Path, create: bool) -> Result<(), String> {
        if self.project.as_ref().is_some_and(Project::dirty) {
            return Err("현재 원고를 먼저 저장하세요.".into());
        }
        let project = Project::open(root, create)?;
        self.set_project(project);
        Ok(())
    }

    fn set_project(&mut self, project: Project) {
        self.status = if project.recovery {
            "SQLite 복구본과 TXT가 다릅니다. TXT 백업 완료. 확인 후 저장하세요.".into()
        } else { "작품 열기 완료".into() };
        self.project = Some(project);
        self.scenario_rich.invalidate();
        self.print_dialog=false;
        self.scenario_page = 0;
        self.selected = None;
        self.filter.clear();
        self.history = None;
        self.history_restore = None;
        // Pending title edits and the widget's undo buffer belong to the old project.
        self.title_dialog = None;
        self.project_session += 1;
        self.preview = false;
        self.pane = 1;
        self.selection = (0, 0);
        self.manuscript_ime = ManuscriptIme::default();
        self.pending_selection = Some((0, 0));
    }

    fn new_blank(&mut self) {
        if self.project.as_ref().is_some_and(Project::dirty) {
            self.status = "현재 원고를 먼저 저장하세요.".into();
            return;
        }
        match draft_directory().and_then(|base| new_draft(&base)) {
            Ok(project) => { self.set_project(project); self.focus_mode = true; self.menu_hidden = true; self.status = "새 시나리오 · 바로 집필".into(); }
            Err(error) => {self.status = format!("새 원고 폴더 오류: {error}"); self.menu_hidden = false;}
        }
    }

    fn update_guide(&mut self, ctx: &egui::Context) {
        let remaining = ctx.input(|i| {
            let m=i.modifiers;
            let mac=cfg!(target_os="macos");
            let held=if mac { m.mac_cmd } else { m.ctrl };
            let alone=!m.alt && !m.shift && (if mac { !m.ctrl } else { !m.mac_cmd })
                && i.keys_down.is_empty() && !i.events.iter().any(|e| matches!(e, egui::Event::Key{pressed:true,..} | egui::Event::Text(_) | egui::Event::PointerButton{pressed:true,..}));
            self.hold_guide.update(i.time, held, alone, i.focused)
        });
        self.held_help = remaining == Some(0.0);
        if let Some(seconds) = remaining.filter(|t| *t > 0.0) { ctx.request_repaint_after(Duration::from_secs_f64(seconds)); }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) { self.help = !self.help; }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F2)) { self.menu_hidden = !self.menu_hidden; }
    }

    fn draw_guide(&mut self, ctx: &egui::Context) {
        let markdown=self.markdown.is_some();
        if self.help {
            egui::Window::new("사용법 · F1").open(&mut self.help).default_width(420.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(540.0).show(ui, |ui| guide_contents(ui,markdown));
            });
        } else if self.held_help {
            egui::Area::new(egui::Id::new("held-guide")).anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0,36.0))
                .order(egui::Order::Foreground).interactable(false).show(ctx, |ui| {
                    egui::Frame::window(ui.style()).show(ui, |ui| guide_contents(ui,markdown));
                });
        }
    }

    fn report(&mut self, result: Result<(), String>, success: &str) {
        self.status = match result { Ok(()) => success.into(), Err(e) => e };
    }

    fn reveal_project_folder(&mut self) {
        if let Some(project)=&self.project {
            let program=if cfg!(target_os="macos") {"open"} else if cfg!(windows) {"explorer"} else {"xdg-open"};
            if let Err(error)=std::process::Command::new(program).arg(&project.layout.root).spawn() {
                self.status=format!("작품 폴더 열기 실패: {error}");
            }
        }
    }

    fn save(&mut self) {
        if let Some(project) = &self.project {
            if project.recovery { self.confirm_save = true; return; }
        }
        self.save_confirmed();
    }

    fn save_confirmed(&mut self) {
        if let Some(project) = &mut self.project {
            let result = project.save();
            self.report(result, "원고 및 SQLite 저장 완료");
        }
    }

    fn undo(&mut self, redo: bool) {
        if let Some(project) = &mut self.project {
            let result = if redo { project.redo() } else { project.undo() };
            if result.is_ok() {
                let pos = project.buffer.text[..project.buffer.cursor.min(project.buffer.text.len())].chars().count();
                self.pending_selection = Some((pos,pos));
            }
            self.report(result, if redo { "다시 실행" } else { "실행 취소" });
        }
    }

    fn navigate_object(&mut self) {
        if let (Some(p), Some(id)) = (&self.project, &self.selected) {
            // Start after the current selection, or after the caret.
            let start = self.selection.0.max(self.selection.1);
            self.pending_selection = next_mention(&p.engine, &p.buffer.text, id, start);
            self.preview = false;
            if self.pending_selection.is_none() { self.status = "등장 위치가 없습니다.".into(); }
        }
    }

    fn register_selection(&mut self) {
        if let Some(p) = &mut self.project {
            let start = char_to_byte(&p.buffer.text, self.selection.0.min(self.selection.1));
            let end = char_to_byte(&p.buffer.text, self.selection.0.max(self.selection.1));
            p.buffer.cursor = start;
            let span = if start != end {
                Some((start, end, p.buffer.text[start..end].to_owned()))
            } else { p.buffer.word_under_cursor() };
            if let Some((a, b, word)) = span {
                let clean = word.trim();
                if clean.is_empty() || clean.chars().any(|ch| matches!(ch, '\r' | '\n' | '[' | ']' | '|' | ':')) {
                    self.status = "등록할 이름만 선택하세요.".into();
                    return;
                }
                let mut text = p.buffer.text.clone();
                let token = format!("[[{clean}]]");
                text.replace_range(a..b, &token);
                let after = text[..a + token.len()].chars().count();
                let result = p.edit(&text);
                if result.is_ok() {
                    self.selected = p.engine.lookup(clean).map(str::to_owned);
                    self.pending_selection = Some((after, after));
                }
                self.report(result, "오브젝트 등록 완료");
            } else { self.status = "등록할 이름에 커서를 놓으세요.".into(); }
        }
    }

    fn show_history(&mut self) {
        if let Some(project) = &self.project {
            match project.journal.history(60).and_then(|mut items| {
                items.extend(legacy_history(&project.layout.database, 60)?);
                Ok(items)
            }) {
                Ok(items) => self.history = Some(items),
                Err(e) => self.status = e,
            }
        }
    }

    fn export(&mut self, format: &str) {
        if self.project.is_some() {
            if let Some(path) = rfd::FileDialog::new().add_filter(format, &[format])
                .set_file_name(format!("작품.{format}")).save_file() {
                let result = self.export_path(format, &path);
                self.report(result, "내보내기 완료");
            }
        }
    }

    fn export_path(&self, format: &str, path: &Path) -> Result<(), String> {
        self.project.as_ref().ok_or_else(|| "열린 작품이 없습니다.".to_owned())?
            .export(format, path)
    }

    fn title_editor_id(&self) -> egui::Id {
        egui::Id::new(("project-title", self.project_session))
    }

    fn apply_title(&mut self, title: &str) {
        if let Some(project) = &mut self.project {
            match project.journal.set_title(title) {
                Ok(()) => project.title = title.to_owned(),
                Err(error) => self.status = error,
            }
        }
    }

    fn open_markdown_path(&mut self, path: &Path) -> Result<(), String> {
        if self.markdown.as_ref().is_some_and(document::Markdown::dirty) {
            return Err("현재 MD 파일을 먼저 저장하세요.".into());
        }
        if self.project.as_ref().is_some_and(Project::dirty) {
            return Err("현재 시나리오를 먼저 저장하세요.".into());
        }
        self.markdown = Some(document::Markdown::open(path)?);
        self.print_dialog=false;
        self.status = "Markdown 열기 완료".into();
        self.md_close = false;
        Ok(())
    }

    fn receive_file_drop(&mut self, files: Vec<egui::DroppedFile>) {
        if files.is_empty() { return; }
        if self.dropped_markdown.is_some() {
            self.drop_notice = Some("먼저 현재 파일 열기 또는 병합 선택을 완료하세요.".into());
            return;
        }
        if files.len() != 1 {
            self.drop_notice = Some("MD 파일은 한 번에 하나씩 놓으세요.".into());
            return;
        }
        let Some(path) = files.into_iter().next().and_then(|f|f.path) else {
            self.drop_notice = Some("파일 경로를 읽을 수 없습니다. MD 열기 버튼을 사용하세요.".into());
            return;
        };
        if !path.is_file() || !path.extension().and_then(|s|s.to_str()).is_some_and(|s|
            s.eq_ignore_ascii_case("md") || s.eq_ignore_ascii_case("markdown")) {
            self.drop_notice = Some(format!("지원하지 않는 파일: {}\n.md 또는 .markdown 파일을 놓으세요.",path.display()));
            return;
        }
        if self.markdown.is_some() {
            self.status = format!("MD 파일 받음: {}",path.display());
            self.dropped_markdown = Some(path);
        } else if let Err(e) = self.open_markdown_path(&path) {
            self.status=e.clone();
            self.drop_notice=Some(e);
        } else {
            self.status=format!("Markdown 열기 완료: {}",path.display());
        }
    }

    fn resolve_file_drop(&mut self, append: bool) {
        let Some(path)=self.dropped_markdown.take() else {return;};
        let result=if append {
            self.markdown.as_mut().ok_or_else(||"현재 MD 파일이 없습니다.".to_owned())
                .and_then(|doc|doc.append(&path))
        } else { self.open_markdown_path(&path) };
        match result {
            Ok(())=>self.status=if append {"현재 MD 끝에 추가 완료 · 저장 필요".into()}
                else {format!("Markdown 열기 완료: {}",path.display())},
            Err(e)=>{self.status=e.clone();self.drop_notice=Some(e);}
        }
    }

    fn draw_file_drop(&mut self, ctx:&egui::Context) {
        if let Some(path)=self.dropped_markdown.clone() {
            let mut action=None;
            let dirty=self.markdown.as_ref().is_some_and(document::Markdown::dirty);
            egui::Window::new("MD 파일 받음").collapsible(false).resizable(false).show(ctx,|ui|{
                ui.label(path.display().to_string());
                ui.label("현재 문서에 추가하거나 별도 문서로 여세요.");
                if dirty {ui.label("현재 문서가 미저장 상태입니다. 이어 붙이거나 취소 후 저장하세요.");}
                if ui.add_enabled(!dirty,egui::Button::new("새 문서로 열기")).clicked(){action=Some(0);}
                if ui.button("현재 MD 끝에 이어 붙이기").clicked(){action=Some(1);}
                if ui.button("취소").clicked(){action=Some(2);}
            });
            match action {
                Some(0)=>self.resolve_file_drop(false),
                Some(1)=>self.resolve_file_drop(true),
                Some(2)=>{self.dropped_markdown=None;self.status="파일 열기 취소".into();},
                _=>{}
            }
        }
        if let Some(message)=self.drop_notice.clone(){
            let mut dismiss=false;
            egui::Window::new("파일 열기 안내").collapsible(false).resizable(false).show(ctx,|ui|{
                ui.label(message);
                if ui.button("확인").clicked(){dismiss=true;}
            });
            if dismiss {self.drop_notice=None;}
        }
        if ctx.input(|i|!i.raw.hovered_files.is_empty()) {
            let rect=ctx.screen_rect();
            let painter=ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground,egui::Id::new("md-file-hover")));
            painter.rect_filled(rect,0.0,Color32::from_black_alpha(160));
            painter.text(rect.center(),egui::Align2::CENTER_CENTER,
                "MD 파일을 놓으세요",egui::FontId::proportional(24.0),Color32::WHITE);
        }
    }

    fn pick_markdown(&mut self) {
        if let Some(path) = rfd::FileDialog::new().add_filter("Markdown", &["md","markdown"]).pick_file() {
            if let Err(e) = self.open_markdown_path(&path) { self.status = e; }
        }
    }

    fn begin_print(&mut self) {
        if let Some(d)=&mut self.markdown {d.finish();}
        if self.markdown.is_some() || self.project.is_some() {
            self.print_dialog=true;
            self.print_page=0;
            self.print_subset=false;
            self.print_first=1;
            self.print_last=self.print_plan().map(|p|p.pages.len()).unwrap_or(1);
            self.print_direct_confirm=false;
        }
    }

    fn print_plan(&self) -> Option<printing::Plan> {
        if let Some(d)=&self.markdown {Some(printing::plan_with_tables(&d.text,true,"",self.print_options,self.page_settings,d.rich.table_widths()))}
        else {self.project.as_ref().map(|p|printing::plan_with_tables(&p.buffer.text,false,&p.title,self.print_options,self.page_settings,self.scenario_rich.table_widths()))}
    }

    fn draw_print(&mut self,ctx:&egui::Context) {
        if !self.print_dialog {return;}
        let mut keep=true;
        let mut action=None;
        let mut plan=match self.print_plan(){Some(p)=>p,None=>{self.print_dialog=false;return;}};
        egui::Window::new("인쇄 · PDF 출력").open(&mut keep).default_width(540.0).show(ctx,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.label("A4 · 세로");
                self.page_settings.controls(ui);
                ui.checkbox(&mut self.print_options.numbered,"페이지 번호");
                ui.checkbox(&mut self.print_options.color,"색상");
            });
            if let Some(updated)=self.print_plan(){plan=updated;}
            self.print_page=self.print_page.min(plan.pages.len()-1);
            self.print_first=self.print_first.clamp(1,plan.pages.len());
            self.print_last=self.print_last.clamp(self.print_first,plan.pages.len());
            ui.horizontal_wrapped(|ui|{
                ui.checkbox(&mut self.print_subset,"페이지 범위 지정");
                if self.print_subset {
                    ui.add(egui::DragValue::new(&mut self.print_first).range(1..=plan.pages.len()));
                    self.print_last=self.print_last.max(self.print_first);
                    ui.label("~");
                    ui.add(egui::DragValue::new(&mut self.print_last).range(self.print_first..=plan.pages.len()));
                    ui.label(format!("{}페이지 출력",self.print_last-self.print_first+1));
                }
            });
            ui.horizontal(|ui|{
                if ui.add_enabled(self.print_page>0,egui::Button::new("이전")).clicked(){self.print_page-=1;}
                ui.label(format!("인쇄 페이지 {} / {}",self.print_page+1,plan.pages.len()));
                if ui.add_enabled(self.print_page+1<plan.pages.len(),egui::Button::new("다음")).clicked(){self.print_page+=1;}
            });
            let scale=(ui.available_width()/document::PAGE_WIDTH).min(0.72).max(0.2);
            egui::ScrollArea::vertical().max_height(450.0).show(ui,|ui|{
                let (rect,_)=ui.allocate_exact_size(egui::vec2(document::PAGE_WIDTH*scale,document::PAGE_HEIGHT*scale),egui::Sense::hover());
                let painter=ui.painter_at(rect);
                painter.rect_filled(rect,0.0,Color32::WHITE);
                if let Some(cells)=plan.boxes.get(self.print_page){
                    for cell in cells{
                        let cell_rect=egui::Rect::from_min_size(egui::pos2(rect.left()+cell.x*scale,rect.top()+cell.y*scale),egui::vec2(cell.width*scale,cell.height*scale));
                        if cell.header{painter.rect_filled(cell_rect,0.0,Color32::from_rgb(232,237,242));}
                        painter.rect_stroke(cell_rect,0.0,egui::Stroke::new(0.65,Color32::GRAY),egui::StrokeKind::Inside);
                    }
                }
                for row in &plan.pages[self.print_page] {
                    let x=rect.left()+row.x*scale;
                    let y=rect.top()+(row.y-row.size)*scale;
                    if row.code {
                        painter.rect_filled(egui::Rect::from_min_size(egui::pos2(x-3.0*scale,y-2.0*scale),
                            egui::vec2((document::PAGE_WIDTH-row.x-plan.settings.right_pt()+3.0)*scale,(row.size+5.0)*scale)),0.0,Color32::from_rgb(240,242,247));
                    }
                    let color=Color32::from_rgb((row.color[0]*255.0) as u8,(row.color[1]*255.0) as u8,(row.color[2]*255.0) as u8);
                    painter.text(egui::pos2(x,y),egui::Align2::LEFT_TOP,&row.text,
                        egui::FontId::proportional(row.size*scale),color);
                }
                if plan.numbered {
                    painter.text(egui::pos2(rect.center().x,rect.bottom()-plan.settings.bottom_pt()/2.0*scale),egui::Align2::CENTER_BOTTOM,
                        format!("{} / {}",self.print_page+1,plan.pages.len()),egui::FontId::proportional(9.0*scale),Color32::GRAY);
                }
            });
            ui.horizontal_wrapped(|ui|{
                if ui.button("PDF 저장").clicked(){action=Some(0);}
                if ui.button("PDF 저장 후 열기 / 인쇄").clicked(){action=Some(1);}
                if ui.button("기본 프린터 전송").clicked(){self.print_direct_confirm=true;}
            });
            if self.print_direct_confirm {
                ui.separator();
                ui.label("PDF를 저장하고 시스템 기본 인쇄 처리기로 전송합니다. 실제 종이가 출력될 수 있습니다.");
                ui.horizontal(|ui|{
                    if ui.button("확인 · PDF 저장 및 전송").clicked(){action=Some(2);self.print_direct_confirm=false;}
                    if ui.button("취소").clicked(){self.print_direct_confirm=false;}
                });
            }
            ui.small("다른 프린터 또는 가상 PDF 프린터는 PDF 뷰어에서 선택하세요. 범위 출력 시 페이지 번호는 1부터 다시 표시됩니다.");
        });
        self.print_dialog=keep;
        if let Some(action)=action {
            let selected=if self.print_subset {
                match plan.range(self.print_first,self.print_last) {
                    Ok(p)=>p,Err(e)=>{self.status=e;return;}
                }
            }else{plan};
            let default=self.markdown.as_ref().and_then(|d|d.path.file_stem()).and_then(|s|s.to_str()).unwrap_or("작품");
            if let Some(path)=rfd::FileDialog::new().add_filter("PDF",&["pdf"]).set_file_name(format!("{default}.pdf")).save_file(){
                let path=printing::pdf_path(path);
                self.status=match printing::save_pdf(&selected,&path){
                    Ok(()) if action==2=>match printing::submit_print(&path){
                        Ok(message)=>message,
                        Err(e)=>format!("PDF 저장 완료 · 인쇄 전송 실패: {e}"),
                    },
                    Ok(()) if action==1=>match printing::open_pdf(&path){
                        Ok(())=>"PDF 저장 및 뷰어 열기 요청 완료 · 뷰어에서 인쇄하세요.".into(),
                        Err(e)=>format!("PDF 저장 완료 · 뷰어 열기 실패: {e}"),
                    },
                    Ok(())=>"인쇄용 PDF 저장 완료".into(),Err(e)=>e,
                };
            }
        }
    }

    fn draw_markdown(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close
            && self.markdown.as_ref().is_some_and(document::Markdown::dirty) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.md_close = true;
        }
        let composing=self.markdown.as_mut().is_some_and(|d|!d.source&&d.rich.filter_input(ctx));
        let mut save = !composing && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S));
        if !composing {
            let redo=ctx.input_mut(|i|i.consume_key(Modifiers::COMMAND|Modifiers::SHIFT,Key::Z)
                || i.consume_key(Modifiers::COMMAND,Key::U) || i.consume_key(Modifiers::COMMAND,Key::Y));
            let undo=!redo&&ctx.input_mut(|i|i.consume_key(Modifiers::COMMAND,Key::Z));
            if redo||undo{
                if let Some(d)=&mut self.markdown{d.undo_with_focus(redo,ctx);}
            }
        }
        if !composing && ctx.input_mut(|i|i.consume_key(Modifiers::COMMAND,Key::P)){self.begin_print();}
        let mut back = false;
        let mut append = false;
        let mut open = false;
        egui::TopBottomPanel::top("md-toolbar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(if self.menu_hidden {"☰ 메뉴"} else {"☰ 닫기"}).on_hover_text("F2").clicked() {self.menu_hidden=!self.menu_hidden;}
                if ui.small_button("F1 사용법").clicked() {self.help=!self.help;}
                if self.menu_hidden {return;}
                ui.separator();
                ui.menu_button("파일",|ui|{
                    if ui.button("시나리오로 돌아가기").clicked(){back=true;ui.close_menu();}
                    if ui.button("MD 열기").clicked(){open=true;ui.close_menu();}
                    if ui.button("MD 이어 붙이기").clicked(){append=true;ui.close_menu();}
                });
                if ui.button("저장 (Ctrl/Cmd+S)").clicked() { save = true; }
                if ui.button("인쇄 / PDF").clicked() { self.begin_print(); }
                if let Some(d) = &mut self.markdown {
                    ui.menu_button("편집",|ui|{
                        if ui.button("실행 취소 (Ctrl/Cmd+Z)").clicked(){d.undo_with_focus(false,ctx);ui.close_menu();}
                        if ui.button("다시 실행 (Ctrl/Cmd+U)").clicked(){d.undo_with_focus(true,ctx);ui.close_menu();}
                    });
                }
            });
        });
        if save {
            if let Some(d) = &mut self.markdown {
                self.status = match d.save() { Ok(()) => "MD 저장 완료".into(), Err(e) => e };
            }
        }
        if open { self.pick_markdown(); }
        if append {
            if let Some(path) = rfd::FileDialog::new().add_filter("Markdown", &["md","markdown"]).pick_file() {
                if let Some(d) = &mut self.markdown {
                    self.status = match d.append(&path) { Ok(()) => "현재 MD 끝에 추가 완료 · 저장 필요".into(), Err(e) => e };
                }
            }
        }
        if back {
            if self.markdown.as_ref().is_some_and(document::Markdown::dirty) {
                self.status = "MD를 먼저 저장하세요.".into();
            } else { self.markdown = None; self.print_dialog=false; return; }
        }
        egui::TopBottomPanel::bottom("md-status").show(ctx, |ui| {
            if let Some(d) = &self.markdown {
                ui.label(format!("{} · {}자 · {}", d.path.display(),d.text.chars().count(),if d.dirty() {"미저장"} else {"저장됨"}));
            }
            ui.label(&self.status);
        });
        egui::CentralPanel::default().frame(theme::desk_frame(ctx)).show(ctx, |ui| {
            if let Some(d) = &mut self.markdown { d.rich.hide_toolbar=self.menu_hidden; d.draw(ui,&mut self.page_settings); }
        });
        self.draw_print(ctx);
        if self.md_close {
            let mut save_exit = false;
            let mut discard = false;
            let mut cancel = false;
            egui::Window::new("MD 종료 확인").collapsible(false).show(ctx, |ui| {
                ui.label("저장하지 않은 Markdown 변경 사항이 있습니다.");
                if ui.button("저장 후 종료").clicked() { save_exit = true; }
                if ui.button("변경 사항 버리고 종료").clicked() { discard = true; }
                if ui.button("취소").clicked() { cancel = true; }
            });
            if save_exit {
                if let Some(d) = &mut self.markdown {
                    match d.save() { Ok(()) => { self.allow_close = true; self.md_close = false; }, Err(e) => { self.status = e; self.md_close = false; } }
                }
            }
            if discard { self.allow_close = true; self.md_close = false; }
            if cancel { self.md_close = false; }
            if self.allow_close { ctx.send_viewport_cmd(egui::ViewportCommand::Close); }
        }
    }

    fn draw(&mut self, ctx: &egui::Context) {
        self.update_guide(ctx);
        let files=ctx.input_mut(|i|std::mem::take(&mut i.raw.dropped_files));
        self.receive_file_drop(files);
        if self.markdown.is_some() { self.draw_markdown(ctx); self.draw_file_drop(ctx); self.draw_guide(ctx); return; }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close
            && self.project.as_ref().is_some_and(Project::dirty) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        let editor_id = egui::Id::new("manuscript");
        let index_id = egui::Id::new("object-filter");
        let detail_id = egui::Id::new("details-focus");
        let owns_focus = (if self.continuous {ctx.memory(|m|m.has_focus(editor_id))}else{self.scenario_rich.owns_focus(ctx)}) && ctx.input(|i| i.focused);
        let composing = if self.continuous {
            ctx.input_mut(|input| self.manuscript_ime.filter(&mut input.events, owns_focus))
        }else{self.scenario_rich.filter_input(ctx)};
        if !composing {
            let shortcut = |key| ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));
            if shortcut(Key::N) { self.new_blank(); }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::O)) { self.register_selection(); }
            else if shortcut(Key::O) { self.open(false); }
            if shortcut(Key::S) { self.save(); }
            // Let egui TextEdit handle undo in the search and title fields. Only
            // the focused manuscript owns these journal-writing shortcuts.
            if owns_focus {
                if ctx.input_mut(|i|i.consume_key(Modifiers::COMMAND|Modifiers::SHIFT,Key::Z)) || shortcut(Key::U) || shortcut(Key::Y) { self.undo(true); }
                else if shortcut(Key::Z) { self.undo(false); }
            }
            if shortcut(Key::G) { self.navigate_object(); }
            if shortcut(Key::T) { self.title_dialog = self.project.as_ref().map(|p| p.title.clone()); }
            let shifted = Modifiers::COMMAND | Modifiers::SHIFT;
            if ctx.input_mut(|i| i.consume_key(shifted, Key::P)) { self.focus_mode=false;self.preview = !self.preview; }
            else if shortcut(Key::P) {self.begin_print();}
            if ctx.input_mut(|i| i.consume_key(shifted, Key::H)) { self.show_history(); }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F6)) {
                self.focus_mode=false;
                self.pane = (self.pane + 1) % 3;
                if self.pane==1&&!self.continuous{self.pending_selection=Some(self.selection);}
                else{ctx.memory_mut(|m| m.request_focus([index_id, editor_id, detail_id][self.pane]));}
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.help = false; self.history = None; self.history_restore = None; self.preview = false;
                self.title_dialog = None; self.confirm_save = false; self.confirm_close = false; self.pane = 1;
                if self.continuous{ctx.memory_mut(|m|m.request_focus(editor_id));}else{self.pending_selection=Some(self.selection);}
            }
        }

        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(if self.menu_hidden {"☰ 메뉴"} else {"☰ 닫기"}).on_hover_text("F2").clicked() {self.menu_hidden=!self.menu_hidden;}
                if ui.small_button("F1 사용법").clicked() {self.help=!self.help;}
                if self.menu_hidden {return;}
                ui.separator();
                ui.menu_button("파일",|ui|{
                    if ui.button("새 작품").clicked(){self.new_blank();ui.close_menu();}
                    if ui.button("새 작품 폴더 지정").clicked(){self.open(true);ui.close_menu();}
                    if ui.button("작품 열기").clicked(){self.open(false);ui.close_menu();}
                    if ui.add_enabled(self.project.is_some(),egui::Button::new("현재 작품 폴더 보기")).clicked(){self.reveal_project_folder();ui.close_menu();}
                    if ui.button("MD 열기").clicked(){self.pick_markdown();ui.close_menu();}
                    ui.separator();
                    ui.add_enabled_ui(self.project.is_some(),|ui|{
                        if ui.button("인쇄 / PDF").clicked(){self.begin_print();ui.close_menu();}
                        for format in ["docx","hwpx","pdf","txt"]{
                            if ui.button(format!("{} 내보내기",format.to_uppercase())).clicked(){self.export(format);ui.close_menu();}
                        }
                    });
                });
                ui.add_enabled_ui(self.project.is_some(), |ui| {
                    if ui.button("저장").clicked(){self.save();}
                    ui.menu_button("편집",|ui|{
                        if ui.button("실행 취소").clicked(){self.undo(false);ui.close_menu();}
                        if ui.button("다시 실행").clicked(){self.undo(true);ui.close_menu();}
                        if ui.button("제목 수정").clicked(){self.title_dialog=self.project.as_ref().map(|p|p.title.clone());ui.close_menu();}
                        if ui.button("편집 이력").clicked(){self.show_history();ui.close_menu();}
                    });
                    ui.menu_button("오브젝트",|ui|{
                        if ui.button("등록").clicked(){self.register_selection();ui.close_menu();}
                        if ui.button("다음 등장").clicked(){self.navigate_object();ui.close_menu();}
                        if ui.button("정보 패널 열기").clicked(){self.focus_mode=false;ui.close_menu();}
                    });
                });
                ui.menu_button("보기",|ui|{
                    if ui.button(if self.continuous{"시각 편집"}else{"원본 소스"}).clicked(){
                        self.continuous=!self.continuous;self.scenario_rich.invalidate();self.pending_selection=Some(self.selection);ui.close_menu();
                    }
                    if ui.button("서식 미리보기").clicked(){self.focus_mode=false;self.preview=!self.preview;ui.close_menu();}
                    if ui.button("F1 도움말").clicked(){self.help=!self.help;ui.close_menu();}
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                    if ui.button(if self.focus_mode{"정보 패널 열기"}else{"집필 모드"}).clicked(){self.focus_mode=!self.focus_mode;}
                });
            });
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            if self.manuscript_ime.preedit.is_empty() {
                ui.label(&self.status);
            } else {
                ui.label(RichText::new(format!("한글 조합 중: {}", self.manuscript_ime.preedit)).weak());
            }
            if let Some(p) = &self.project {
                ui.label(format!("{} · {}자 · {}", p.layout.root.display(),
                    p.buffer.text.chars().count(), if p.dirty() { "TXT 미저장" } else { "저장됨" }));
            }
        });
        if !self.focus_mode {
        egui::SidePanel::left("objects").default_width(180.0).min_width(140.0).show(ctx, |ui| {
            ui.heading("오브젝트");
            ui.add(TextEdit::singleline(&mut self.filter).id(index_id).hint_text("검색"));
            if let Some(p) = &self.project {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for object in p.engine.entities() {
                        if !object.name.contains(&self.filter) &&
                            !object.aliases.iter().any(|a| a.contains(&self.filter)) { continue; }
                        if ui.selectable_label(self.selected.as_deref() == Some(object.id.as_str()),
                            format!("{} · {}", object.name, object.category)).clicked() {
                            self.selected = Some(object.id.clone());
                        }
                    }
                });
            }
        });
        egui::SidePanel::right("details").default_width(220.0).min_width(180.0).show(ctx, |ui| {
            ui.heading(if self.preview { "서식 미리보기" } else { "상세 정보" });
            if ui.interact(ui.available_rect_before_wrap(), detail_id, egui::Sense::focusable_noninteractive()).has_focus() {
                ui.label("F6 · Esc: 원고로 이동");
            }
            if let Some(p) = &self.project {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if self.preview {
                        for line in p.buffer.text.lines() {
                            let parsed = parse_line(line);
                            let text = RichText::new(parsed.content);
                            match parsed.kind {
                                ElementKind::Scene => { ui.label(text.strong().size(18.0)); }
                                ElementKind::Dialogue => { ui.label(text.color(Color32::from_rgb(70, 140, 220))); }
                                ElementKind::Description => { ui.label(text.italics()); }
                                ElementKind::Narration => { ui.label(text.color(Color32::from_rgb(120, 150, 100))); }
                                ElementKind::Note => {}
                                _ => { ui.label(text); }
                            }
                        }
                    } else if let Some(object) = self.selected.as_deref().and_then(|id| p.engine.get_by_id(id)) {
                        ui.heading(&object.name);
                        ui.label(format!("유형: {}", object.category));
                        ui.label(format!("별칭: {}", object.aliases.join(", ")));
                        ui.separator();
                        for mention in p.engine.scan_document(&p.buffer.text).iter()
                            .filter(|m| m.object_id == object.id) {
                            if ui.button(format!("{}행 · {}", mention.line_index + 1, mention.matched_name)).clicked() {
                                self.pending_selection = Some((mention.char_offset,
                                    mention.char_offset + mention.matched_name.chars().count()));
                            }
                        }
                    } else {
                        ui.label("오브젝트를 선택하면 등장 위치와 상세 정보가 표시됩니다.");
                    }
                });
            }
        });
        }
        egui::CentralPanel::default().frame(theme::desk_frame(ctx)).show(ctx, |ui| {
            if let Some(p) = &mut self.project {
                if !self.menu_hidden { ui.horizontal_wrapped(|ui|{
                    ui.heading(&p.title);
                    if self.page_settings.controls(ui) {self.pending_selection=Some(self.selection);}
                }); }
                self.scenario_rich.hide_toolbar=self.menu_hidden;
                let settings=self.page_settings;
                if !self.continuous {
                    if let Some(selection)=self.pending_selection.take(){self.scenario_rich.request_source_selection(selection);}
                    if let Some(next)=self.scenario_rich.draw_scenario(ui,&p.buffer.text,settings){
                        self.status=match p.edit(&next){Ok(())=>"SQLite 편집 기록 저장 · Ctrl/Cmd+S: TXT 저장".into(),Err(e)=>{self.scenario_rich.invalidate();format!("편집 기록 오류: {e}")}};
                    }
                    if let Some(selection)=self.scenario_rich.source_selection(ctx,&p.buffer.text){self.selection=selection;}
                    return;
                }
                let full = p.buffer.text.clone();
                let pages = if self.continuous { vec![0..full.len()] } else { document::measured_pages_with(ui,&full,false,settings) };
                let mut jump = self.pending_selection.take();
                if let Some((start,_)) = jump {
                    let at = char_to_byte(&full,start);
                    self.scenario_page = pages.iter().position(|r| at < r.end).unwrap_or(pages.len()-1);
                }
                self.scenario_page = self.scenario_page.min(pages.len()-1);
                let mut target = self.scenario_page;
                if !self.continuous {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(target>0,egui::Button::new("이전 페이지")).clicked() { target -= 1; }
                        ui.label(format!("페이지 {} / {}",self.scenario_page+1,pages.len()));
                        if ui.add_enabled(target+1<pages.len(),egui::Button::new("다음 페이지")).clicked() { target += 1; }
                    });
                }
                if target != self.scenario_page {
                    self.scenario_page = target;
                    let at = full[..pages[target].start].chars().count();
                    jump = Some((at,at));
                }
                let active = self.scenario_page;
                let span = pages[active].clone();
                let offset = full[..span.start].chars().count();
                let mut text = full[span.clone()].to_owned();
                if let Some((start,end)) = jump {
                    let len = text.chars().count();
                    let start = start.saturating_sub(offset).min(len);
                    let end = end.saturating_sub(offset).min(len);
                    let mut state = TextEdit::load_state(ctx,editor_id).unwrap_or_default();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(start),egui::text::CCursor::new(end))));
                    state.store(ctx,editor_id);
                    ctx.memory_mut(|m| m.request_focus(editor_id));
                    self.selection = (offset+start,offset+end);
                }
                let mut layouter = |ui: &egui::Ui, raw: &str, wrap_width: f32| {
                    let mut job = manuscript_layout(raw, egui::TextStyle::Body.resolve(ui.style()),
                        ui.visuals().text_color(), ui.visuals().dark_mode);
                    job.wrap.max_width = wrap_width;
                    ui.fonts(|fonts| fonts.layout_job(job))
                };
                let mut changed = false;
                let mut selected_page = None;
                let continuous = self.continuous;
                let mut editor = |ui: &mut egui::Ui| {
                    let output = TextEdit::multiline(&mut text).id(editor_id)
                        .desired_width(f32::INFINITY).desired_rows(if continuous {24} else {1})
                        .font(egui::TextStyle::Body).layouter(&mut layouter).show(ui);
                    if let Some(range) = output.cursor_range {
                        self.selection = (offset+range.primary.ccursor.index,offset+range.secondary.ccursor.index);
                        if jump.is_some() {
                            let rect = output.galley.pos_from_cursor(&range.primary).translate(output.galley_pos.to_vec2());
                            ui.scroll_to_rect(rect,Some(egui::Align::Center));
                        }
                    }
                    if output.response.lost_focus() { self.manuscript_ime.preedit.clear(); }
                    changed = output.response.changed();
                };
                egui::ScrollArea::both().show(ui, |ui| {
                    if continuous { editor(ui); }
                    else {
                        for (i,r) in pages.iter().enumerate() {
                            document::paper_with(ui,i+1,pages.len(),settings,|ui| {
                                if i == active { editor(ui); }
                                else {
                                    let job = manuscript_layout(&full[r.clone()],egui::TextStyle::Body.resolve(ui.style()),
                                        ui.visuals().text_color(),ui.visuals().dark_mode);
                                    if ui.add(egui::Label::new(job).sense(egui::Sense::click())).clicked()
                                        || ui.button("이 페이지 편집").clicked() { selected_page=Some(i); }
                                }
                            });
                        }
                    }
                });
                if changed {
                    let mut next = full.clone();
                    next.replace_range(span,&text);
                    self.status = match p.edit(&next) {
                        Ok(()) => "SQLite 편집 기록 저장 · Ctrl/Cmd+S: TXT 저장".into(),
                        Err(e) => format!("편집 기록 오류: {e}"),
                    };
                    if !self.continuous {
                        let updated = document::measured_pages_with(ui,&p.buffer.text,false,settings);
                        let at = char_to_byte(&p.buffer.text,self.selection.0);
                        let page = updated.iter().position(|r| at < r.end).unwrap_or(updated.len()-1);
                        if page != active || updated[page].start != pages[active].start {
                            self.pending_selection = Some(self.selection);
                            ctx.request_repaint();
                        }
                    }
                }
                if let Some(i) = selected_page {
                    let at = full[..pages[i].start].chars().count();
                    self.pending_selection = Some((at,at));
                    ctx.request_repaint();
                }
            } else {
                ui.centered_and_justified(|ui| { if ui.button("새 원고 다시 열기").clicked() {self.new_blank();} });
            }
        });
        self.draw_print(ctx);
        self.draw_file_drop(ctx);
        self.draw_guide(ctx);
        if let Some(items) = &self.history {
            let mut keep = true;
            let mut restore = None;
            egui::Window::new("편집 이력").open(&mut keep).show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(350.0).show(ui, |ui| {
                    for item in items {
                        ui.label(item.label());
                        match item {
                            HistoryItem::Snapshot { .. } => {
                                if ui.button("이 저장본을 원고로 복원").clicked() { restore = Some(item.clone()); }
                            }
                            HistoryItem::Deletion { .. } => {
                                if ui.button("삭제 문장을 커서 위치에 삽입").clicked() { restore = Some(item.clone()); }
                            }
                        }
                    }
                });
            });
            if let Some(item) = restore {
                self.history_restore = Some(item);
                keep = false;
            }
            if !keep { self.history = None; }
        }
        if let Some(item) = self.history_restore.take() {
            let mut accept = false;
            let mut cancel = false;
            egui::Window::new("복원 확인").collapsible(false).show(ctx, |ui| {
                let (content, label) = match &item {
                    HistoryItem::Snapshot { content, .. } => (content, "현재 원고의 저장본을 남긴 후 전체 원고를 교체합니다."),
                    HistoryItem::Deletion { content, .. } => (content, "원고 커서 위치에 삽입합니다. 기존 선택 영역은 삭제하지 않습니다."),
                };
                ui.label(label);
                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| { ui.label(content); });
                if ui.button("복원").clicked() { accept = true; }
                if ui.button("취소").clicked() { cancel = true; }
            });
            if accept {
                if let Some(p) = &mut self.project {
                    match item {
                        HistoryItem::Snapshot { content, .. } => {
                            let result = p.restore_snapshot(&content);
                            if result.is_ok() { self.pending_selection = Some((0, 0)); }
                            self.report(result, "저장본 복원 완료 · TXT 저장 필요");
                        }
                        HistoryItem::Deletion { content, .. } => {
                            let start = self.selection.0.max(self.selection.1);
                            match p.restore_deleted(start, &content) {
                                Ok(end) => {
                                    self.pending_selection = Some((end, end));
                                    self.status = "삭제 문장 복원 완료 · TXT 저장 필요".into();
                                }
                                Err(e) => self.status = e,
                            }
                        }
                    }
                }
            } else if !cancel { self.history_restore = Some(item); }
        }
        if let Some(mut title) = self.title_dialog.take() {
            let mut keep = true;
            let mut apply = false;
            egui::Window::new("작품 제목").open(&mut keep).show(ctx, |ui| {
                ui.add(TextEdit::singleline(&mut title).id(self.title_editor_id()));
                if ui.button("적용").clicked() { apply = true; }
            });
            if apply && !title.trim().is_empty() {
                self.apply_title(title.trim());
            } else if keep { self.title_dialog = Some(title); }
        }
        if self.confirm_close {
            let mut save = false;
            let mut journal_only = false;
            let mut cancel = false;
            egui::Window::new("작품 종료").collapsible(false).show(ctx, |ui| {
                ui.label("TXT에 저장하지 않은 편집 내용이 있습니다.");
                if self.project.as_ref().is_some_and(|p| p.recovery) {
                    ui.label("복구된 원고를 저장하면 기존 TXT를 교체합니다. 백업은 유지됩니다.");
                }
                if ui.button("원고 저장 후 종료").clicked() { save = true; }
                if ui.button("SQLite 기록만 보존하고 종료").clicked() { journal_only = true; }
                if ui.button("취소").clicked() { cancel = true; }
            });
            if save {
                if let Some(p) = &mut self.project {
                    match p.save() {
                        Ok(()) => { self.allow_close = true; self.confirm_close = false; }
                        Err(e) => { self.status = e; self.confirm_close = false; }
                    }
                }
            }
            if journal_only {
                self.allow_close = true;
                self.confirm_close = false;
            }
            if cancel { self.confirm_close = false; }
            if self.allow_close { ctx.send_viewport_cmd(egui::ViewportCommand::Close); }
        }
        if self.confirm_save {
            let mut proceed = false;
            let mut cancel = false;
            egui::Window::new("복구 원고 저장").collapsible(false).show(ctx, |ui| {
                ui.label("복구본으로 TXT를 교체합니다. 기존 TXT 백업은 유지됩니다.");
                if ui.button("복구본 저장").clicked() { proceed = true; }
                if ui.button("취소").clicked() { cancel = true; }
            });
            if proceed || cancel { self.confirm_save = false; }
            if proceed { self.save_confirmed(); }
        }
    }
}

// The same UI entry is exercised by the headless egui integration tests.
impl eframe::App for Desktop {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw(ctx);
    }
}

fn install_korean_font(ctx: &egui::Context) {
    // Use installed system fonts. Never package or redistribute font files.
    let win=std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(||PathBuf::from("C:/Windows")).join("Fonts");
    let home=std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let choices=[
        ("Courier Prime Bold",home.join("Library/Fonts/Courier Prime Bold.ttf")),
        ("Courier New Bold",win.join("courbd.ttf")),
        ("Courier New Bold",PathBuf::from("/System/Library/Fonts/Supplemental/Courier New Bold.ttf")),
        ("Liberation Mono Bold",PathBuf::from("/usr/share/fonts/truetype/liberation2/LiberationMono-Bold.ttf")),
        ("Liberation Mono Bold",PathBuf::from("/usr/share/fonts/truetype/liberation/LiberationMono-Bold.ttf")),
        ("Courier New",win.join("cour.ttf")),
        ("Courier New",PathBuf::from("/System/Library/Fonts/Supplemental/Courier New.ttf")),
        ("D2Coding",win.join("D2Coding.ttc")),
        ("D2Coding",home.join("Library/Fonts/D2Coding.ttc")),
        ("Nanum Gothic Coding",PathBuf::from("/usr/share/fonts/truetype/nanum/NanumGothicCoding.ttf")),
        ("맑은 고딕",win.join("malgun.ttf")),
        ("바탕",win.join("batang.ttc")),
        ("Arial",win.join("arial.ttf")),
        ("Times New Roman",win.join("times.ttf")),
        ("Apple SD Gothic Neo",PathBuf::from("/System/Library/Fonts/AppleSDGothicNeo.ttc")),
        ("AppleMyungjo",PathBuf::from("/System/Library/Fonts/Supplemental/AppleMyungjo.ttf")),
        ("Noto Sans CJK",PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc")),
        ("Noto Serif CJK",PathBuf::from("/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc")),
    ];
    let mut fonts=egui::FontDefinitions::default();
    let mut loaded=Vec::new();
    for (name,path) in choices{
        if let Ok(bytes)=fs::read(path){
            let id=format!("repo-face:{name}");
            fonts.font_data.insert(id.clone(),egui::FontData::from_owned(bytes).into());
            loaded.push((name,id));
        }
    }
    if let Some((_,id))=loaded.iter().find(|(name,_)|["맑은 고딕","Apple SD Gothic Neo","Noto Sans CJK"].contains(name)){
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0,id.clone());
        fonts.families.entry(egui::FontFamily::Monospace).or_default().push(id.clone());
    }
    let fallback=fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    let mut writing=Vec::new();
    if let Some((_,id))=loaded.iter().find(|(name,_)|["바탕","AppleMyungjo","Noto Serif CJK","Times New Roman"].contains(name)){
        writing.push(id.clone());
    }
    writing.extend(fallback.iter().filter(|id|!writing.contains(id)).cloned().collect::<Vec<_>>());
    fonts.families.insert(egui::FontFamily::Name("repo-writing".into()),writing);
    // Typewriter face for English; installed coding and Korean fallback for Hangul.
    let mut screenplay=Vec::new();
    for preferred in ["Courier Prime Bold","Courier New Bold","Liberation Mono Bold","Courier New","D2Coding","Nanum Gothic Coding","바탕","AppleMyungjo","Noto Serif CJK"]{
        if let Some((_,id))=loaded.iter().find(|(name,_)|*name==preferred){
            if !screenplay.contains(id){screenplay.push(id.clone());}
        }
    }
    for id in fonts.families.get(&egui::FontFamily::Monospace).into_iter().flatten().chain(fallback.iter()){
        if !screenplay.contains(id){screenplay.push(id.clone());}
    }
    fonts.families.insert(egui::FontFamily::Name("repo-screenplay".into()),screenplay);
    for (_,id) in loaded{
        let mut family=vec![id.clone()];
        family.extend(fallback.iter().filter(|f|*f!=&id).cloned());
        fonts.families.insert(egui::FontFamily::Name(id.into()),family);
    }
    for path in [win.join("malgunbd.ttf"),PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc")]{
        if let Ok(bytes)=fs::read(path){
            fonts.font_data.insert("repo-bold".into(),egui::FontData::from_owned(bytes).into());
            let mut family=vec!["repo-bold".to_owned()];family.extend(fallback.clone());
            fonts.families.insert(egui::FontFamily::Name("repo-bold".into()),family);break;
        }
    }
    ctx.set_fonts(fonts);
}

fn main() -> eframe::Result<()> {
    #[cfg(feature = "gui-smoke")]
    if let Some(directory) = smoke::argument() {
        return smoke::run(&directory);
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1200.0, 800.0])
            .with_min_inner_size([800.0, 480.0]).with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("repo · 집필실", options, Box::new(|cc| {
        install_korean_font(&cc.egui_ctx);
        theme::install(&cc.egui_ctx);
        let mut desktop=Desktop{focus_mode:true,menu_hidden:true,..Default::default()};
        desktop.new_blank();
        Ok(Box::new(desktop))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gui_test_root(label: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("repo-{label}-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn gui_frame(ctx: &egui::Context, desktop: &mut Desktop, time: f64, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            time: Some(time), events, focused: true,
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| desktop.draw(ctx));
    }

    fn command_key(key: Key, mac: bool) -> egui::Event {
        egui::Event::Key {
            key, physical_key: Some(key), pressed: true, repeat: false,
            modifiers: if mac { Modifiers::COMMAND | Modifiers::MAC_CMD }
                else { Modifiers::COMMAND | Modifiers::CTRL },
        }
    }

    fn journal_edits(desktop: &Desktop) -> i64 {
        let db = rusqlite::Connection::open(&desktop.project.as_ref().unwrap().layout.database).unwrap();
        db.query_row("SELECT COUNT(*) FROM repo_edit_journal", [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn blank_draft_is_clean_and_accepts_first_text_without_picker() {
        let root=gui_test_root("blank-start");
        let mut app=Desktop{focus_mode:true,menu_hidden:true,..Default::default()};
        app.set_project(new_draft(&root).unwrap());
        assert!(!app.project.as_ref().unwrap().dirty());
        assert_eq!(app.project.as_ref().unwrap().buffer.text,"");
        let ctx=egui::Context::default();
        gui_frame(&ctx,&mut app,0.0,vec![]);
        gui_frame(&ctx,&mut app,0.1,vec![]);
        assert!(app.scenario_rich.owns_focus(&ctx));
        gui_frame(&ctx,&mut app,0.2,vec![egui::Event::Text("첫 시나리오".into())]);
        assert_eq!(app.project.as_ref().unwrap().buffer.text,"첫 시나리오");
        app.save_confirmed();
        assert_eq!(fs::read_to_string(&app.project.as_ref().unwrap().layout.main_txt).unwrap(),"첫 시나리오");
        drop(app);fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn held_guide_requires_three_seconds_and_cancels_shortcuts() {
        let mut g=HoldGuide::default();
        assert_eq!(g.update(0.0,true,true,true),Some(3.0));
        assert_eq!(g.update(2.0,true,true,true),Some(1.0));
        assert_eq!(g.update(3.0,true,true,true),Some(0.0));
        assert_eq!(g.update(3.1,false,true,true),None);
        assert_eq!(g.update(4.0,true,true,true),Some(3.0));
        assert_eq!(g.update(4.1,true,false,true),None);
        assert_eq!(g.update(8.0,true,true,true),None);
        assert_eq!(g.update(8.1,false,true,true),None);
        assert_eq!(g.update(9.0,true,true,true),Some(3.0));
        assert_eq!(g.update(10.0,true,true,false),None);
    }

    #[test]
    fn persistent_object_ids_are_retained_without_repeated_writes() {
        let root=gui_test_root("object-cache");
        let mut p=Project::open(&root,true).unwrap();
        p.edit("[[민준]]").unwrap();
        let id=p.engine.lookup("민준").unwrap().to_owned();
        let db=rusqlite::Connection::open(&p.layout.database).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        // Reindexing an unchanged marker must not acquire another write lock.
        p.index_objects().unwrap();
        db.execute_batch("ROLLBACK").unwrap();
        p.edit("[[준|민준]] 다른 문장").unwrap();
        assert_eq!(p.engine.lookup("준"),Some(id.as_str()));
        p.undo().unwrap();p.redo().unwrap();
        assert_eq!(p.engine.lookup("민준"),Some(id.as_str()));
        p.save().unwrap();drop(db);drop(p);
        let p=Project::open(&root,false).unwrap();
        assert_eq!(p.engine.lookup("준"),Some(id.as_str()));
        drop(p);fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dropped_md_opens_and_second_file_can_append_without_overwriting_sources() {
        let root=gui_test_root("md-drop");
        let a=root.join("a.MD");let b=root.join("b.md");let unsupported=root.join("x.txt");
        fs::write(&a,"# A\n").unwrap();fs::write(&b,"# B\n").unwrap();fs::write(&unsupported,"text").unwrap();
        let mut desktop=Desktop::default();
        let ctx=egui::Context::default();
        let frame=|d:&mut Desktop,path:PathBuf|{
            let raw=egui::RawInput{dropped_files:vec![egui::DroppedFile{path:Some(path),..Default::default()}],
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1200.0,800.0))),..Default::default()};
            let _=ctx.run(raw,|ctx|d.draw(ctx));
        };
        frame(&mut desktop,a.clone());
        assert_eq!(desktop.markdown.as_ref().unwrap().text,"# A\n");
        frame(&mut desktop,b.clone());
        assert_eq!(desktop.dropped_markdown.as_ref(),Some(&b));
        desktop.resolve_file_drop(true);
        assert_eq!(desktop.markdown.as_ref().unwrap().text,"# A\n\n# B\n");
        assert_eq!(fs::read_to_string(&a).unwrap(),"# A\n");
        assert_eq!(fs::read_to_string(&b).unwrap(),"# B\n");
        frame(&mut desktop,b.clone());
        desktop.resolve_file_drop(false);
        assert!(desktop.drop_notice.is_some());
        assert!(desktop.markdown.as_ref().unwrap().dirty());
        desktop.drop_notice=None;
        frame(&mut desktop,unsupported);
        assert!(desktop.drop_notice.as_ref().unwrap().contains("지원하지 않는 파일"));
        drop(desktop);fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gui_title_and_search_undo_stay_local_and_do_not_write_the_manuscript_journal() {
        for mac in [false, true] {
            let root = gui_test_root("undo-focus");
            let mut app = Desktop::default();
            app.open_path(&root, true).unwrap();
            app.apply_title("제목");
            app.project.as_mut().unwrap().edit("원고 초안").unwrap();
            app.project.as_mut().unwrap().edit("원고 수정").unwrap();
            let journal_before = journal_edits(&app);
            let ctx = egui::Context::default();

            gui_frame(&ctx, &mut app, 0.0, Vec::new());
            gui_frame(&ctx, &mut app, 1.0, vec![command_key(Key::T, mac)]);
            // A new egui window first registers its widgets in a sizing pass.
            gui_frame(&ctx, &mut app, 1.5, Vec::new());
            ctx.memory_mut(|m| m.request_focus(app.title_editor_id()));
            gui_frame(&ctx, &mut app, 1.75, Vec::new());
            assert!(ctx.memory(|m| m.has_focus(app.title_editor_id())));
            gui_frame(&ctx, &mut app, 2.0, vec![egui::Event::Text("추가".into())]);
            assert_ne!(app.title_dialog.as_deref(), Some("제목"));
            gui_frame(&ctx, &mut app, 3.0, vec![command_key(Key::Z, mac)]);
            assert_eq!(app.title_dialog.as_deref(), Some("제목"));
            assert_eq!(journal_edits(&app), journal_before);
            assert_eq!(app.project.as_ref().unwrap().buffer.text, "원고 수정");

            app.title_dialog = None;
            ctx.memory_mut(|m| m.request_focus(egui::Id::new("object-filter")));
            gui_frame(&ctx, &mut app, 4.0, Vec::new());
            gui_frame(&ctx, &mut app, 5.0, vec![egui::Event::Text("검색".into())]);
            assert_eq!(app.filter, "검색");
            gui_frame(&ctx, &mut app, 6.0, vec![command_key(Key::Z, mac)]);
            assert!(app.filter.is_empty());
            assert_eq!(journal_edits(&app), journal_before);
            assert_eq!(app.project.as_ref().unwrap().buffer.text, "원고 수정");

            app.pending_selection=Some((0,0));
            gui_frame(&ctx,&mut app,6.5,Vec::new());
            gui_frame(&ctx, &mut app, 7.0, vec![command_key(Key::Z, mac)]);
            assert_eq!(app.project.as_ref().unwrap().buffer.text, "원고 초안");
            assert!(journal_edits(&app) > journal_before);
            gui_frame(&ctx, &mut app, 8.0, vec![command_key(Key::U, mac)]);
            assert_eq!(app.project.as_ref().unwrap().buffer.text, "원고 수정");
            drop(app);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn scenario_visual_editor_edits_hidden_wrappers_and_journals_source(){
        let root=gui_test_root("scenario-visual");
        let mut app=Desktop::default();app.open_path(&root,true).unwrap();
        app.project.as_mut().unwrap().edit("@@ [[장소:서울역]]으로 가자 @@\n# 다음 장면").unwrap();
        app.pending_selection=Some((0,0));
        let ctx=egui::Context::default();
        gui_frame(&ctx,&mut app,0.0,Vec::new());
        gui_frame(&ctx,&mut app,0.2,Vec::new());
        assert!(app.scenario_rich.owns_focus(&ctx));
        let end="@@ [[장소:서울역]]으로 가자".chars().count();
        app.pending_selection=Some((end,end));
        gui_frame(&ctx,&mut app,0.4,Vec::new());
        gui_frame(&ctx,&mut app,0.6,vec![egui::Event::Text("!".into())]);
        assert_eq!(app.project.as_ref().unwrap().buffer.text,"@@ [[장소:서울역]]으로 가자! @@\n# 다음 장면");
        gui_frame(&ctx,&mut app,0.8,vec![command_key(Key::Z,false)]);
        assert_eq!(app.project.as_ref().unwrap().buffer.text,"@@ [[장소:서울역]]으로 가자 @@\n# 다음 장면");
        gui_frame(&ctx,&mut app,1.0,Vec::new());
        gui_frame(&ctx,&mut app,1.2,vec![command_key(Key::U,false)]);
        assert_eq!(app.project.as_ref().unwrap().buffer.text,"@@ [[장소:서울역]]으로 가자! @@\n# 다음 장면");
        app.save_confirmed();
        assert!(fs::read_to_string(root.join("script/main.txt")).unwrap().contains("[[장소:서울역]]"));
        drop(app);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn gui_replacing_the_project_dismisses_its_title_draft_and_writes_only_the_current_title() {
        let first = gui_test_root("title-first");
        let second = gui_test_root("title-second");
        let mut app = Desktop::default();
        app.open_path(&second, true).unwrap();
        app.apply_title("두 번째 작품");
        app.save_confirmed();
        app.open_path(&first, true).unwrap();
        app.apply_title("첫 번째 작품");
        app.save_confirmed();
        let ctx = egui::Context::default();

        gui_frame(&ctx, &mut app, 0.0, Vec::new());
        gui_frame(&ctx, &mut app, 1.0, vec![command_key(Key::T, false)]);
        let old_title_id = app.title_editor_id();
        gui_frame(&ctx, &mut app, 1.5, Vec::new());
        ctx.memory_mut(|m| m.request_focus(old_title_id));
        gui_frame(&ctx, &mut app, 1.75, Vec::new());
        gui_frame(&ctx, &mut app, 2.0, vec![egui::Event::Text("미저장 변경".into())]);
        assert_ne!(app.title_dialog.as_deref(), Some("첫 번째 작품"));
        assert!(app.open_path(&second.join("missing"), false).is_err());
        assert!(app.title_dialog.is_some(), "A failed open keeps the current draft");

        app.open_path(&second, false).unwrap();
        assert!(app.title_dialog.is_none(), "The old Apply button must not survive a switch");
        assert_ne!(app.title_editor_id(), old_title_id);
        assert_eq!(app.project.as_ref().unwrap().journal.title().unwrap().as_deref(), Some("두 번째 작품"));
        gui_frame(&ctx, &mut app, 3.0, Vec::new());
        gui_frame(&ctx, &mut app, 4.0, vec![command_key(Key::T, false)]);
        assert_eq!(app.title_dialog.as_deref(), Some("두 번째 작품"));

        // The window's Apply action calls this same persistence path.
        app.apply_title("새 두 번째 제목");
        drop(app);
        assert_eq!(Project::open(&second, false).unwrap().title, "새 두 번째 제목");
        assert_eq!(Project::open(&first, false).unwrap().title, "첫 번째 작품");
        fs::remove_dir_all(first).unwrap();
        fs::remove_dir_all(second).unwrap();
    }

    #[test]
    fn native_ime_filters_predictions_and_only_applies_commit() {
        use egui::{Event, ImeEvent};
        let mut ime = ManuscriptIme::default();
        let mut preedit = vec![Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Preedit("ㅎ".into()))];
        assert!(ime.filter(&mut preedit, true));
        assert!(preedit.is_empty());
        assert_eq!(ime.preedit, "ㅎ");

        let mut commit = vec![Event::Key {
            key: Key::Enter, physical_key: Some(Key::Enter),
            pressed: true, repeat: false, modifiers: Modifiers::NONE,
        }, Event::Ime(ImeEvent::Disabled), Event::Ime(ImeEvent::Commit("한".into())),
            Event::Ime(ImeEvent::Enabled), Event::Ime(ImeEvent::Preedit("ㄱ".into()))];
        assert!(ime.filter(&mut commit, true));
        assert_eq!(commit, vec![Event::Text("한".into())]);
        assert_eq!(ime.preedit, "ㄱ");

        let mut cancel = vec![Event::Ime(ImeEvent::Disabled)];
        assert!(ime.filter(&mut cancel, true));
        assert!(cancel.is_empty());
        assert!(ime.preedit.is_empty());
    }

    #[test]
    fn native_ime_does_not_steal_events_from_other_fields() {
        use egui::{Event, ImeEvent};
        let mut ime = ManuscriptIme { preedit: "ㅎ".into() };
        let mut input = vec![Event::Ime(ImeEvent::Commit("한".into()))];
        assert!(!ime.filter(&mut input, false));
        assert_eq!(input, vec![Event::Ime(ImeEvent::Commit("한".into()))]);
        assert!(ime.preedit.is_empty());
    }

    #[test]
    fn manuscript_widget_journals_commit_but_not_cancelled_preedit() {
        use egui::{Event, ImeEvent};
        let root = std::env::temp_dir().join(format!("repo-ime-test-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&root).unwrap();
        let mut project = Project::open(&root, true).unwrap();
        project.edit("😀나무가 있다").unwrap();
        project.save().unwrap();

        let ctx = egui::Context::default();
        let editor_id = egui::Id::new("ime-regression-manuscript");
        let mut ime = ManuscriptIme::default();
        let mut frame = |events, select: bool| {
            let input = egui::RawInput { events, focused: true, ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                if select {
                    let mut state = TextEdit::load_state(ctx, editor_id).unwrap_or_default();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(1), egui::text::CCursor::new(3))));
                    state.store(ctx, editor_id);
                    ctx.memory_mut(|m| m.request_focus(editor_id));
                }
                ctx.input_mut(|input| ime.filter(&mut input.events, true));
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut text = project.buffer.text.clone();
                    if TextEdit::multiline(&mut text).id(editor_id).show(ui).response.changed() {
                        project.edit(&text).unwrap();
                    }
                });
            });
            project.buffer.text.clone()
        };
        assert_eq!(frame(vec![], true), "😀나무가 있다");
        assert_eq!(frame(vec![Event::Ime(ImeEvent::Preedit("ㅎ".into()))], false), "😀나무가 있다");
        assert_eq!(frame(vec![Event::Ime(ImeEvent::Disabled)], false), "😀나무가 있다");
        assert_eq!(frame(vec![Event::Ime(ImeEvent::Preedit("하".into()))], false), "😀나무가 있다");
        assert_eq!(frame(vec![Event::Ime(ImeEvent::Commit("한글".into()))], false), "😀한글가 있다");
        assert_eq!(frame(vec![Event::Ime(ImeEvent::Preedit("ㄱ".into()))], false), "😀한글가 있다");
        drop(frame);
        project.undo().unwrap();
        assert_eq!(project.buffer.text, "😀나무가 있다");
        project.redo().unwrap();
        assert_eq!(project.buffer.text, "😀한글가 있다");
        drop(project);
        let recovered = Project::open(&root, false).unwrap();
        assert_eq!(recovered.buffer.text, "😀한글가 있다");
        drop(recovered);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inline_layout_preserves_raw_unicode_and_line_endings() {
        let raw = "# 장면\r\n@@ 대사 @@\n## 지문 ##\n₩₩ 설명 ₩₩\n// 메모\n😀철수";
        let job = manuscript_layout(raw, egui::FontId::default(), Color32::BLACK, false);
        assert_eq!(job.text, raw);
        assert_eq!(job.sections.len(), 6);
        assert_ne!(job.sections[0].format.color, job.sections[1].format.color);
        assert!(job.sections[2].format.italics);
    }
    #[test]
    fn mention_navigation_uses_char_offsets_and_wraps() {
        let mut engine = ObjectEngine::new();
        let id = engine.register("철수", "character");
        engine.add_alias(&id, "김철수");
        let raw = "😀 김철수가 왔다. 철수는 갔다.";
        let first = next_mention(&engine, raw, &id, 0).unwrap();
        assert_eq!(&raw[char_to_byte(raw, first.0)..char_to_byte(raw, first.1)], "김철수");
        let second = next_mention(&engine, raw, &id, first.1).unwrap();
        assert_eq!(&raw[char_to_byte(raw, second.0)..char_to_byte(raw, second.1)], "철수");
        assert_eq!(next_mention(&engine, raw, &id, second.1), Some(first));
    }
    #[test]
    fn replacement_preserves_utf8_and_suffix() {
        for (old, new) in [("철수😀는 학교에 간다", "철수😀는 집에 간다"),
            ("가나다", "가나"), ("", "한글"), ("한글", ""), ("a", "a"), ("a\r\nb", "a\nb")] {
            let (start, end, new_end) = replacement(old, new);
            let mut result = old.to_owned();
            result.replace_range(start..end, &new[start..new_end]);
            assert_eq!(result, new);
        }
    }
    #[test]
    fn second_desktop_writer_is_rejected_and_lock_released() {
        let root = std::env::temp_dir().join(format!("repo-desktop-lock-test-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&root).unwrap();
        let first = Project::open(&root, true).unwrap();
        assert!(Project::open(&root, false).is_err());
        drop(first);
        let reopened = Project::open(&root, false).unwrap();
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn legacy_native_metadata_and_revisions_remain_readable() {
        let root = std::env::temp_dir().join(format!("repo-legacy-test-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(root.join("script")).unwrap();
        fs::write(root.join("script/main.txt"), "철수가 왔다.").unwrap();
        let db = rusqlite::Connection::open(root.join("project.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE project_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
            CREATE TABLE objects(id INTEGER PRIMARY KEY,type TEXT NOT NULL,name TEXT NOT NULL UNIQUE,deleted INTEGER NOT NULL);
            CREATE TABLE revisions(id INTEGER PRIMARY KEY,document_id TEXT NOT NULL,created_at TEXT NOT NULL,reason TEXT NOT NULL,content TEXT NOT NULL);
            INSERT INTO project_meta VALUES('title','이전 작품');
            INSERT INTO objects VALUES(7,'character','철수',0),(8,'location','삭제 장소',1);
            INSERT INTO revisions VALUES(1,'script/main.txt','2026-01-01','autosave','예전 원고');").unwrap();
        drop(db);
        let p = Project::open(&root, false).unwrap();
        assert_eq!(p.title, "이전 작품");
        assert_eq!(p.buffer.text, "철수가 왔다.");
        assert_eq!(p.engine.lookup("철수"), Some("LEGACY-7"));
        assert!(p.engine.lookup("삭제 장소").is_none());
        assert!(matches!(&legacy_history(&p.layout.database, 60).unwrap()[0],
            HistoryItem::Snapshot { content, .. } if content == "예전 원고"));
        drop(p);
        let p = Project::open(&root, false).unwrap();
        assert_eq!(p.engine.count(), 1);
        let db = rusqlite::Connection::open(&p.layout.database).unwrap();
        let n: i64 = db.query_row("SELECT COUNT(*) FROM objects", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
        drop(db);
        drop(p);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn restores_deleted_unicode_and_preserves_pre_restore_snapshot() {
        let root = std::env::temp_dir().join(format!("repo-restore-test-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&root).unwrap();
        let mut p = Project::open(&root, true).unwrap();
        p.edit("가😀나다").unwrap();
        p.edit("가😀다").unwrap();
        assert_eq!(p.restore_deleted(2, "나").unwrap(), 3);
        assert_eq!(p.buffer.text, "가😀나다");
        p.undo().unwrap();
        assert_eq!(p.buffer.text, "가😀다");
        p.restore_snapshot("이전 원고").unwrap();
        assert_eq!(p.buffer.text, "이전 원고");
        assert!(p.journal.history(60).unwrap().iter().any(|i| matches!(i,
            HistoryItem::Snapshot { reason, content, .. } if reason == "before-desktop-restore" && content == "가😀다")));
        p.undo().unwrap();
        assert_eq!(p.buffer.text, "가😀다");
        drop(p);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn external_change_cannot_be_overwritten() {
        let root = std::env::temp_dir().join(format!("repo-desktop-test-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&root).unwrap();
        let mut p = Project::open(&root, true).unwrap();
        p.edit("[[김철수]]가 왔다.").unwrap();
        p.save().unwrap();
        p.edit("김철수가 갔다.").unwrap();
        fs::write(&p.layout.main_txt, "외부 편집").unwrap();
        assert!(p.save().is_err());
        assert_eq!(fs::read_to_string(&p.layout.main_txt).unwrap(), "외부 편집");
        drop(p);
        fs::remove_dir_all(root).unwrap();
    }
}

