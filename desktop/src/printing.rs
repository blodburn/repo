//! Printable A4 layout for both document modes. No printer is selected or
//! contacted until the user opens the saved PDF in their chosen viewer.
use crate::{document::{self,Kind},export_pdf::{self,PrintRow}};
use repo_core::syntax::{parse_line,ElementKind};
use std::{fs,io::Write,path::{Path,PathBuf}};

#[derive(Clone,Copy,Debug)]
pub struct Options { pub numbered:bool, pub color:bool }
impl Default for Options { fn default()->Self {Self{numbered:true,color:true}} }

pub struct Plan { pub pages:Vec<Vec<PrintRow>>, pub numbered:bool, pub settings:document::PageSettings }

impl Plan {
    /// One-based inclusive range. Selected PDF pages are numbered anew.
    pub fn range(&self,first:usize,last:usize)->Result<Self,String>{
        if first==0 || first>last || last>self.pages.len(){
            return Err(format!("인쇄 범위는 1~{} 페이지입니다.",self.pages.len()));
        }
        Ok(Self{pages:self.pages[first-1..last].to_vec(),numbered:self.numbered,settings:self.settings})
    }
}

fn clean_inline(mut s:&str)->String {
    let mut out=String::new();
    while !s.is_empty() {
        if let Some(rest)=s.strip_prefix('\\') {
            if let Some(ch)=rest.chars().next() {
                if ch.is_ascii_punctuation() {out.push(ch);s=&rest[ch.len_utf8()..];continue;}
            }
        }
        let mut consumed=false;
        for mark in ["**","__","~~","\x60","*","_"] {
            if let Some(rest)=s.strip_prefix(mark) {
                if let Some(i)=rest.find(mark).filter(|i|*i>0) {
                    out.push_str(&rest[..i]);s=&rest[i+mark.len()..];consumed=true;break;
                }
            }
        }
        if consumed {continue;}
        if let Some(rest)=s.strip_prefix('[') {
            if let Some((label,tail))=rest.split_once("](") {
                if let Some((_,after))=tail.split_once(')') {out.push_str(label);s=after;continue;}
            }
        }
        let ch=s.chars().next().unwrap();out.push(ch);s=&s[ch.len_utf8()..];
    }
    out
}

struct Builder { pages:Vec<Vec<PrintRow>>, y:f32, options:Options, settings:document::PageSettings }
impl Builder {
    fn new(options:Options,settings:document::PageSettings)->Self {Self{pages:vec![Vec::new()],y:settings.y(),options,settings}}
    fn space(&mut self,h:f32) {self.y+=h;}
    fn row(&mut self,text:&str,size:f32,indent:f32,color:[f32;3],code:bool) {
        use unicode_segmentation::UnicodeSegmentation;
        let x=self.settings.x()+indent;
        let available=document::PAGE_WIDTH-x-self.settings.right_pt();
        // CID font uses a conservative full-em advance. This deliberately
        // wraps earlier than a proportionally measured font, never later.
        let limit=(available/size).floor().max(1.0) as usize;
        let clean=text.replace('\t',"    ");
        let mut chunks=Vec::new();
        let mut current=String::new();
        let mut used=0;
        for g in clean.graphemes(true) {
            if g.chars().all(char::is_control) {continue;}
            let n=g.chars().count();
            if used>0 && used+n>limit {chunks.push(std::mem::take(&mut current));used=0;}
            current.push_str(g);used+=n;
        }
        if !current.is_empty() || chunks.is_empty() {chunks.push(current);}
        let h=size+6.0;
        for chunk in chunks {
            if self.y+h>document::PAGE_HEIGHT-self.settings.bottom_pt() {
                self.pages.push(Vec::new());self.y=self.settings.y();
            }
            self.y+=size;
            self.pages.last_mut().unwrap().push(PrintRow{text:chunk,size,x,y:self.y,
                color:if self.options.color{color}else{[0.0;3]},code});
            self.y+=h-size;
        }
    }
    fn finish(self)->Plan {Plan{pages:self.pages,numbered:self.options.numbered,settings:self.settings}}
}

pub fn plan(text:&str,markdown:bool,title:&str,options:Options)->Plan {
    plan_with(text,markdown,title,options,document::PageSettings::default())
}
pub fn plan_with(text:&str,markdown:bool,title:&str,options:Options,settings:document::PageSettings)->Plan {
    let mut b=Builder::new(options,settings);
    let black=[0.08,0.09,0.12];
    let blue=[0.13,0.28,0.56];
    let muted=[0.30,0.33,0.38];
    if !markdown && !title.is_empty() {b.row(title,19.0,0.0,black,false);b.space(8.0);}
    if markdown {
        for block in document::blocks(text) {
            let raw=text[block.range].trim_end_matches(['\r','\n']);
            let raw=raw.strip_prefix('\u{feff}').unwrap_or(raw);
            match block.kind {
                Kind::Blank=>b.space(8.0),
                Kind::Heading(n)=>{b.space(5.0);b.row(&clean_inline(raw.trim_start().trim_start_matches('#').trim()),(21.0-n as f32*1.7).max(12.0),0.0,black,false);b.space(4.0);}
                Kind::Fence(lang)=>{
                    // Closing fence need not occupy another printed row.
                    let t=raw.trim();
                    if t.trim_matches(|c|c=='\x60'||c=='~').trim().is_empty(){continue;}
                    b.row(&format!("Code: {lang}"),10.0,8.0,muted,true);
                }
                Kind::Code(_)=>b.row(raw,11.0,8.0,black,true),
                Kind::List=>{
                    let t=raw.trim_start();
                    let list=if ["- ","* ","+ "].iter().any(|m|t.starts_with(m)){format!("- {}",clean_inline(&t[2..]))}else{clean_inline(t)};
                    b.row(&list,12.0,10.0,black,false);
                }
                Kind::Quote=>b.row(&clean_inline(raw.trim_start().trim_start_matches('>').trim_start()),12.0,18.0,muted,false),
                Kind::Table=>{
                    let cells:Vec<_>=raw.trim().trim_matches('|').split('|').map(str::trim).collect();
                    if !cells.iter().all(|s|s.chars().all(|c|c=='-'||c==':'||c.is_whitespace())) {
                        b.row(&cells.iter().map(|s|clean_inline(s)).collect::<Vec<_>>().join(" | "),11.0,0.0,black,false);
                    }
                }
                Kind::Rule=>b.space(12.0),
                Kind::Paragraph=>b.row(&clean_inline(raw),12.0,0.0,black,false),
            }
        }
    }else {
        for raw in text.lines() {
            let p=parse_line(raw);
            match p.kind {
                ElementKind::Note=>{},
                ElementKind::Empty=>b.space(8.0),
                ElementKind::Scene=>{b.space(5.0);b.row(&p.content,15.0,0.0,black,false);},
                ElementKind::Dialogue=>b.row(&p.content,12.0,18.0,blue,false),
                ElementKind::Narration=>b.row(&p.content,12.0,9.0,muted,false),
                _=>b.row(&p.content,12.0,0.0,black,false),
            }
        }
    }
    b.finish()
}

pub fn save_pdf(plan:&Plan,path:&Path)->Result<(),String> {
    if !path.extension().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("pdf")) {return Err("PDF 확장자를 사용하세요.".into());}
    let bytes=export_pdf::generate_print_pdf_with(&plan.pages,plan.numbered,plan.settings.right_pt(),plan.settings.bottom_pt()/2.0);
    let mut file=fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e|format!("새 PDF 파일 생성 실패: {e}"))?;
    if let Err(e)=file.write_all(&bytes).and_then(|_|file.sync_all()) {
        drop(file);let _=fs::remove_file(path);return Err(e.to_string());
    }
    Ok(())
}

pub fn pdf_path(path:PathBuf)->PathBuf {
    if path.extension().is_none(){path.with_extension("pdf")}else{path}
}

#[cfg(target_os="macos")]
pub fn open_pdf(path:&Path)->Result<(),String> {
    std::process::Command::new("open").arg(path).spawn().map(|_|()).map_err(|e|e.to_string())
}
#[cfg(all(unix,not(target_os="macos")))]
pub fn open_pdf(path:&Path)->Result<(),String> {
    std::process::Command::new("xdg-open").arg(path).spawn().map(|_|()).map_err(|e|e.to_string())
}
#[cfg(windows)]
pub fn open_pdf(path:&Path)->Result<(),String> { shell_pdf(path,"open") }

#[cfg(windows)]
fn shell_pdf(path:&Path,operation:&str)->Result<(),String> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name="Shell32")]
    extern "system" {fn ShellExecuteW(hwnd:isize,verb:*const u16,file:*const u16,params:*const u16,dir:*const u16,show:i32)->isize;}
    let verb:Vec<u16>=operation.encode_utf16().chain(Some(0)).collect();
    let file:Vec<u16>=path.as_os_str().encode_wide().chain(Some(0)).collect();
    let result=unsafe{ShellExecuteW(0,verb.as_ptr(),file.as_ptr(),std::ptr::null(),std::ptr::null(),1)};
    if result>32 {Ok(())}else{Err(format!("Windows PDF 처리 요청 실패 ({operation}): {result}"))}
}

// User explicitly selects this action. Never print automatically on save.
// Windows delegates to the installed PDF application's print association.
#[cfg(windows)]
pub fn submit_print(path:&Path)->Result<String,String>{
    let path=fs::canonicalize(path).map_err(|e|e.to_string())?;
    shell_pdf(&path,"print")?;
    Ok("Windows PDF 인쇄 요청 전달 · 실제 출력 결과는 인쇄 대기열에서 확인하세요.".into())
}

#[cfg(unix)]
pub fn submit_print(path:&Path)->Result<String,String>{
    let path=fs::canonicalize(path).map_err(|e|e.to_string())?;
    let output=std::process::Command::new("lp").arg(&path).output()
        .map_err(|e|format!("시스템 인쇄 명령 실행 실패: {e}"))?;
    if !output.status.success(){
        return Err(format!("인쇄 요청 실패: {}",String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(format!("기본 프린터 대기열 접수: {}",String::from_utf8_lossy(&output.stdout).trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markdown_code_and_notes_are_mode_specific() {
        let text="# 제목\n**본문**\n\x60\x60\x60rust\n// keep_me\n# not heading\n\x60\x60\x60\n";
        let md=plan(text,true,"",Options::default());
        let rows:Vec<_>=md.pages.iter().flatten().collect();
        assert!(rows.iter().any(|r|r.text=="본문"));
        assert!(rows.iter().any(|r|r.code && r.text=="// keep_me"));
        assert!(rows.iter().any(|r|r.code && r.text=="# not heading"));
        let sc=plan("# 제목\n// private\n@@ 대사 @@\n",false,"작품",Options::default());
        assert!(!sc.pages.iter().flatten().any(|r|r.text.contains("private")));
        assert!(sc.pages.iter().flatten().any(|r|r.text=="대사"));
    }
    #[test]
    fn print_respects_configured_margins(){
        let settings=document::PageSettings{top:35.0,bottom:30.0,left:40.0,right:25.0};
        let p=plan_with(&"한글 문서\n".repeat(150),true,"",Options::default(),settings);
        assert_eq!(p.settings,settings);
        for row in p.pages.iter().flatten(){
            assert!(row.x>=settings.x() && row.y>=settings.y());
            assert!(row.x+row.size*row.text.chars().count() as f32<=document::PAGE_WIDTH-settings.right_pt()+0.01);
            assert!(row.y<=document::PAGE_HEIGHT-settings.bottom_pt());
        }
        assert!(p.pages.len()>1);
    }
    #[test]
    fn selected_range_is_valid_and_does_not_change_original(){
        let p=plan(&"한글 원고\n".repeat(150),true,"",Options::default());
        assert!(p.pages.len()>2);
        let selected=p.range(2,3).unwrap();
        assert_eq!(selected.pages.len(),2);
        assert_eq!(selected.pages[0][0].text,p.pages[1][0].text);
        assert!(p.range(0,1).is_err());
        assert!(p.range(3,2).is_err());
        assert!(p.range(1,p.pages.len()+1).is_err());
        let pdf=export_pdf::generate_print_pdf(&selected.pages,selected.numbered);
        assert!(String::from_utf8_lossy(&pdf).contains("/Count 2"));
    }
    #[test]
    fn long_rows_fit_and_pages_are_numbered() {
        let text=format!("# 제목\n{}\n{}", "한😀".repeat(5000),"본문\n".repeat(100));
        let p=plan(&text,true,"",Options::default());
        assert!(p.pages.len()>3);
        for row in p.pages.iter().flatten() {
            assert!(row.y<=document::PAGE_HEIGHT-document::MARGIN);
            assert!(row.x+row.size*row.text.chars().count() as f32<=document::PAGE_WIDTH-document::MARGIN+0.01);
        }
        let pdf=export_pdf::generate_print_pdf(&p.pages,p.numbered);
        assert!(String::from_utf8_lossy(&pdf).contains(&format!("/Count {}",p.pages.len())));
    }
}
