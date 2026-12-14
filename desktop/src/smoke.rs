//! Synthetic input through the real eframe window and manuscript TextEdit.
//! OS file pickers and native keyboard IME are intentionally not automated.

use super::{install_korean_font, Desktop, HistoryItem};
use eframe::{egui, App};
use std::{fs, path::{Path, PathBuf}, sync::{Arc, Mutex}};

const INSERT: &str = "한글 편집 검증";
const TAIL_NOTE: &str = "비밀메모";

pub fn argument() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--gui-smoke")) {
        return None;
    }
    let directory = args.next().expect("--gui-smoke requires a NEW directory");
    assert!(args.next().is_none(), "--gui-smoke takes one directory");
    Some(directory.into())
}

fn fixture(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    // Reject existing directories so this test cannot modify a real project.
    fs::create_dir(root)?;
    fs::create_dir(root.join("script"))?;
    let manuscript = (1..=90).map(|i| format!("행 {i:03} 한글 원고"))
        .collect::<Vec<_>>().join("\n");
    fs::write(root.join("script/main.txt"), format!("# 철수가 등장\n{manuscript}\n// {TAIL_NOTE}\n"))?;
    let db = rusqlite::Connection::open(root.join("project.sqlite"))?;
    db.execute_batch(
        "CREATE TABLE project_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE objects(id INTEGER PRIMARY KEY,type TEXT NOT NULL,name TEXT NOT NULL UNIQUE,deleted INTEGER NOT NULL);
         CREATE TABLE revisions(id INTEGER PRIMARY KEY,document_id TEXT NOT NULL,created_at TEXT NOT NULL,reason TEXT NOT NULL,content TEXT NOT NULL);
         INSERT INTO project_meta VALUES('title','이전 작품');
         INSERT INTO objects VALUES(7,'character','철수',0),(8,'location','삭제 장소',1);
         INSERT INTO revisions VALUES(1,'script/main.txt','2026-01-01','autosave','예전 원고');",
    )?;
    Ok(())
}

type SharedResult = Arc<Mutex<Option<Result<(), String>>>>;

struct Smoke {
    desktop: Desktop,
    root: PathBuf,
    stage: u8,
    result: SharedResult,
}

impl Smoke {
    fn verify_legacy(&mut self) -> Result<(), String> {
        self.desktop.show_history();
        let p = self.desktop.project.as_ref().ok_or("project not open")?;
        if p.title != "이전 작품" || p.engine.lookup("철수") != Some("LEGACY-7")
            || p.engine.lookup("삭제 장소").is_some() {
            return Err("legacy project title/object import did not match".into());
        }
        if !self.desktop.history.as_ref().is_some_and(|items| items.iter().any(|item|
            matches!(item, HistoryItem::Snapshot { content, .. } if content == "예전 원고"))) {
            return Err("legacy history did not reopen".into());
        }
        self.desktop.history = None;
        Ok(())
    }

    fn step(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) -> Result<bool, String> {
        use egui::{Event, ImeEvent, Key, Modifiers};
        let id = egui::Id::new("manuscript");
        let input = |event| ctx.input_mut(|i| i.events.push(event));
        match self.stage {
            0 => {
                self.desktop.open_path(&self.root, false)?;
                // Keep legacy source-mode IME and export coverage; visual mode has
                // its own GUI regression for source mapping and journal history.
                self.desktop.continuous=true;
                self.verify_legacy()?;
                self.desktop.update(ctx, frame);
            }
            1 => {
                // A real widget must have focus before sending synthetic IME events.
                ctx.memory_mut(|m| m.request_focus(id));
                ctx.input_mut(|i| i.focused = true);
                input(Event::Ime(ImeEvent::Preedit("ㅎ".into())));
                self.desktop.update(ctx, frame);
                if !ctx.memory(|m| m.has_focus(id))
                    || self.desktop.manuscript_ime.preedit != "ㅎ"
                    || self.desktop.project.as_ref().unwrap().buffer.text.starts_with("ㅎ")
                {
                    return Err("preedit not isolated from the real editor buffer".into());
                }
            }
            2 => {
                ctx.input_mut(|i| i.focused = true);
                input(Event::Ime(ImeEvent::Disabled));
                self.desktop.update(ctx, frame);
                if !self.desktop.manuscript_ime.preedit.is_empty()
                    || self.desktop.project.as_ref().unwrap().buffer.text.starts_with("ㅎ") {
                    return Err("canceled preedit changed the manuscript".into());
                }
            }
            3 => {
                ctx.input_mut(|i| i.focused = true);
                input(Event::Ime(ImeEvent::Commit(format!("{INSERT}\n"))));
                self.desktop.update(ctx, frame);
                let text = &self.desktop.project.as_ref().unwrap().buffer.text;
                if !text.starts_with(&format!("{INSERT}\n# 철수")) || text.matches(INSERT).count() != 1 {
                    return Err("committed Hangul not inserted exactly once".into());
                }
            }
            4 => {
                input(Event::Key {
                    key: Key::S, physical_key: Some(Key::S), pressed: true,
                    repeat: false, modifiers: Modifiers::COMMAND,
                });
                self.desktop.update(ctx, frame);
                let disk = fs::read_to_string(self.root.join("script/main.txt"))
                    .map_err(|e| e.to_string())?;
                if disk != self.desktop.project.as_ref().unwrap().buffer.text { return Err("save shortcut did not persist editor contents".into()); }
                for format in ["docx", "hwpx", "pdf", "txt"] {
                    self.desktop.export_path(format, &self.root.join(format!("export.{format}")))?;
                }
                self.desktop.begin_print();
                let plan=self.desktop.print_plan().ok_or("scenario print plan missing")?;
                super::printing::save_pdf(&plan,&self.root.join("scenario-print.pdf"))?;
                self.desktop.print_dialog=false;
                let guarded = self.root.join("export.txt");
                let before = fs::read(&guarded).map_err(|e| e.to_string())?;
                if self.desktop.export_path("txt", &guarded).is_ok()
                    || fs::read(&guarded).map_err(|e| e.to_string())? != before {
                    return Err("export overwrote an existing file".into());
                }
            }
            5 => {
                self.desktop.project.take(); // same as closing the project; release its writer lock
                self.desktop.open_path(&self.root, false)?;
                self.verify_legacy()?;
                let p = self.desktop.project.as_ref().unwrap();
                if !p.buffer.text.starts_with(INSERT) || p.dirty() || p.recovery {
                    return Err("saved project did not reopen cleanly".into());
                }
                self.desktop.update(ctx, frame);
            }
            6 => {
                let a=self.root.join("a.md");
                let b=self.root.join("b.md");
                fs::write(&a,"# 한글 문서\n**강조 본문**\n\n| 항목 | 수량 | 상태 |\n| --- | ---: | --- |\n| 표 검증 | 100 | 완료 |\n| <!--repo-colspan:2-->병합 확인 |  | 정상 |\n\n\x60\x60\x60rust\n// keep_me\nfn main() {}\n\x60\x60\x60\n").map_err(|e|e.to_string())?;
                fs::write(&b,"## 이어붙인 문서\n").map_err(|e|e.to_string())?;
                self.desktop.open_markdown_path(&a)?;
                self.desktop.markdown.as_mut().unwrap().append(&b)?;
                self.desktop.begin_print();
                let plan=self.desktop.print_plan().ok_or("Markdown print plan missing")?;
                super::printing::save_pdf(&plan,&self.root.join("markdown-print.pdf"))?;
                self.desktop.update(ctx,frame);
                self.desktop.print_dialog=false;
                self.desktop.markdown.as_mut().unwrap().save()?;
                return Ok(true);
            }
            _ => unreachable!(),
        }
        self.stage += 1;
        ctx.request_repaint();
        Ok(false)
    }
}

impl App for Smoke {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // eframe may call update again while the OS processes Close.
        if self.result.lock().unwrap().is_some() { return; }
        let result = match self.step(ctx, frame) {
            Ok(false) => return,
            Ok(true) => Ok(()),
            Err(error) => Err(format!("GUI smoke stage {}: {error}", self.stage)),
        };
        *self.result.lock().unwrap() = Some(result);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

pub fn run(root: &Path) -> eframe::Result<()> {
    fixture(root).expect("create isolated legacy fixture");
    let result = SharedResult::default();
    let published = result.clone();
    let root = root.to_owned();
    eframe::run_native(
        "repo GUI smoke", eframe::NativeOptions::default(),
        Box::new(|cc| {
            install_korean_font(&cc.egui_ctx);
            Ok(Box::new(Smoke { desktop: Desktop::default(), root, stage: 0, result: published }))
        }),
    )?;
    result.lock().unwrap().take().expect("window closed before smoke completed")
        .expect("native GUI smoke failed");
    println!("PASS: native window, synthetic Hangul edit, save shortcut, legacy reopen, four exports");
    Ok(())
}
