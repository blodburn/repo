//! Shared paper layout and standalone Markdown documents. Page ranges never
//! alter source bytes. Markdown rendering is a conservative editable subset.
use eframe::egui::{self, Color32, RichText, TextEdit};
use std::{fs, io::Write, ops::Range, path::{Path, PathBuf}};
use unicode_segmentation::UnicodeSegmentation;

pub const PAGE_WIDTH: f32 = 595.28;
pub const PAGE_HEIGHT: f32 = 841.89;
pub const MARGIN: f32 = 48.0;
pub const ROWS: usize = 38;
const COLS: usize = 64;

#[derive(Clone,Copy,Debug,PartialEq)]
pub struct PageSettings {pub top:f32,pub bottom:f32,pub left:f32,pub right:f32}
impl Default for PageSettings {
    fn default()->Self{Self::NORMAL}
}
impl PageSettings {
    pub const NARROW:Self=Self{top:12.7,bottom:12.7,left:12.7,right:12.7};
    pub const NORMAL:Self=Self{top:25.4,bottom:25.4,left:25.4,right:25.4};
    pub const MODERATE:Self=Self{top:25.4,bottom:25.4,left:19.05,right:19.05};
    pub const WIDE:Self=Self{top:25.4,bottom:25.4,left:50.8,right:50.8};
    pub const COMPACT:Self=Self{top:20.0,bottom:20.0,left:20.0,right:20.0};
    pub const PRESETS:[(&'static str,Self);5]=[
        ("보통",Self::NORMAL),("좁게",Self::NARROW),("적당히",Self::MODERATE),("넓게",Self::WIDE),("기존 기본",Self::COMPACT)
    ];
    pub fn preset_name(self)->&'static str{
        Self::PRESETS.iter().find(|(_,p)|*p==self).map(|(name,_)|*name).unwrap_or("사용자 지정")
    }
    fn pt(mm:f32)->f32{mm*72.0/25.4}
    pub fn x(self)->f32{Self::pt(self.left)}
    pub fn y(self)->f32{Self::pt(self.top)}
    pub fn right_pt(self)->f32{Self::pt(self.right)}
    pub fn bottom_pt(self)->f32{Self::pt(self.bottom)}
    pub fn width(self)->f32{PAGE_WIDTH-self.x()-self.right_pt()}
    pub fn height(self)->f32{PAGE_HEIGHT-self.y()-self.bottom_pt()}
    pub fn controls(&mut self,ui:&mut egui::Ui)->bool{
        let before=*self;
        ui.menu_button(format!("여백: {}",self.preset_name()),|ui|{
            for (name,preset) in Self::PRESETS {
                let selected=*self==preset;
                let clicked=ui.horizontal(|ui|{
                    let (rect,response)=ui.allocate_exact_size(egui::vec2(34.0,48.0),egui::Sense::click());
                    let painter=ui.painter();
                    painter.rect_filled(rect,0.0,Color32::WHITE);
                    painter.rect_stroke(rect,0.0,egui::Stroke::new(1.0_f32,Color32::GRAY),egui::StrokeKind::Inside);
                    let body=egui::Rect::from_min_max(
                        rect.min+egui::vec2(rect.width()*preset.left/210.0,rect.height()*preset.top/297.0),
                        rect.max-egui::vec2(rect.width()*preset.right/210.0,rect.height()*preset.bottom/297.0));
                    painter.rect_filled(body,0.0,Color32::from_rgb(220,230,242));
                    let mut y=body.top()+3.0;
                    while y<body.bottom()-2.0{
                        painter.line_segment([egui::pos2(body.left()+1.0,y),egui::pos2(body.right()-1.0,y)],egui::Stroke::new(0.6_f32,Color32::GRAY));
                        y+=4.0;
                    }
                    let label=ui.vertical(|ui|{
                        let clicked=ui.selectable_label(selected,name).on_hover_text("이 여백을 모든 페이지에 적용").clicked();
                        ui.small(format!("위·아래 {} / 좌·우 {} mm",preset.top,preset.left));
                        clicked
                    });
                    response.clicked()||label.inner
                }).inner;
                if clicked{*self=preset;ui.close_menu();}
            }
            ui.separator();
            ui.label("사용자 지정 여백");
            for (label,value) in [("위",&mut self.top),("아래",&mut self.bottom),("왼쪽",&mut self.left),("오른쪽",&mut self.right)]{
                ui.horizontal(|ui|{ui.label(label);ui.add(egui::DragValue::new(value).range(5.0..=60.0).speed(0.5).suffix(" mm"));});
            }
            if ui.button("보통 여백 복원").clicked(){*self=Self::default();}
        });
        *self!=before
    }
}


fn width(s: &str) -> usize {
    s.chars().map(|c| if c == '\t' { 4 } else if c.is_ascii() { 1 } else { 2 }).sum()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind { Blank, Heading(usize), Paragraph, List, Quote, Rule, Table, Fence(String), Code(String) }

#[derive(Clone, Debug)]
pub struct Block { pub range: Range<usize>, pub kind: Kind }

fn fence(line: &str) -> Option<(char, usize, &str)> {
    let s = line.trim_start_matches(' ');
    if line.len() - s.len() > 3 { return None; }
    let ch = s.chars().next()?;
    if ch != '\x60' && ch != '~' { return None; }
    let n = s.chars().take_while(|c| *c == ch).count();
    if n < 3 { return None; }
    let info = s[n..].trim();
    if ch == '\x60' && info.contains('\x60') { return None; }
    Some((ch,n,info))
}

fn line_kind(s: &str) -> Kind {
    let t = s.trim();
    if t.is_empty() { return Kind::Blank; }
    let n = t.bytes().take_while(|c| *c == b'#').count();
    if (1..=6).contains(&n) && t[n..].starts_with(' ') { return Kind::Heading(n); }
    if t.starts_with("> ") { return Kind::Quote; }
    if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") ||
        t.split_once(". ").is_some_and(|(a,_)| !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit())) {
        return Kind::List;
    }
    if ["---","***","___"].contains(&t) { return Kind::Rule; }
    if t.starts_with('|') && t.ends_with('|') { return Kind::Table; }
    Kind::Paragraph
}

pub fn blocks(text: &str) -> Vec<Block> {
    let mut pos = 0;
    let mut open: Option<(char,usize,String)> = None;
    let mut out = Vec::new();
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r','\n']);
        let line = if pos==0 { line.strip_prefix('\u{feff}').unwrap_or(line) } else { line };
        let kind = if let Some((ch,n,lang)) = &open {
            if fence(line).is_some_and(|(c,k,info)| c == *ch && k >= *n && info.is_empty()) {
                let lang = lang.clone();
                open = None;
                Kind::Fence(lang)
            } else { Kind::Code(lang.clone()) }
        } else if let Some((ch,n,info)) = fence(line) {
            let lang = info.split_whitespace().next().unwrap_or("text").to_owned();
            open = Some((ch,n,lang.clone()));
            Kind::Fence(lang)
        } else if line.starts_with("    ") || line.starts_with('\t') {
            Kind::Code("text".into())
        } else { line_kind(line) };
        out.push(Block { range: pos..pos+raw.len(), kind });
        pos += raw.len();
    }
    if out.is_empty() { out.push(Block { range: 0..0, kind: Kind::Blank }); }
    out
}

pub fn pages(text: &str, markdown: bool) -> Vec<Range<usize>> {
    let lines = if markdown { blocks(text) } else {
        let mut start = 0;
        text.split_inclusive('\n').map(|s| {
            let r = start..start+s.len(); start += s.len();
            Block { range: r, kind: Kind::Paragraph }
        }).collect()
    };
    let mut result = Vec::new();
    let mut page_start = 0;
    let mut used = 0;
    for b in lines {
        let s = &text[b.range.clone()];
        let weight = if markdown && matches!(b.kind, Kind::Heading(_) | Kind::Code(_) | Kind::Fence(_)) { 2 } else { 1 };
        // Split only exceptionally long physical lines at grapheme boundaries.
        let mut col = 0;
        let mut rows = 1;
        if used + weight > ROWS && b.range.start > page_start {
            result.push(page_start..b.range.start); page_start = b.range.start; used = 0;
        }
        for (i,g) in s.grapheme_indices(true) {
            if g.contains('\n') || g == "\r" { continue; }
            let w = width(g);
            if col > 0 && col + w > COLS {
                rows += 1; col = 0;
                if used + rows * weight > ROWS && b.range.start+i > page_start {
                    result.push(page_start..b.range.start+i);
                    page_start = b.range.start+i; used = 0; rows = 1;
                }
            }
            col += w;
        }
        used += rows * weight;
    }
    if page_start < text.len() || result.is_empty() { result.push(page_start..text.len()); }
    result
}

// Layout each source line using egui's actual font metrics. The returned
// byte ranges remain a lossless partition of the document, including CRLF.
// Reserve space for footer and editor controls.
pub fn measured_pages(ui:&egui::Ui,text:&str,markdown:bool)->Vec<Range<usize>> {
    measured_pages_with(ui,text,markdown,PageSettings::default())
}
pub fn measured_pages_with(ui:&egui::Ui,text:&str,markdown:bool,settings:PageSettings)->Vec<Range<usize>> {
    let parsed=if markdown {blocks(text)}else{
        let mut offset=0;
        text.split_inclusive('\n').map(|line|{
            let range=offset..offset+line.len();offset+=line.len();
            Block{range,kind:Kind::Paragraph}
        }).collect()
    };
    let capacity=settings.height()-32.0;
    let mut result=Vec::new();
    let mut start=0;
    let mut used=0.0;
    for b in parsed {
        let raw=&text[b.range.clone()];
        let line=raw.trim_end_matches(['\r','\n']);
        let font=match b.kind {
            Kind::Heading(n)=>egui::FontId::proportional((27.0-n as f32*2.5).max(14.0)),
            Kind::Code(_)|Kind::Fence(_)=>egui::FontId::monospace(14.0),
            _ if markdown=>egui::FontId::proportional(15.0),
            _=>egui::TextStyle::Body.resolve(ui.style()),
        };
        let width=settings.width()-12.0;
        let spacing=ui.spacing().item_spacing.y+if matches!(b.kind,Kind::Code(_)){8.0}else{0.0};
        let measure=|s:&str| ui.fonts(|fonts|{
            let job=egui::text::LayoutJob::simple(if s.is_empty(){" ".to_owned()}else{s.to_owned()},
                font.clone(),ui.visuals().text_color(),width);
            fonts.layout_job(job).size().y+spacing
        });
        let height=measure(line);
        if height<=capacity {
            if used+height>capacity && b.range.start>start {
                result.push(start..b.range.start);start=b.range.start;used=0.0;
            }
            used+=height;
        }else{
            // An exceptionally long line must still fit a page. Split only
            // on grapheme boundaries, using binary search for the largest
            // prefix that fits the remaining vertical space.
            if used>0.0 && b.range.start>start {
                result.push(start..b.range.start);start=b.range.start;used=0.0;
            }
            let mut ends:Vec<usize>=line.grapheme_indices(true).map(|(i,_)|i).collect();
            ends.push(line.len());
            let mut at=0;
            while at+1<ends.len(){
                let mut lo=at+1;let mut hi=ends.len()-1;let mut best=at+1;
                while lo<=hi{
                    let mid=lo+(hi-lo)/2;
                    if measure(&line[ends[at]..ends[mid]])<=capacity{best=mid;lo=mid+1;}
                    else{hi=mid-1;}
                }
                used=measure(&line[ends[at]..ends[best]]);
                at=best;
                if at+1<ends.len(){
                    let boundary=b.range.start+ends[at];
                    result.push(start..boundary);start=boundary;used=0.0;
                }
            }
        }
    }
    if start<text.len()||result.is_empty(){result.push(start..text.len());}
    result
}

pub fn paper(ui:&mut egui::Ui,number:usize,total:usize,draw:impl FnOnce(&mut egui::Ui)){
    paper_with(ui,number,total,PageSettings::default(),draw);
}

pub fn paper_with(ui:&mut egui::Ui,number:usize,total:usize,settings:PageSettings,draw:impl FnOnce(&mut egui::Ui)){
    // The paper allocation does not depend on child content. Clip the body
    // to the configured rectangle, never allow it to resize the sheet.
    let avail=ui.available_width();
    let left=if avail.is_finite(){((avail-PAGE_WIDTH)/2.0).max(0.0)}else{0.0};
    ui.horizontal(|ui|{
        ui.add_space(left);
        let (sheet,_)=ui.allocate_exact_size(egui::vec2(PAGE_WIDTH,PAGE_HEIGHT),egui::Sense::hover());
        let color=if ui.visuals().dark_mode{Color32::from_gray(29)}else{Color32::WHITE};
        ui.painter().rect_filled(sheet,0.0,color);
        ui.painter().rect_stroke(sheet,0.0,egui::Stroke::new(1.0_f32,ui.visuals().widgets.noninteractive.bg_stroke.color),egui::StrokeKind::Inside);
        let body=egui::Rect::from_min_size(sheet.min+egui::vec2(settings.x(),settings.y()),egui::vec2(settings.width(),settings.height()));
        // Show light margin corner guides on screen only.
        for (x,y,sx,sy) in [(body.left(),body.top(),-1.0,-1.0),(body.right(),body.top(),1.0,-1.0),(body.left(),body.bottom(),-1.0,1.0),(body.right(),body.bottom(),1.0,1.0)]{
            let at=egui::pos2(x,y);
            let stroke=egui::Stroke::new(0.7_f32,ui.visuals().widgets.noninteractive.bg_stroke.color);
            ui.painter().line_segment([at,at+egui::vec2(sx*8.0,0.0)],stroke);
            ui.painter().line_segment([at,at+egui::vec2(0.0,sy*8.0)],stroke);
        }
        let mut child=ui.new_child(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)));
        child.set_clip_rect(body.intersect(ui.clip_rect()));
        child.set_width(body.width());
        draw(&mut child);
        ui.painter().text(egui::pos2(sheet.center().x,sheet.bottom()-settings.bottom_pt()/2.0),egui::Align2::CENTER_CENTER,
            format!("{number} / {total}"),egui::FontId::proportional(11.0),ui.visuals().weak_text_color());
    });
    ui.add_space(18.0);
}

fn inline(ui: &egui::Ui, text: &str, size: f32, bold: bool, italic: bool) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut s = text;
    let normal = egui::TextFormat { font_id: egui::FontId::proportional(size), color: ui.visuals().text_color(), italics: italic, ..Default::default() };
    while !s.is_empty() {
        let mut matched = false;
        for (marker, kind) in [("**",0),("__",0),("\x60",1),("~~",2),("*",3),("_",3)] {
            if let Some(rest) = s.strip_prefix(marker) {
                if let Some(end) = rest.find(marker).filter(|i| *i > 0) {
                    let mut fmt = normal.clone();
                    match kind {
                        0 => { fmt.color = ui.visuals().strong_text_color(); fmt.font_id.size += 0.5; },
                        1 => { fmt.font_id = egui::FontId::monospace(size); fmt.background = ui.visuals().faint_bg_color; },
                        2 => { fmt.strikethrough = egui::Stroke::new(1.0_f32, fmt.color); },
                        _ => fmt.italics = true,
                    }
                    job.append(&rest[..end],0.0,fmt);
                    s = &rest[end+marker.len()..]; matched = true; break;
                }
            }
        }
        if matched { continue; }
        if let Some(rest) = s.strip_prefix('[') {
            if let Some((label, after)) = rest.split_once("](") {
                if let Some((_, tail)) = after.split_once(')') {
                    let mut fmt = normal.clone();
                    fmt.color = ui.visuals().hyperlink_color;
                    fmt.underline = egui::Stroke::new(1.0_f32,fmt.color);
                    job.append(label,0.0,fmt); s = tail; continue;
                }
            }
        }
        let mut fmt = normal.clone();
        if bold { fmt.color = ui.visuals().strong_text_color(); }
        let n = s.chars().next().unwrap().len_utf8();
        job.append(&s[..n],0.0,fmt);
        s = &s[n..];
    }
    job
}

// Lightweight display-only token coloring, not a compiler.
pub(crate) fn code_layout(ui: &egui::Ui, line: &str, lang: &str) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let dark = ui.visuals().dark_mode;
    let plain = ui.visuals().text_color();
    let kw = if dark { Color32::from_rgb(165,170,255) } else { Color32::from_rgb(75,55,175) };
    let string = if dark { Color32::from_rgb(155,215,145) } else { Color32::from_rgb(30,110,45) };
    let comment = if dark { Color32::from_gray(150) } else { Color32::from_gray(100) };
    let number = if dark { Color32::from_rgb(240,180,100) } else { Color32::from_rgb(150,80,10) };
    let mut rest = line;
    let language = lang.to_ascii_lowercase();
    let hash_comment = ["python","py","bash","sh","shell","yaml","yml","ruby","rb","r","toml"].contains(&language.as_str());
    while !rest.is_empty() {
        let ch = rest.chars().next().unwrap();
        let (n,color) = if (hash_comment && ch=='#') || rest.starts_with("//") {
            (rest.len(),comment)
        } else if ch=='"' || ch=='\'' {
            let mut len=ch.len_utf8(); let mut escape=false;
            for c in rest[ch.len_utf8()..].chars() {
                len+=c.len_utf8();
                if !escape && c==ch { break; }
                if !escape && c=='\\' { escape=true; } else { escape=false; }
            }
            (len,string)
        } else if ch.is_ascii_alphabetic() || ch=='_' {
            let n=rest.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b==b'_').count();
            let word=&rest[..n];
            let reserved=["fn","let","mut","pub","struct","enum","impl","use","match","if","else","for","while","return","const","static","class","def","import","from","async","await","function","var","new","true","false","null","None","True","False","int","void","SELECT","FROM","WHERE"];
            (n,if reserved.contains(&word) {kw} else {plain})
        } else if ch.is_ascii_digit() {
            (rest.bytes().take_while(|b| b.is_ascii_digit() || *b==b'.').count(),number)
        } else { (ch.len_utf8(),plain) };
        job.append(&rest[..n],0.0,egui::TextFormat { font_id:egui::FontId::monospace(14.0),color,..Default::default() });
        rest=&rest[n..];
    }
    job
}

pub fn render_block(ui: &mut egui::Ui, raw: &str, kind: &Kind) -> bool {
    let line = raw.trim_end_matches(['\r','\n']);
    let line = line.strip_prefix('\u{feff}').unwrap_or(line);
    let sense = egui::Sense::click();
    match kind {
        Kind::Blank => ui.add(egui::Label::new(" ").sense(sense)).clicked(),
        Kind::Fence(lang) => ui.add(egui::Label::new(RichText::new(format!("Code · {lang}")).monospace().weak()).sense(sense)).clicked(),
        Kind::Code(lang) => egui::Frame::new().fill(ui.visuals().faint_bg_color).inner_margin(4).show(ui, |ui| {
            ui.add(egui::Label::new(code_layout(ui,line,lang)).sense(sense)).clicked()
        }).inner,
        Kind::Heading(n) => {
            let t = line.trim_start().trim_start_matches('#').trim();
            ui.add(egui::Label::new(inline(ui,t,(27.0 - *n as f32*2.5).max(14.0),true,false)).sense(sense)).clicked()
        }
        Kind::Rule => ui.add(egui::Label::new("────────────────────────").sense(sense)).clicked(),
        Kind::Table => {
            let cells: Vec<&str> = line.trim().trim_matches('|').split('|').map(str::trim).collect();
            let divider = cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| ch=='-' || ch==':' || ch.is_whitespace()));
            if divider { ui.add(egui::Label::new("────────────────────────").sense(sense)).clicked() }
            else {
                let w = (ui.available_width()/cells.len().max(1) as f32 - 8.0).max(40.0);
                ui.horizontal(|ui| {
                    let mut clicked=false;
                    for cell in cells {
                        clicked |= ui.add_sized([w,20.0],egui::Label::new(inline(ui,cell,14.0,false,false)).sense(sense)).clicked();
                        ui.separator();
                    }
                    clicked
                }).inner
            }
        },
        Kind::Quote => ui.add(egui::Label::new(inline(ui,&format!("│ {}",line.trim_start().trim_start_matches('>').trim_start()),15.0,false,true)).sense(sense)).clicked(),
        Kind::List => {
            let t = line.trim_start();
            let t = if ["- ","* ","+ "].iter().any(|m| t.starts_with(m)) { format!("• {}",&t[2..]) } else { t.to_owned() };
            ui.add(egui::Label::new(inline(ui,&t,15.0,false,false)).sense(sense)).clicked()
        }
        Kind::Paragraph => ui.add(egui::Label::new(inline(ui,line,15.0,false,false)).sense(sense)).clicked(),
    }
}

// A file ending inside a fenced block cannot be joined without swallowing B
// as code. The user must close the block explicitly first.
fn has_open_fence(text:&str)->bool {
    let mut open:Option<(char,usize)>=None;
    for line in text.lines(){
        if let Some((ch,n,info))=fence(line.strip_prefix('\u{feff}').unwrap_or(line)){
            match open {
                Some((a,b)) if a==ch && n>=b && info.is_empty()=>open=None,
                None=>open=Some((ch,n)),
                _=>{},
            }
        }
    }
    open.is_some()
}

fn format_line(draft:&mut String, kind:&str) {
    let body=draft.trim_end_matches(['\r','\n']);
    let tail=&draft[body.len()..];
    let trimmed=body.trim_start();
    let text=match kind {
        "H1" | "H2" | "H3" => {
            let plain=trimmed.trim_start_matches('#').trim_start();
            format!("{} {plain}","#".repeat(kind[1..].parse::<usize>().unwrap_or(1)))
        },
        "B" =>format!("**{body}**"),
        "I" =>format!("*{body}*"),
        "Code" =>format!("\x60{body}\x60"),
        "List" =>format!("- {body}"),
        "Quote" =>format!("> {body}"),
        _=>body.to_owned(),
    };
    *draft=format!("{text}{tail}");
}

pub fn append_text(a: &str, b: &str) -> String {
    if a.is_empty() { return b.to_owned(); }
    if b.is_empty() { return a.to_owned(); }
    let mut out = a.to_owned();
    let eol = if a.contains("\r\n") { "\r\n" } else { "\n" };
    if !out.ends_with('\n') { out.push_str(eol); }
    if !out.ends_with("\n\n") && !out.ends_with("\n\r\n") { out.push_str(eol); }
    out.push_str(b.strip_prefix('\u{feff}').unwrap_or(b));
    out
}

pub struct Markdown {
    pub path: PathBuf,
    pub text: String,
    disk: String,
    undo: Vec<String>,
    redo: Vec<String>,
    pub source: bool,
    pub editing: Option<(Range<usize>,String)>,
    pub rich: crate::rich_markdown::State,
}

impl Markdown {
    pub fn open(path: &Path) -> Result<Self,String> {
        let path = fs::canonicalize(path).map_err(|e|e.to_string())?;
        if !path.is_file() || !path.extension().and_then(|s|s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("md") || s.eq_ignore_ascii_case("markdown")) {
            return Err("MD 파일을 선택하세요.".into());
        }
        let text = fs::read_to_string(&path).map_err(|e|e.to_string())?;
        Ok(Self { path, disk:text.clone(), text, undo:Vec::new(), redo:Vec::new(), source:false, editing:None, rich:Default::default() })
    }
    pub fn dirty(&self) -> bool { self.text != self.disk || self.editing.as_ref().is_some_and(|(r,s)| &self.text[r.clone()] != s.as_str()) }
    pub fn change(&mut self, next: String) {
        if next == self.text { return; }
        self.undo.push(std::mem::replace(&mut self.text,next));
        if self.undo.len() > 100 { self.undo.remove(0); }
        self.redo.clear();
    }
    pub fn finish(&mut self) {
        if let Some((r,draft)) = self.editing.take() {
            let mut next = self.text.clone();
            next.replace_range(r,&draft);
            self.change(next);
        }
    }
    pub fn undo(&mut self, redo: bool) {
        self.finish();self.rich.invalidate();
        self.apply_history(redo);
    }
    pub fn undo_with_focus(&mut self,redo:bool,ctx:&egui::Context){
        self.finish();
        if if redo {self.redo.is_empty()} else {self.undo.is_empty()} {return;}
        self.rich.restore_history_focus(ctx);
        self.apply_history(redo);
    }
    fn apply_history(&mut self,redo:bool){
        let (from,to) = if redo { (&mut self.redo,&mut self.undo) } else { (&mut self.undo,&mut self.redo) };
        if let Some(previous) = from.pop() { to.push(std::mem::replace(&mut self.text,previous)); }
    }
    pub fn append(&mut self, path: &Path) -> Result<(),String> {
        let incoming = Self::open(path)?;
        if incoming.path == self.path { return Err("같은 MD 파일은 병합할 수 없습니다.".into()); }
        self.finish();
        if has_open_fence(&self.text) { return Err("현재 MD의 코드 블록을 닫은 후 이어 붙이세요.".into()); }
        self.rich.invalidate();
        self.change(append_text(&self.text,&incoming.text));
        Ok(())
    }
    pub fn save(&mut self) -> Result<(),String> {
        self.finish();
        if fs::read_to_string(&self.path).map_err(|e|e.to_string())? != self.disk {
            return Err("외부에서 MD 파일이 변경되었습니다. 저장을 중단합니다.".into());
        }
        atomic_write(&self.path,self.text.as_bytes()).map_err(|e|e.to_string())?;
        self.disk = self.text.clone();
        Ok(())
    }
    pub fn draw(&mut self, ui: &mut egui::Ui, settings:&mut PageSettings) {
        ui.horizontal_wrapped(|ui|{
            ui.heading(self.path.file_name().unwrap_or_default().to_string_lossy());
            settings.controls(ui);
            if ui.button(if self.source {"서식 편집"}else{"MD 소스"}).clicked(){
                self.finish();self.rich.invalidate();self.source=!self.source;
            }
        });
        if self.source{
            let mut next=self.text.clone();
            egui::ScrollArea::both().show(ui,|ui|{
                if ui.add(TextEdit::multiline(&mut next).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).desired_rows(30)).changed(){self.change(next);}
            });
            return;
        }
        let next=self.rich.draw(ui,&self.text,*settings);
        if let Some(next)=next{self.change(next);}
    }

}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(||std::io::Error::other("missing parent"))?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let temp = parent.join(format!(".repo-md-{}-{stamp}.tmp",std::process::id()));
    let result = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        f.set_permissions(fs::metadata(path)?.permissions())?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        replace(&temp,path)?;
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() { let _=fs::remove_file(&temp); }
    result
}
#[cfg(not(windows))]
fn replace(a:&Path,b:&Path)->std::io::Result<()> { fs::rename(a,b) }
#[cfg(windows)]
fn replace(a:&Path,b:&Path)->std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name="Kernel32")]
    extern "system" { fn MoveFileExW(a:*const u16,b:*const u16,flags:u32)->i32; }
    let a:Vec<u16>=a.as_os_str().encode_wide().chain(Some(0)).collect();
    let b:Vec<u16>=b.as_os_str().encode_wide().chain(Some(0)).collect();
    if unsafe{MoveFileExW(a.as_ptr(),b.as_ptr(),0x1|0x8)} == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_ranges_preserve_every_byte() {
        let s = format!("# 제목\r\n{}\n{}", "한😀".repeat(2200), "본문\n".repeat(90));
        for md in [false,true] {
            let p=pages(&s,md);
            assert!(p.len()>2);
            assert_eq!(p.iter().map(|r|&s[r.clone()]).collect::<String>(),s);
        }
    }
    #[test]
    fn standard_margin_presets_have_distinct_body_sizes(){
        assert_eq!(PageSettings::default(),PageSettings::NORMAL);
        assert_eq!(PageSettings::NARROW.preset_name(),"좁게");
        assert_eq!(PageSettings::WIDE.preset_name(),"넓게");
        assert_eq!(PageSettings::MODERATE.preset_name(),"적당히");
        assert_eq!(PageSettings::COMPACT.preset_name(),"기존 기본");
        assert!(PageSettings::NARROW.width()>PageSettings::NORMAL.width());
        assert!(PageSettings::NORMAL.width()>PageSettings::WIDE.width());
        assert!((PageSettings::NORMAL.width()- (210.0-50.8)*72.0/25.4).abs()<0.1);
        let custom=PageSettings{top:13.0,..PageSettings::NORMAL};
        assert_eq!(custom.preset_name(),"사용자 지정");
        for (_,preset) in PageSettings::PRESETS{
            assert!(preset.width()>0.0&&preset.height()>0.0);
        }
    }
    #[test]
    fn fixed_paper_uses_asymmetric_margins(){
        let ctx=egui::Context::default();
        let s=PageSettings{top:12.0,bottom:25.0,left:30.0,right:10.0};
        let _=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(900.0,2000.0))),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let before=ui.cursor().top();
                paper_with(ui,1,2,s,|body|{
                    assert!((body.max_rect().width()-s.width()).abs()<0.1);
                    assert!((body.max_rect().height()-s.height()).abs()<0.1);
                    body.allocate_space(egui::vec2(20.0,1200.0));
                });
                let first=ui.cursor().top()-before;
                let before=ui.cursor().top();
                paper_with(ui,2,2,s,|body|{body.label("short");});
                let second=ui.cursor().top()-before;
                assert!((first-second).abs()<0.1);
            });
        });
    }
    #[test]
    fn measured_pages_keep_unicode_and_crlf() {
        let ctx=egui::Context::default();
        let s=format!("# 제목\r\n{}\r\n{}", "한😀".repeat(1200),"문단\r\n".repeat(100));
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                for md in [true,false]{
                    let p=measured_pages(ui,&s,md);
                    assert!(p.len()>2);
                    assert_eq!(p.iter().map(|r|&s[r.clone()]).collect::<String>(),s);
                    assert!(p.iter().all(|r|!r.is_empty()));
                }
            });
        });
    }
    #[test]
    fn fenced_code_is_not_heading_or_list() {
        let s="# 제목\n\x60\x60\x60rust\n# not heading\n- not list\n\x60\x60\x60\n# 제목2\n";
        let b=blocks(s);
        assert_eq!(b[0].kind,Kind::Heading(1));
        assert_eq!(b[2].kind,Kind::Code("rust".into()));
        assert_eq!(b[3].kind,Kind::Code("rust".into()));
        assert_eq!(b[5].kind,Kind::Heading(1));
    }
    #[test]
    fn formatting_preserves_line_ending_and_fences_are_detected() {
        let mut line="본문\r\n".to_owned();
        format_line(&mut line,"B");
        assert_eq!(line,"**본문**\r\n");
        assert!(has_open_fence("\x60\x60\x60rust\nfn main() {}"));
        assert!(!has_open_fence("\x60\x60\x60rust\nfn main() {}\n\x60\x60\x60"));
    }
    #[test]
    fn append_preserves_original_and_code() {
        assert_eq!(append_text("# A\r\n","# B\n\x60\x60\x60rs\nlet x=1;\n\x60\x60\x60"),"# A\r\n\r\n# B\n\x60\x60\x60rs\nlet x=1;\n\x60\x60\x60");
        assert_eq!(append_text("A\n\n","B"),"A\n\nB");
    }
    #[test]
    fn markdown_roundtrip_and_external_conflict() {
        let root=std::env::temp_dir().join(format!("repo-md-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        let a=root.join("a.md"); let b=root.join("b.md");
        fs::write(&a,"# A").unwrap(); fs::write(&b,"# B").unwrap();
        let mut d=Markdown::open(&a).unwrap(); d.append(&b).unwrap();
        assert_eq!(d.text,"# A\n\n# B"); d.undo(false); assert_eq!(d.text,"# A");
        d.undo(true); d.save().unwrap(); assert_eq!(fs::read_to_string(&a).unwrap(),d.text);
        assert_eq!(fs::read_to_string(&b).unwrap(),"# B");
        d.change("new".into()); fs::write(&a,"external").unwrap();
        assert!(d.save().is_err()); assert_eq!(fs::read_to_string(&a).unwrap(),"external");
        fs::remove_dir_all(root).unwrap();
    }
}
