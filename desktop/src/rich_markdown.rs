//! Direct visual Markdown text and table-cell editing.
//! Unchanged source is kept byte-for-byte. Only edited spans are encoded.
use crate::document::{self,Block,Kind,PageSettings};
use eframe::egui::{self,Color32,FontId,FontFamily,TextEdit};
use std::{cell::RefCell,collections::HashMap,ops::Range,sync::Arc};
use unicode_segmentation::UnicodeSegmentation;
use egui::{Key,Event,Modifiers};
use repo_core::syntax::{parse_line,extract_explicit_objects,ElementKind};

#[derive(Clone,Debug,PartialEq,Eq,Hash)]
enum Mark{Plain,Bold,Italic,Strike,Code,Link(String),Verbatim,Object(String,String)}
#[derive(Clone,Debug,PartialEq,Eq,Hash)]
struct Run{visible:String,raw:String,mark:Mark}
fn escape(s:&str)->String{
    let mut out=String::new();
    for c in s.chars(){if matches!(c,'\\'|'*'|'_'|'~'|'\x60'|'['|']'|'|'|'<'|'>'|'#'){out.push('\\');}out.push(c);}
    out
}
fn encode(s:&str,mark:&Mark)->String{
    if s.is_empty(){return String::new();}
    let e=escape(s);
    match mark{
        Mark::Verbatim=>s.to_owned(),
        Mark::Object(before,after)=>if s.contains(['[',']','|',':','\n','\r']){s.to_owned()}else{format!("{before}{s}{after}")},
        Mark::Plain=>e,Mark::Bold=>format!("**{e}**"),Mark::Italic=>format!("*{e}*"),
        Mark::Strike=>format!("~~{e}~~"),Mark::Link(url)=>format!("[{e}]({url})"),
        Mark::Code=>{
            let n=s.split(|c|c!='\x60').map(str::len).max().unwrap_or(0)+1;
            let ticks="\x60".repeat(n);
            if s.starts_with(' ')||s.ends_with(' ')||s.starts_with('\x60')||s.ends_with('\x60'){format!("{ticks} {s} {ticks}")}else{format!("{ticks}{s}{ticks}")}
        }
    }
}
fn make(s:&str,mark:Mark)->Run{Run{visible:s.into(),raw:encode(s,&mark),mark}}
fn push_plain(out:&mut Vec<Run>,v:&str,r:&str){
    if let Some(last)=out.last_mut().filter(|x|x.mark==Mark::Plain){last.visible.push_str(v);last.raw.push_str(r);}
    else{out.push(Run{visible:v.into(),raw:r.into(),mark:Mark::Plain});}
}
fn unescape(s:&str)->String{
    let mut out=String::new();let mut it=s.chars().peekable();
    while let Some(c)=it.next(){if c=='\\'&&it.peek().is_some_and(|x|x.is_ascii_punctuation()){out.push(it.next().unwrap());}else{out.push(c);}}
    out
}
fn parse(mut s:&str)->Vec<Run>{
    let mut out=Vec::new();
    while !s.is_empty(){
        if let Some(t)=s.strip_prefix('\\'){
            if let Some(c)=t.chars().next().filter(|c|c.is_ascii_punctuation()){let n=1+c.len_utf8();push_plain(&mut out,&c.to_string(),&s[..n]);s=&s[n..];continue;}
        }
        if s.starts_with('\x60'){
            let n=s.bytes().take_while(|b|*b==b'\x60').count();let rest=&s[n..];
            if let Some(i)=rest.find(&s[..n]).filter(|i|*i>0){
                let body=&rest[..i];let body=if body.starts_with(' ')&&body.ends_with(' ')&&!body.trim().is_empty(){&body[1..body.len()-1]}else{body};
                let end=2*n+i;out.push(Run{visible:body.into(),raw:s[..end].into(),mark:Mark::Code});s=&s[end..];continue;
            }
        }
        let mut found=false;
        for (tag,mark) in [("**",Mark::Bold),("__",Mark::Bold),("~~",Mark::Strike),("*",Mark::Italic),("_",Mark::Italic)]{
            if let Some(rest)=s.strip_prefix(tag){
                if let Some(i)=rest.find(tag).filter(|i|*i>0 && rest[..*i].chars().rev().take_while(|c|*c=='\\').count()%2==0){
                    let end=2*tag.len()+i;out.push(Run{visible:unescape(&rest[..i]),raw:s[..end].into(),mark});s=&s[end..];found=true;break;
                }
            }
        }
        if found{continue;}
        if let Some(rest)=s.strip_prefix('['){
            if let Some((label,tail))=rest.split_once("]("){
                if let Some((url,_))=tail.split_once(')'){
                    let n=1+label.len()+2+url.len()+1;out.push(Run{visible:unescape(label),raw:s[..n].into(),mark:Mark::Link(url.into())});s=&s[n..];continue;
                }
            }
        }
        let n=s.chars().next().unwrap().len_utf8();push_plain(&mut out,&s[..n],&s[..n]);s=&s[n..];
    }
    out
}
// Scenario syntax is not Markdown syntax. Keep its object identity and
// wrapper bytes while presenting only the readable content.
fn scenario_runs(s:&str)->Vec<Run>{
    let mut result=Vec::new();let mut pos=0;
    for object in extract_explicit_objects(s){
        if object.start>pos{
            let v=&s[pos..object.start];
            result.push(Run{visible:v.into(),raw:v.into(),mark:Mark::Verbatim});
        }
        let raw=&s[object.start..object.end];
        if let Some(at)=raw.rfind(&object.name){
            result.push(Run{visible:object.name.clone(),raw:raw.into(),mark:Mark::Object(raw[..at].into(),raw[at+object.name.len()..].into())});
        }else{result.push(Run{visible:raw.into(),raw:raw.into(),mark:Mark::Verbatim});}
        pos=object.end;
    }
    if pos<s.len(){let v=&s[pos..];result.push(Run{visible:v.into(),raw:v.into(),mark:Mark::Verbatim});}
    if result.is_empty(){result.push(Run{visible:String::new(),raw:String::new(),mark:Mark::Verbatim});}
    result
}
fn scenario_body(text:&str,b:&Block)->(Range<usize>,String,usize,bool){
    let line=text[b.range.clone()].trim_end_matches(['\r','\n']);
    let leading=line.len()-line.trim_start().len();
    let trimmed=line.trim();
    let kind=parse_line(line).kind;
    let (open,close)=match kind{
        ElementKind::Scene=>("#",""),
        ElementKind::Dialogue=>("@@","@@"),
        ElementKind::Description=>("##","##"),
        ElementKind::Narration=>if trimmed.starts_with("₩₩"){("₩₩","₩₩")}else{("\\\\","\\\\")},
        ElementKind::Note=>("//",""),
        _=>("",""),
    };
    if open.is_empty(){return(b.range.start..b.range.start+line.len(),String::new(),0,false);}
    let end=(leading+trimmed.len()).saturating_sub(close.len());
    let after=(leading+open.len()).min(end);
    let inner=&line[after..end];
    let a=after+inner.len()-inner.trim_start().len();
    let z=after+inner.trim_end().len();
    let a=a.min(z);
    (b.range.start+a..b.range.start+z,line[..a].to_owned(),if kind==ElementKind::Scene{2}else{0},false)
}
// Presentation geometry only; the original scenario wrappers remain unchanged.
fn screenplay_geometry(width:f32,prefix:&str,visible:&str)->(f32,f32,egui::Align){
    let text=visible.trim();
    if prefix.trim_start().starts_with("@@"){
        if text.ends_with(':')&&text.chars().count()<=40&&text.matches(':').count()==1{
            return (width*0.18,width*0.64,egui::Align::Center);
        }
        if text.starts_with('(')&&text.ends_with(')'){
            return (width*0.27,width*0.49,egui::Align::Min);
        }
        return (width*0.18,width*0.64,egui::Align::Min);
    }
    if prefix.is_empty()&&matches!(text,"CUT TO:"|"FADE OUT:"|"DISSOLVE TO:"|"SMASH CUT TO:"){
        return (0.0,width,egui::Align::Max);
    }
    (0.0,width,egui::Align::Min)
}
fn scenario_enter(text:&str,span:Range<usize>,selection:Range<usize>,prefix:&str)->(Range<usize>,String,usize){
    let runs=scenario_runs(&text[span.clone()]);
    let n=visible(&runs).chars().count();let a=selection.start.min(n);let b=selection.end.max(a).min(n);
    let left=serialize(&fragment(&runs,0..a));let right=serialize(&fragment(&runs,b..n));
    let line_end=text[span.end..].find(['\r','\n']).map(|i|span.end+i).unwrap_or(text.len());
    let suffix=&text[span.end..line_end];
    let line_start=span.start.saturating_sub(prefix.len());
    let kind=parse_line(&text[line_start..line_end]).kind;
    let eol=if text.contains("\r\n"){"\r\n"}else{"\n"};
    let following=if matches!(kind,ElementKind::Dialogue|ElementKind::Description|ElementKind::Narration|ElementKind::Note){prefix}else{""};
    let close=if following.is_empty(){""}else{suffix};
    let mut next=format!("{left}{suffix}{eol}{following}{right}{close}");
    if line_end==text.len()&&right.is_empty()&&following.is_empty(){next.push_str(eol);}
    (span.start..line_end,next,1)
}
fn source_to_visible(runs:&[Run],raw_offset:usize)->usize{
    let mut raw=0;let mut shown=0;
    for r in runs{
        if raw_offset<=raw+r.raw.len(){
            let prefix=match &r.mark{Mark::Object(p,_)=>p.len(),_=>0};
            let at=raw_offset.saturating_sub(raw+prefix).min(r.visible.len());
            let at=(0..=at).rev().find(|n|r.visible.is_char_boundary(*n)).unwrap_or(0);
            return shown+r.visible[..at].chars().count();
        }
        raw+=r.raw.len();shown+=r.visible.chars().count();
    }shown
}
fn visible_to_source(runs:&[Run],offset:usize)->usize{
    let mut raw=0;let mut shown=0;
    for r in runs{
        let n=r.visible.chars().count();
        if offset<=shown+n{
            let prefix=match &r.mark{Mark::Object(p,_)=>p.len(),_=>0};
            return raw+prefix+byte(&r.visible,offset.saturating_sub(shown));
        }
        raw+=r.raw.len();shown+=n;
    }raw
}
fn visible(runs:&[Run])->String{runs.iter().map(|r|r.visible.as_str()).collect()}
fn serialize(runs:&[Run])->String{runs.iter().map(|r|r.raw.as_str()).collect()}
fn fragment(runs:&[Run],range:Range<usize>)->Vec<Run>{
    let mut pos=0;let mut out=Vec::new();
    for r in runs{
        let n=r.visible.chars().count();let end=pos+n;
        let a=range.start.max(pos);let b=range.end.min(end);
        if a<b{
            if a==pos&&b==end{out.push(r.clone());}
            else{out.push(make(cut(&r.visible,a-pos,b-pos),r.mark.clone()));}
        }
        pos=end;
    }
    out
}

fn byte(s:&str,n:usize)->usize{s.char_indices().nth(n).map(|(i,_)|i).unwrap_or(s.len())}
fn cut(s:&str,a:usize,b:usize)->&str{&s[byte(s,a)..byte(s,b)]}
fn edited(runs:&[Run],new:&str)->Vec<Run>{
    let old=visible(runs);if old==new{return runs.to_vec();}
    let start=old.chars().zip(new.chars()).take_while(|(a,b)|a==b).count();
    let old_n=old.chars().count();let new_n=new.chars().count();
    let suffix=old.chars().rev().zip(new.chars().rev()).take((old_n-start).min(new_n-start)).take_while(|(a,b)|a==b).count();
    let end=old_n-suffix;let insert=cut(new,start,new_n-suffix);
    let mut out=Vec::new();let mut pos=0;let mut done=false;
    for r in runs{
        let n=r.visible.chars().count();let next=pos+n;
        if next<start || (done&&pos>=end){out.push(r.clone());}
        else if !done && pos<=start && start<=next{
            let a=start-pos;let b=end.saturating_sub(pos).min(n).max(a);
            let text=format!("{}{}{}",cut(&r.visible,0,a),insert,cut(&r.visible,b,n));
            if !text.is_empty(){out.push(make(&text,r.mark.clone()));}done=true;
        }else if next>end{
            let s=cut(&r.visible,end.saturating_sub(pos),n);if !s.is_empty(){out.push(make(s,r.mark.clone()));}
        }
        pos=next;
    }
    if !done&&!insert.is_empty(){out.push(make(insert,Mark::Plain));}
    out
}
fn styled(runs:&[Run],sel:Range<usize>,mark:Mark)->Vec<Run>{
    if sel.is_empty(){return runs.to_vec();}
    let mut pos=0;let all=runs.iter().filter(|r|{let n=pos+r.visible.chars().count();let hit=sel.start<n&&sel.end>pos;pos=n;hit}).all(|r|r.mark==mark);
    let mut out=Vec::new();pos=0;
    for r in runs{
        let n=r.visible.chars().count();let end=pos+n;
        if sel.start>=end||sel.end<=pos{out.push(r.clone());}
        else{
            let a=sel.start.saturating_sub(pos).min(n);let b=sel.end.saturating_sub(pos).min(n);
            if a>0{out.push(make(cut(&r.visible,0,a),r.mark.clone()));}
            out.push(make(cut(&r.visible,a,b),if all{Mark::Plain}else{mark.clone()}));
            if b<n{out.push(make(cut(&r.visible,b,n),r.mark.clone()));}
        }pos=end;
    }out
}

#[derive(Clone,Debug)]
pub(crate) struct Cell{pub span:Range<usize>,pub raw_span:Range<usize>,pub align:egui::Align,pub colspan:usize,pub covered:bool}
#[derive(Clone,Debug)]
pub(crate) struct TableRow{pub cells:Vec<Cell>,pub header:bool,pub skip:bool,pub group:usize}
fn split_cells(line:&str)->Vec<Range<usize>>{
    let mut ends=Vec::new();let mut escape=false;
    for (i,c) in line.char_indices(){
        if escape{escape=false;continue;}
        if c=='\\'{escape=true;}else if c=='|'{ends.push(i);}
    }
    if ends.is_empty(){return Vec::new();}
    let mut start=0;let mut cells=Vec::new();
    for end in ends.into_iter().chain(std::iter::once(line.len())){
        let part=&line[start..end];let a=part.len()-part.trim_start().len();let b=part.trim_end().len().max(a);
        cells.push(start+a..start+b);start=end+1;
    }
    if line.trim_start().starts_with('|'){cells.remove(0);}
    if line.trim_end().ends_with('|')&&!cells.is_empty(){cells.pop();}
    cells
}
fn align(s:&str)->Option<egui::Align>{
    let s=s.trim();let inner=s.trim_matches(':');
    if inner.is_empty()||!inner.bytes().all(|b|b==b'-'){return None;}
    Some(if s.starts_with(':')&&s.ends_with(':'){egui::Align::Center}else if s.ends_with(':'){egui::Align::Max}else{egui::Align::Min})
}
// Store horizontal merges in an HTML comment within the first pipe cell.
// Standard Markdown readers hide the annotation, preserving readable data.
// The visual editor uses it as layout metadata; the remaining cells stay empty.
fn merge_marker(s:&str)->Option<(usize,usize)>{
    let rest=s.strip_prefix("<!--repo-colspan:")?;
    let end=rest.find("-->")?;
    let count=rest[..end].parse::<usize>().ok()?;
    (count>=2).then_some((count,"<!--repo-colspan:".len()+end+3))
}
fn build_cells(text:&str,offset:usize,parts:Vec<Range<usize>>,alignments:&[egui::Align])->Vec<Cell>{
    let mut cells:Vec<_>=parts.into_iter().zip(alignments).map(|(r,a)|{
        let span=offset+r.start..offset+r.end;
        Cell{raw_span:span.clone(),span,align:*a,colspan:1,covered:false}
    }).collect();
    let mut j=0;
    while j<cells.len(){
        let raw=&text[cells[j].raw_span.clone()];
        if let Some((count,skip))=merge_marker(raw){
            if count<=cells.len()-j&&cells[j+1..j+count].iter().all(|c|text[c.raw_span.clone()].trim().is_empty()){
                cells[j].span.start+=skip;cells[j].colspan=count;
                for c in &mut cells[j+1..j+count]{c.covered=true;}
                j+=count;continue;
            }
        }
        j+=1;
    }
    cells
}
pub(crate) fn table_rows(text:&str,blocks:&[Block])->Vec<Option<TableRow>>{
    let mut out=vec![None;blocks.len()];let mut i=0;
    let line=|n:usize|text[blocks[n].range.clone()].trim_end_matches(['\r','\n']);
    let allowed=|n:usize|!matches!(blocks[n].kind,Kind::Code(_)|Kind::Fence(_)|Kind::Blank);
    while i+1<blocks.len(){
        if !allowed(i)||!allowed(i+1){i+=1;continue;}
        let head=split_cells(line(i));let sep=split_cells(line(i+1));
        let alignments:Option<Vec<_>>=sep.iter().map(|s|align(&line(i+1)[s.clone()])).collect();
        let Some(al)=alignments.filter(|a|!a.is_empty()&&a.len()==head.len())else{i+=1;continue;};
        let group=i;
        let row=|n:usize,parts:Vec<Range<usize>>,header:bool|{
            let offset=blocks[n].range.start;
            TableRow{group,cells:build_cells(text,offset,parts,&al),header,skip:false}
        };
        out[i]=Some(row(i,head,true));out[i+1]=Some(TableRow{group,cells:Vec::new(),header:false,skip:true});i+=2;
        while i<blocks.len()&&allowed(i){
            let parts=split_cells(line(i));if parts.len()!=al.len(){break;}
            out[i]=Some(row(i,parts,false));i+=1;
        }
    }out
}

pub(crate) type TableWidths=std::collections::BTreeMap<usize,Vec<f32>>;
pub(crate) fn column_widths(width:f32,count:usize,custom:Option<&Vec<f32>>)->Vec<f32>{
    if count==0{return Vec::new();}
    let equal=vec![width/count as f32;count];
    let Some(weights)=custom.filter(|v|v.len()==count&&v.iter().all(|n|n.is_finite()&&*n>0.0))else{return equal;};
    let total: f32=weights.iter().sum();
    if total<=0.0{return equal;}
    weights.iter().map(|n|width*n/total).collect()
}
pub(crate) fn table_text(raw:&str)->String{visible(&parse(raw))}
#[derive(Clone,Copy)]
enum TableAction{RowAfter,DeleteRow,ColumnAfter,DeleteColumn,Align(egui::Align),MergeRight,Split}
fn table_edit(text:&str,blocks:&[Block],tables:&[Option<TableRow>],block:usize,col:usize,action:TableAction)->Option<(Range<usize>,String)>{
    let row=tables.get(block)?.as_ref()?;
    if row.skip||col>=row.cells.len()||row.cells[col].covered{return None;}
    let group=row.group;
    let end=(group..tables.len()).take_while(|i|tables[*i].as_ref().is_some_and(|r|r.group==group)).last()?;
    let merged=(group..=end).any(|i|tables[i].as_ref().is_some_and(|r|r.cells.iter().any(|c|c.colspan>1)));
    let mut alignments=tables[group].as_ref()?.cells.iter().map(|c|c.align).collect::<Vec<_>>();
    let mut rows=(group..=end).filter(|i|*i!=group+1).map(|i|{
        tables[i].as_ref().unwrap().cells.iter().map(|c|text[c.raw_span.clone()].to_owned()).collect::<Vec<_>>()
    }).collect::<Vec<_>>();
    let row_index=if block==group{0}else{block-group-1};
    match action{
        TableAction::RowAfter=>rows.insert(row_index+1,vec![String::new();alignments.len()]),
        TableAction::DeleteRow if row_index>0=>{rows.remove(row_index);},
        TableAction::ColumnAfter if !merged=>{
            alignments.insert(col+1,egui::Align::Min);
            for row in &mut rows{row.insert(col+1,String::new());}
        }
        TableAction::DeleteColumn if !merged&&alignments.len()>1=>{
            alignments.remove(col);for row in &mut rows{row.remove(col);}
        }
        TableAction::Align(a)=>alignments[col]=a,
        TableAction::MergeRight=>{
            let cell=&row.cells[col];let next=col+cell.colspan;
            if next>=row.cells.len()||row.cells[next].covered{return None;}
            let right=&row.cells[next];let left_text=&text[cell.span.clone()];let right_text=&text[right.span.clone()];
            let join=if left_text.is_empty()||right_text.is_empty(){""}else{" "};
            rows[row_index][col]=format!("<!--repo-colspan:{}-->{left_text}{join}{right_text}",cell.colspan+right.colspan);
            rows[row_index][next].clear();
        }
        TableAction::Split if row.cells[col].colspan>1=>{
            rows[row_index][col]=text[row.cells[col].span.clone()].to_owned();
        }
        _=>return None,
    }
    let range=blocks[group].range.start..blocks[end].range.end;
    let eol=if text[range.clone()].contains("\r\n"){"\r\n"}else{"\n"};
    let ending=if text[range.clone()].ends_with('\n'){eol}else{""};
    let row=|v:&[String]|format!("| {} |",v.join(" | "));
    let sep=alignments.iter().map(|a|match a{egui::Align::Min=>"---",egui::Align::Center=>":---:",egui::Align::Max=>"---:"}.to_owned()).collect::<Vec<_>>();
    let mut output=vec![row(&rows[0]),row(&sep)];
    output.extend(rows[1..].iter().map(|r|row(r)));
    Some((range,format!("{}{ending}",output.join(eol))))
}

#[derive(Clone,Debug)]
struct Field{span:Range<usize>,prefix:Option<String>,raw_code:bool,selection:Range<usize>}
struct Piece{block:usize,part:usize,ranges:Vec<Range<usize>>,height:f32}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Slot{block:usize,part:usize,cell:Option<usize>}
#[derive(Clone)]
struct NavField{
    slot:Slot,id:egui::Id,span:Range<usize>,part:Range<usize>,
    prefix:Option<String>,code:bool,galley:Arc<egui::Galley>,origin:egui::Pos2,
    selection:Option<egui::text::CursorRange>,hit_rect:egui::Rect,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Focus{slot:Slot,offset:usize}
// Cache paragraph measurement, not widget state. The key includes every
// geometry input, and remains valid when unrelated paragraphs are edited.
#[derive(PartialEq,Eq,Hash)]
struct SplitKey {
    runs: Vec<Run>, family: String, size: u32, width: u32, capacity: u32,
    pixels_per_point: u32, header: bool, has_bold: bool,
}
type SplitCache = RefCell<HashMap<SplitKey,Vec<(Range<usize>,f32)>>>;

#[derive(Default)]
pub struct State{
    active:Option<Field>,font:usize,face:Option<String>,size:Option<f32>,session:u64,
    fields:Vec<NavField>,next_fields:Vec<NavField>,focus:Option<Focus>,goal_x:Option<f32>,
    pub overwrite:bool,ime:crate::ManuscriptIme,
    pub hide_toolbar:bool, split_cache:SplitCache,
    scenario:bool,source_jump:Option<(usize,usize)>,scroll_target:Option<egui::Id>,
    selection_anchor:Option<Focus>,selection_head:Option<Focus>,edit_notice:Option<String>,
    table_widths:TableWidths, table_target:Option<(usize,usize)>,
    mouse_anchor:Option<Focus>,mouse_crossed:bool,
}

fn grapheme_step(s:&str,at:usize,forward:bool)->usize{
    let mut ends=vec![0];let mut pos=0;
    for g in s.graphemes(true){pos+=g.chars().count();ends.push(pos);}
    if forward{ends.into_iter().find(|n|*n>at).unwrap_or(pos)}
    else{ends.into_iter().rev().find(|n|*n<at).unwrap_or(0)}
}

fn set_cursor(ctx:&egui::Context,id:egui::Id,primary:usize,secondary:usize){
    let mut state=TextEdit::load_state(ctx,id).unwrap_or_default();
    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
        egui::text::CCursor::new(primary),egui::text::CCursor::new(secondary))));
    state.store(ctx,id);
    ctx.memory_mut(|m|m.request_focus(id));
}

fn enter_edit(text:&str,span:Range<usize>,selection:Range<usize>,prefix:&str,code:bool)->(Range<usize>,String,usize){
    let raw=&text[span.clone()];
    let runs=if code{vec![Run{visible:raw.into(),raw:raw.into(),mark:Mark::Plain}]}else{parse(raw)};
    let visible=visible(&runs);let n=visible.chars().count();
    let a=selection.start.min(n);let b=selection.end.max(a).min(n);
    let left=if code{cut(&visible,0,a).to_owned()}else{serialize(&fragment(&runs,0..a))};
    let right=if code{cut(&visible,b,n).to_owned()}else{serialize(&fragment(&runs,b..n))};
    let eol=if text.contains("\r\n"){"\r\n"}else{"\n"};
    let plain_prefix=prefix.trim_start_matches('\u{feff}');
    let trimmed=plain_prefix.trim_start();
    let list=trimmed.starts_with("- ")||trimmed.starts_with("* ")||trimmed.starts_with("+ ")||
        trimmed.split_once(". ").is_some_and(|(s,_)|!s.is_empty()&&s.bytes().all(|b|b.is_ascii_digit()));
    if list&&left.is_empty()&&right.is_empty(){
        let start=span.start.saturating_sub(plain_prefix.len());
        return(start..span.end,String::new(),0);
    }
    // Heading -> body. Paragraph -> new paragraph. Code/list/quote retain context.
    let (separator,following,advance)=if code{
        let indent:String=left.chars().take_while(|c|*c==' '||*c=='\t').collect();
        (eol.to_owned(),indent,1)
    }else if list||trimmed.starts_with("> "){
        let next=if list{
            if let Some((num,_))=trimmed.split_once(". "){
                if let Ok(n)=num.parse::<usize>(){format!("{}{}. ",&plain_prefix[..plain_prefix.len()-trimmed.len()],n.saturating_add(1))}
                else{plain_prefix.to_owned()}
            }else{plain_prefix.to_owned()}
        }else{plain_prefix.to_owned()};
        (eol.to_owned(),next,1)
    }else if trimmed.starts_with('#'){
        (eol.to_owned(),String::new(),1)
    }else{(format!("{eol}{eol}"),String::new(),2)};
    let mut replacement=format!("{left}{separator}{following}{right}");
    // A terminal empty paragraph needs its own editable line, even at EOF.
    if span.end==text.len()&&right.is_empty(){replacement.push_str(eol);}
    (span,replacement,advance)
}

fn navigate(fields:&[NavField],index:usize,cursor:egui::epaint::text::cursor::Cursor,key:Key,goal_x:Option<f32>)->Option<(usize,usize,Option<f32>)>{
    let f=fields.get(index)?;
    let len=f.part.end-f.part.start;
    let at=cursor.ccursor.index.min(len);
    let vertical=matches!(key,Key::ArrowUp|Key::ArrowDown);
    if vertical{
        let down=key==Key::ArrowDown;
        let x=goal_x.unwrap_or(f.origin.x+f.galley.pos_from_cursor(&cursor).center().x);
        let row=cursor.rcursor.row;
        if (!down&&row>0)||(down&&row+1<f.galley.rows.len()){
            let row=if down{row+1}else{row-1};
            let y=f.galley.rows[row].rect.center().y;
            let target=f.galley.cursor_from_pos(egui::vec2(x-f.origin.x,y));
            return Some((index,target.ccursor.index.min(len),Some(x)));
        }
        let different=|other:&NavField|other.slot.block!=f.slot.block||other.slot.part!=f.slot.part;
        let adjacent=if down{(index+1..fields.len()).find(|i|different(&fields[*i]))}
            else{(0..index).rev().find(|i|different(&fields[*i]))}?;
        let slot=fields[adjacent].slot;
        let target=fields.iter().enumerate().filter(|(_,g)|g.slot.block==slot.block&&g.slot.part==slot.part)
            .min_by(|(_,a),(_,b)|{
                let dist=|g:&NavField|{
                    let min=g.origin.x;let max=min+g.galley.rect.width();
                    if x<min{min-x}else if x>max{x-max}else{0.0}
                };
                let column=if f.slot.cell.is_some(){(a.slot.cell!=f.slot.cell).cmp(&(b.slot.cell!=f.slot.cell))}else{std::cmp::Ordering::Equal};
                column.then_with(||dist(a).total_cmp(&dist(b)))
            }).map(|(i,_)|i).unwrap_or(adjacent);
        let g=&fields[target];
        let y=if down{g.galley.rows.first()}else{g.galley.rows.last()}.map(|r|r.rect.center().y).unwrap_or(0.0);
        let c=g.galley.cursor_from_pos(egui::vec2(x-g.origin.x,y));
        return Some((target,c.ccursor.index.min(g.part.end-g.part.start),Some(x)));
    }
    if key==Key::ArrowLeft{
        if at>0{return Some((index,grapheme_step(&f.galley.job.text,at,false),None));}
        let j=index.checked_sub(1)?;return Some((j,fields[j].part.end-fields[j].part.start,None));
    }
    if key==Key::ArrowRight{
        if at<len{return Some((index,grapheme_step(&f.galley.job.text,at,true),None));}
        if index+1<fields.len(){return Some((index+1,0,None));}
    }
    None
}

impl State{
    pub fn table_widths(&self)->&TableWidths{&self.table_widths}
    pub fn owns_focus(&self,ctx:&egui::Context)->bool{ctx.memory(|m|self.fields.iter().any(|f|m.has_focus(f.id)))}
    pub fn request_source_selection(&mut self,selection:(usize,usize)){self.source_jump=Some(selection);self.goal_x=None;}
    pub fn source_selection(&self,ctx:&egui::Context,text:&str)->Option<(usize,usize)>{
        let f=self.fields.iter().find(|f|ctx.memory(|m|m.has_focus(f.id)))?;
        let sel=f.selection?;
        let raw=text.get(f.span.clone())?;
        let runs=scenario_runs(raw);
        let offset=|n:usize|{
            let at=f.span.start+visible_to_source(&runs,f.part.start+n);
            text[..at.min(text.len())].chars().count()
        };
        Some((offset(sel.primary.ccursor.index),offset(sel.secondary.ccursor.index)))
    }
    fn apply_source_jump(&mut self,ctx:&egui::Context,text:&str){
        let Some((a,b))=self.source_jump else{return;};
        let start=byte(text,a);let end=byte(text,b);
        let target=self.fields.iter().filter(|f|f.span.start<=start&&start<=f.span.end).find(|f|{
            let n=source_to_visible(&scenario_runs(&text[f.span.clone()]),start-f.span.start);
            f.part.start<=n&&n<=f.part.end
        }).or_else(||self.fields.iter().find(|f|f.span.start>=start)).or_else(||self.fields.last());
        if let Some(f)=target{
            let runs=scenario_runs(&text[f.span.clone()]);
            let offset=|at:usize|source_to_visible(&runs,at.saturating_sub(f.span.start)).saturating_sub(f.part.start).min(f.part.end-f.part.start);
            set_cursor(ctx,f.id,offset(start),offset(end));
            self.scroll_target=Some(f.id);self.source_jump=None;ctx.request_repaint();
        }
    }
    fn runs(&self,raw:&str,code:bool)->Vec<Run>{
        if self.scenario{scenario_runs(raw)}
        else if code{vec![Run{visible:raw.into(),raw:raw.into(),mark:Mark::Plain}]}else{parse(raw)}
    }
    fn body(&self,text:&str,b:&Block)->(Range<usize>,String,usize,bool){
        if self.scenario{scenario_body(text,b)}else{body(text,b)}
    }
    fn font(&self,code:bool,heading:usize)->FontId{
        let size=self.size.unwrap_or(if self.scenario{12.0}else{16.0})+if heading>0&&!self.scenario{(7.0-heading as f32).max(1.0)*1.7}else{0.0};
        let family=if code||self.font==1{FontFamily::Monospace}else if let Some(face)=&self.face{FontFamily::Name(face.clone().into())}else{FontFamily::Proportional};
        FontId::new(size,family)
    }
    fn job(&self,ui:&egui::Ui,runs:&[Run],font:&FontId,header:bool)->egui::text::LayoutJob{
        let mut job=egui::text::LayoutJob::default();
        let bold_family=FontFamily::Name("repo-bold".into());
        let has_bold=ui.fonts(|f|f.families().contains(&bold_family));
        for r in runs{
            let mut fmt=egui::TextFormat{font_id:font.clone(),color:ui.visuals().text_color(),..Default::default()};
            if header||r.mark==Mark::Bold{if has_bold&&font.family==FontFamily::Proportional{fmt.font_id.family=bold_family.clone();}else{fmt.font_id.size+=0.7;}fmt.color=ui.visuals().strong_text_color();}
            match &r.mark{
                Mark::Italic=>fmt.italics=true,
                Mark::Strike=>fmt.strikethrough=egui::Stroke::new(1.0_f32,fmt.color),
                Mark::Code=>{fmt.font_id.family=FontFamily::Monospace;fmt.background=ui.visuals().faint_bg_color;}
                Mark::Object(_,_)=>{fmt.color=ui.visuals().hyperlink_color;},
                Mark::Link(_)=>{fmt.color=ui.visuals().hyperlink_color;fmt.underline=egui::Stroke::new(1.0_f32,fmt.color);}
                _=>{}
            }job.append(&r.visible,0.0,fmt);
        }job
    }
    pub fn invalidate(&mut self){self.split_cache.get_mut().clear();self.active=None;self.fields.clear();self.next_fields.clear();self.focus=None;self.goal_x=None;self.source_jump=None;self.scroll_target=None;self.selection_anchor=None;self.selection_head=None;self.table_target=None;self.table_widths.clear();self.mouse_anchor=None;self.mouse_crossed=false;self.ime=Default::default();self.session=self.session.wrapping_add(1);}
    pub fn filter_input(&mut self,ctx:&egui::Context)->bool{
        let owns=ctx.input(|i|i.focused)&&(self.selection_head.is_some()||ctx.memory(|m|self.fields.iter().any(|f|m.has_focus(f.id))));
        ctx.input_mut(|i|self.ime.filter(&mut i.events,owns))
    }
    pub fn restore_history_focus(&mut self,ctx:&egui::Context){
        let target=self.fields.iter().find(|f|ctx.memory(|m|m.has_focus(f.id))).map(|f|Focus{slot:f.slot,offset:f.part.start+f.selection.map(|s|s.primary.ccursor.index).unwrap_or(0)});
        self.invalidate();self.focus=target;
    }
    fn field(&mut self,ui:&mut egui::Ui,text:&str,span:Range<usize>,part:Range<usize>,id:egui::Id,slot:Slot,font:FontId,header:bool,raw_code:bool,prefix:Option<String>,width:f32,alignment:egui::Align,cell:bool)->Option<(Range<usize>,String)>{
        let raw=&text[span.clone()];
        let runs=if cell{parse(raw)}else{self.runs(raw,raw_code)};
        let all=visible(&runs);
        let shown=fragment(&runs,part.clone());
        let mut value=visible(&shown);
        let target=self.focus.filter(|f|f.slot==slot);
        if let Some(f)=target{
            let at=f.offset.saturating_sub(part.start).min(value.chars().count());
            set_cursor(ui.ctx(),id,at,at);
            self.focus=None;
        }
        // OVR replaces whole graphemes, not bytes. IME preedit is filtered
        // before reaching this widget; only committed text enters here.
        if self.overwrite && ui.ctx().memory(|m|m.has_focus(id)){
            let amount=ui.input(|i|i.events.iter().filter_map(|e|if let Event::Text(s)=e{Some(s.graphemes(true).count())}else{None}).sum::<usize>());
            if amount>0{
                if let Some(prev)=self.fields.iter().find(|f|f.id==id).and_then(|f|f.selection){
                    if prev.primary.ccursor.index==prev.secondary.ccursor.index{
                        let start=prev.primary.ccursor.index.min(value.chars().count());
                        let mut end=start;
                        for _ in 0..amount{end=grapheme_step(&value,end,true);}
                        set_cursor(ui.ctx(),id,end,start);
                    }
                }
            }
        }
        let mut layouter=|ui:&egui::Ui,new:&str,w:f32|{
            let mut job=if raw_code{
                let mut job=document::code_layout(ui,new,"text");
                for s in &mut job.sections{s.format.font_id.size=font.size;}
                job
            }else{self.job(ui,&edited(&shown,new),&font,header)};
            if self.scenario {
                let role=prefix.as_deref().unwrap_or("").trim_start();
                for section in &mut job.sections{
                    if role.starts_with("@@"){section.format.color=crate::theme::INK;}
                    else if role.starts_with("##"){section.format.color=crate::theme::INK;}
                    else if role.starts_with("₩₩")||role.starts_with("\\\\"){section.format.color=crate::theme::INK;}
                    else if role.starts_with("//"){section.format.color=ui.visuals().weak_text_color();section.format.italics=true;}
                }
            }
            job.wrap.max_width=w;
            ui.fonts(|fonts|fonts.layout_job(job))
        };
        let output=TextEdit::multiline(&mut value).id(id).font(font.clone()).frame(false)
            .margin(egui::Margin::same(0)).desired_rows(1).desired_width(width.max(8.0))
            .horizontal_align(alignment).layouter(&mut layouter).show(ui);
        if target.is_some()||self.scroll_target==Some(id){
            if self.scroll_target==Some(id){self.scroll_target=None;}
            if let Some(range)=output.cursor_range{
                ui.scroll_to_rect(output.galley.pos_from_cursor(&range.primary).translate(output.galley_pos.to_vec2()),Some(egui::Align::Center));
            }else{ui.scroll_to_rect(output.response.rect,Some(egui::Align::Center));}
        }
        if let (Some(a),Some(b))=(self.selection_anchor,self.selection_head){
            let order=|s:Slot|(s.block,s.part,s.cell.unwrap_or(0));
            let (lo,hi)=if (order(a.slot),a.offset)<=(order(b.slot),b.offset){(a,b)}else{(b,a)};
            if order(lo.slot)<=order(slot)&&order(slot)<=order(hi.slot){
                let n=value.chars().count();
                let start=if lo.slot==slot{lo.offset.saturating_sub(part.start).min(n)}else{0};
                let end=if hi.slot==slot{hi.offset.saturating_sub(part.start).min(n)}else{n};
                if start<end{
                    let g=&output.galley;
                    let a=g.from_ccursor(egui::text::CCursor::new(start));let b=g.from_ccursor(egui::text::CCursor::new(end));
                    let ar=a.rcursor.row;let br=b.rcursor.row;
                    for k in ar..=br.min(g.rows.len().saturating_sub(1)){
                        let row=&g.rows[k];
                        let x0=if k==ar{g.pos_from_cursor(&a).left()}else{row.rect.left()};
                        let x1=if k==br{g.pos_from_cursor(&b).left()}else{row.rect.right()};
                        let rect=egui::Rect::from_min_max(egui::pos2(x0.min(x1),row.rect.top()),egui::pos2(x0.max(x1),row.rect.bottom())).translate(output.galley_pos.to_vec2());
                        ui.painter().rect_filled(rect,0.0,Color32::from_rgba_unmultiplied(149,120,83,65));
                    }
                }
            }
        }
        self.next_fields.push(NavField{slot,id,span:span.clone(),part:part.clone(),prefix:prefix.clone(),code:raw_code,
            galley:output.galley.clone(),origin:output.galley_pos,selection:output.cursor_range,hit_rect:output.response.rect.intersect(ui.clip_rect())});
        if output.response.clicked(){self.goal_x=None;}
        if output.response.has_focus(){
            let selection=output.cursor_range.map(|r|r.as_sorted_char_range()).unwrap_or(0..0);
            self.table_target=slot.cell.map(|j|(slot.block,j));
            self.active=Some(Field{span:span.clone(),prefix,raw_code,selection:(part.start+selection.start)..(part.start+selection.end)});
        }
        if output.response.changed(){
            if cell||self.scenario{value=value.replace(['\r','\n']," ");}
            let mut full=all;
            let a=byte(&full,part.start);let b=byte(&full,part.end);
            full.replace_range(a..b,&value);
            // Pasted multi-line text must not wrap multiple paragraphs inside
            // a single emphasis marker. Split the serialized runs per line.
            let new=if self.scenario||cell{serialize(&edited(&runs,&full))}else if raw_code{full}else if full.contains('\n'){
                let result=edited(&runs,&full);
                let mut lines=vec![String::new()];
                for run in result{
                    let segments:Vec<_>=run.visible.split('\n').collect();
                    if segments.len()==1{lines.last_mut().unwrap().push_str(&run.raw);}
                    else{for (i,segment) in segments.iter().enumerate(){
                        if i>0{lines.push(String::new());}
                        lines.last_mut().unwrap().push_str(&encode(segment,&run.mark));
                    }}
                }
                let eol=if text.contains("\r\n"){"\r\n"}else{"\n"};
                lines.join(eol)
            }else{serialize(&edited(&runs,&full))};
            if let Some(active)=&mut self.active{active.span.end=span.start+new.len();}
            self.goal_x=None;
            if let Some(field)=self.next_fields.last_mut(){field.part.end=part.start+value.chars().count();}
            Some((span,new))
        }else{None}
    }
    fn prepare_font(&mut self,ui:&egui::Ui){
        let available=ui.fonts(|f|f.families());
        let default_face=if self.scenario{"repo-screenplay"}else{"repo-writing"};
        if self.font==0&&self.face.is_none()&&available.contains(&FontFamily::Name(default_face.into())){self.face=Some(default_face.into());}
        if self.face.as_ref().is_some_and(|n|!available.contains(&FontFamily::Name(n.clone().into()))){self.face=None;}
    }
    fn toolbar(&mut self,ui:&mut egui::Ui,text:&str)->Option<(Range<usize>,String)>{
        let mut op=None;
        let mut block_op=None;
        let mut table_op=None;
        let mut add_table=false;
        let blocks=document::blocks(text);let tables=table_rows(text,&blocks);
        let table_target=self.table_target.and_then(|(i,j)|tables.get(i)?.as_ref().filter(|r|!r.skip&&j<r.cells.len()).map(|r|(i,j,r.group,r.cells.len(),r.header)));
        let available=ui.fonts(|f|f.families());
        let faces=available.into_iter().filter_map(|f|match f{FontFamily::Name(n) if n.starts_with("repo-face:")=>Some(n.to_string()),_=>None}).collect::<Vec<_>>();
        if self.face.as_ref().is_some_and(|n|n!="repo-writing"&&n!="repo-screenplay"&&!faces.contains(n)){self.face=None;}
        ui.horizontal_wrapped(|ui|{
            let selected=if self.font==1{"고정폭"}else if self.face.as_deref()==Some("repo-screenplay"){"타자기 · Courier"}else if self.face.as_deref()==Some("repo-writing"){"집필 명조"}else{self.face.as_deref().and_then(|n|n.strip_prefix("repo-face:")).unwrap_or("기본 고딕")};
            egui::ComboBox::from_id_salt("md-font").selected_text(selected).show_ui(ui,|ui|{
                if ui.selectable_label(self.face.as_deref()==Some("repo-screenplay"),"타자기 · Courier").clicked(){self.font=0;self.face=Some("repo-screenplay".into());}
                if ui.selectable_label(self.face.as_deref()==Some("repo-writing"),"집필 명조 (설치 글꼴)").clicked(){self.font=0;self.face=Some("repo-writing".into());}
                if ui.selectable_label(self.font==2&&self.face.is_none(),"기본 고딕").clicked(){self.font=2;self.face=None;}
                if ui.selectable_label(self.font==1,"고정폭").clicked(){self.font=1;self.face=None;}
                for face in faces{
                    if ui.selectable_label(self.face.as_deref()==Some(face.as_str()),face.strip_prefix("repo-face:").unwrap_or(&face)).clicked(){self.font=0;self.face=Some(face);}
                }
            });
            let mut size=self.size.unwrap_or(if self.scenario{12.0}else{16.0});
            if ui.add(egui::DragValue::new(&mut size).range(9.0..=28.0).suffix(" pt")).changed(){self.size=Some(size);}
            ui.separator();
            if ui.button(if self.overwrite{"OVR · 덮어쓰기"}else{"INS · 삽입"}).on_hover_text("Insert: 삽입 / 덮어쓰기 전환").clicked(){self.overwrite=!self.overwrite;}
            ui.separator();
            let kinds:&[(&str,&str)]=if self.scenario{
                &[("본문",""),("장면","# "),("대사","@@ "),("지문","## "),("나레이션","₩₩ "),("메모","// ")]
            }else{&[("본문",""),("제목 1","# "),("제목 2","## "),("제목 3","### "),("목록","- "),("인용","> ")]};
            ui.menu_button("문단 서식",|ui|{
                for &(label,kind) in kinds{if ui.button(label).clicked(){block_op=Some(kind);ui.close_menu();}}
            });
            ui.menu_button("표",|ui|{
                if ui.button("표 삽입 (3열 × 3행)").clicked(){add_table=true;ui.close_menu();}
                if let Some((i,j,group,count,header))=table_target{
                    let selected=&tables[i].as_ref().unwrap().cells[j];
                    let merged=tables.iter().flatten().any(|r|r.group==group&&r.cells.iter().any(|c|c.colspan>1));
                    for (label,action,enabled) in [("아래 행 추가",TableAction::RowAfter,true),("현재 행 삭제",TableAction::DeleteRow,!header),("오른쪽 열 추가",TableAction::ColumnAfter,!merged),("현재 열 삭제",TableAction::DeleteColumn,count>1&&!merged),("오른쪽 셀과 병합",TableAction::MergeRight,j+selected.colspan<count),("병합 셀 분할",TableAction::Split,selected.colspan>1),("왼쪽 정렬",TableAction::Align(egui::Align::Min),true),("가운데 정렬",TableAction::Align(egui::Align::Center),true),("오른쪽 정렬",TableAction::Align(egui::Align::Max),true)]{
                        if ui.add_enabled(enabled,egui::Button::new(label)).clicked(){table_op=Some(action);ui.close_menu();}
                    }
                    if ui.button("열 너비 균등 분배").clicked(){self.table_widths.remove(&group);ui.close_menu();}
                }else{ui.small("셀을 선택하면 행·열 메뉴가 활성화됩니다.");}
            });
            if !self.scenario{
                ui.menu_button("글자 서식",|ui|{
                    for (label,mark) in [("굵게",Mark::Bold),("기울임",Mark::Italic),("취소선",Mark::Strike),("코드",Mark::Code)]{
                        if ui.button(label).clicked(){op=Some(mark);ui.close_menu();}
                    }
                });
            }
        });
        if add_table{
            let eol=if text.contains("\r\n"){"\r\n"}else{"\n"};
            let at=text.len();
            let prefix=if text.is_empty(){String::new()}else{format!("{eol}{eol}")};
            let table=["| 항목 1 | 항목 2 | 항목 3 |","| --- | --- | --- |","|  |  |  |","|  |  |  |"].join(eol);
            self.table_target=None;self.clear_selection();self.fields.clear();
            return Some((at..at,format!("{prefix}{table}{eol}")));
        }
        if let (Some(action),Some((i,j,group,_,_)))=(table_op,table_target){
            if let Some(edit)=table_edit(text,&blocks,&tables,i,j,action){
                self.table_widths.remove(&group);self.table_target=None;self.clear_selection();self.fields.clear();return Some(edit);
            }
        }
        if let (Some(prefix),Some(field))=(block_op,self.active.as_ref()){
            if let Some(old)=&field.prefix{
                let start=field.span.start.saturating_sub(old.len());
                if !field.raw_code && field.span.start<=text.len() && text.is_char_boundary(start) && text.is_char_boundary(field.span.start) && &text[start..field.span.start]==old{
                    if self.scenario {
                        let end=text[field.span.end..].find(['\r','\n']).map(|i|field.span.end+i).unwrap_or(text.len());
                        let suffix=match prefix{"@@ "=>" @@","## "=>" ##","₩₩ "=>" ₩₩",_=>""};
                        return Some((start..end,format!("{prefix}{}{suffix}",&text[field.span.clone()])));
                    }
                    let bom=if old.starts_with('\u{feff}'){"\u{feff}"}else{""};
                    return Some((start..field.span.start,format!("{bom}{prefix}")));
                }
            }
        }
        if let (Some(mark),Some(field))=(op,self.active.as_ref()){
            if !field.raw_code&&field.span.end<=text.len()&&text.is_char_boundary(field.span.start)&&text.is_char_boundary(field.span.end){
                let runs=parse(&text[field.span.clone()]);let n=visible(&runs).chars().count();
                let sel=field.selection.start.min(n)..field.selection.end.min(n);
                let sel=if sel.is_empty(){0..n}else{sel};
                let raw=serialize(&styled(&runs,sel,mark));
                return Some((field.span.clone(),raw));
            }
        }None
    }
    fn split(&self,ui:&egui::Ui,runs:&[Run],font:&FontId,header:bool,width:f32,capacity:f32)->Vec<(Range<usize>,f32)>{
        // Bound memory even when the document contains very large paragraphs.
        if runs.iter().map(|r|r.raw.len()+r.visible.len()).sum::<usize>()>8192 {
            return self.split_uncached(ui,runs,font,header,width,capacity);
        }
        let key=SplitKey{runs:runs.to_vec(),family:format!("{:?}",font.family),size:font.size.to_bits(),
            width:width.to_bits(),capacity:capacity.to_bits(),pixels_per_point:ui.ctx().pixels_per_point().to_bits(),
            header,has_bold:ui.fonts(|f|f.families().contains(&FontFamily::Name("repo-bold".into())))};
        if let Some(hit)=self.split_cache.borrow().get(&key){return hit.clone();}
        let result=self.split_uncached(ui,runs,font,header,width,capacity);
        let mut cache=self.split_cache.borrow_mut();
        if cache.len()>=4096{cache.clear();}
        cache.insert(key,result.clone());
        result
    }
    fn split_uncached(&self,ui:&egui::Ui,runs:&[Run],font:&FontId,header:bool,width:f32,capacity:f32)->Vec<(Range<usize>,f32)>{
        use unicode_segmentation::UnicodeSegmentation;
        let text=visible(runs);
        let mut ends=vec![0];let mut chars=0;
        for g in text.graphemes(true){chars+=g.chars().count();ends.push(chars);}
        let measure=|a:usize,b:usize|{
            let mut job=self.job(ui,&fragment(runs,a..b),font,header);
            if job.text.is_empty(){job=egui::text::LayoutJob::simple(" ".into(),font.clone(),ui.visuals().text_color(),width.max(8.0));}
            job.wrap.max_width=width.max(8.0);
            ui.fonts(|f|f.layout_job(job).size().y.max(font.size+3.0))
        };
        if ends.len()==1{return vec![(0..0,measure(0,0))];}
        let whole=measure(0,chars);
        if whole<=capacity{return vec![(0..chars,whole)];}
        let mut result=Vec::new();let mut at=0;
        while at+1<ends.len(){
            let mut lo=at+1;let mut hi=ends.len()-1;let mut best=at+1;
            while lo<=hi{
                let mid=lo+(hi-lo)/2;
                if measure(ends[at],ends[mid])<=capacity{best=mid;lo=mid+1;}
                else{hi=mid-1;}
            }
            result.push((ends[at]..ends[best],measure(ends[at],ends[best])));at=best;
        }
        result
    }
    fn selection_bounds(&self)->Option<(usize,usize,usize,usize)>{
        let a=self.selection_anchor?;let b=self.selection_head?;
        let i=self.fields.iter().position(|f|f.slot==a.slot)?;
        let j=self.fields.iter().position(|f|f.slot==b.slot)?;
        if i<j||(i==j&&a.offset<=b.offset){Some((i,a.offset,j,b.offset))}
        else{Some((j,b.offset,i,a.offset))}
    }
    fn clear_selection(&mut self){self.selection_anchor=None;self.selection_head=None;}
    fn selection_text(&self)->Option<String>{
        let (i,a,j,b)=self.selection_bounds()?;
        let mut result=String::new();
        for k in i..=j{
            let f=&self.fields[k];
            let start=if k==i{a.saturating_sub(f.part.start)}else{0};
            let end=if k==j{b.saturating_sub(f.part.start)}else{f.part.end-f.part.start};
            if k>i{
                let prev=&self.fields[k-1];
                if prev.span!=f.span{result.push(if prev.slot.block==f.slot.block{'\t'}else{'\n'});}
            }
            result.push_str(cut(&f.galley.job.text,start.min(end),end));
        }
        Some(result)
    }
    // Replace the selection using the first paragraph's structural style.
    // Table/code boundaries are protected, so visual edits cannot destroy
    // delimiters or turn adjacent paragraphs into a malformed table/fence.
    fn replace_selected(&mut self,text:&str,i:usize,a:usize,j:usize,b:usize,insert:&str)->Result<String,String>{
        let first=self.fields[i].clone();let last=self.fields[j].clone();
        let raw_a=text.get(first.span.clone()).ok_or("문서가 변경되었습니다.")?;
        let raw_b=text.get(last.span.clone()).ok_or("문서가 변경되었습니다.")?;
        let ar=if first.slot.cell.is_some(){parse(raw_a)}else{self.runs(raw_a,first.code)};
        let br=if last.slot.cell.is_some(){parse(raw_b)}else{self.runs(raw_b,last.code)};
        let av=visible(&ar);let bv=visible(&br);
        let a=a.min(av.chars().count());let b=b.min(bv.chars().count());
        if insert.contains(['\r','\n']){
            if self.fields[i..=j].iter().any(|f|f.slot.cell.is_some()){
                return Err("표에는 여러 줄을 직접 붙일 수 없습니다. 셀 단위로 붙이세요.".into());
            }
            if !self.scenario{
                let blocks=document::blocks(text);
                if (first.slot.block..=last.slot.block).any(|k|blocks.get(k).is_some_and(|v|matches!(v.kind,Kind::Fence(_)|Kind::Rule)))||
                    self.fields[i..=j].iter().any(|f|f.code!=first.code){
                    return Err("코드 블록 경계는 유지해야 합니다.".into());
                }
            }
            let eol=if text.contains("\r\n"){"\r\n"}else{"\n"};
            let insert=insert.replace("\r\n","\n").replace('\r',"\n");
            let lines:Vec<_>=insert.split('\n').collect();
            let left=if first.code{cut(&av,0,a).to_owned()}else{serialize(&fragment(&ar,0..a))};
            let right=if last.code{cut(&bv,b,bv.chars().count()).to_owned()}else{serialize(&fragment(&br,b..bv.chars().count()))};
            let prefix=first.prefix.as_deref().unwrap_or("");
            let line_end=|at:usize|text[at..].find(['\r','\n']).map(|n|at+n).unwrap_or(text.len());
            let (end,suffix,following)=if self.scenario{
                let end=line_end(last.span.end);
                let suffix=&text[first.span.end..line_end(first.span.end)];
                let kind=parse_line(&text[first.span.start.saturating_sub(prefix.len())..line_end(first.span.end)]).kind;
                let follow=if matches!(kind,ElementKind::Dialogue|ElementKind::Description|ElementKind::Narration|ElementKind::Note){prefix}else{""};
                (end,suffix,follow)
            }else{(last.span.end,"","")};
            let sep=if self.scenario||first.code||prefix.trim_start().starts_with('#'){eol.to_owned()}else{format!("{eol}{eol}")};
            let mut replacement=String::new();
            for (k,line) in lines.iter().enumerate(){
                if k==0{replacement.push_str(&left);}else{replacement.push_str(&sep);replacement.push_str(following);}
                if self.scenario||first.code{replacement.push_str(line);}else{replacement.push_str(&escape(line));}
                if k+1==lines.len(){replacement.push_str(&right);}
                if k==0||!following.is_empty(){replacement.push_str(suffix);}
            }
            let mut out=text.to_owned();out.replace_range(first.span.start..end,&replacement);
            let advance=(lines.len()-1)*if sep==eol{1}else{2};
            self.clear_selection();self.active=None;self.fields.clear();self.goal_x=None;
            self.focus=Some(Focus{slot:Slot{block:first.slot.block+advance,part:0,cell:None},offset:lines.last().unwrap_or(&"").chars().count()});
            return Ok(out);
        }
        let len=insert.chars().count();
        let next=if first.span==last.span{
            let mut v=av.clone();v.replace_range(byte(&av,a)..byte(&av,b),insert);
            let raw=if first.code{v}else{serialize(&edited(&ar,&v))};
            let mut out=text.to_owned();out.replace_range(first.span.clone(),&raw);out
        }else if first.slot.cell.is_some()||last.slot.cell.is_some()||self.fields[i..=j].iter().any(|f|f.slot.cell.is_some()){
            // Multi-cell deletion clears cell text, not the table skeleton.
            if !insert.is_empty()||self.fields[i..=j].iter().any(|f|f.slot.cell.is_none()){
                return Err("표와 문단을 함께 변경할 수 없습니다. 셀 단위로 수정하세요.".into());
            }
            let mut spans:Vec<(Range<usize>,Vec<Range<usize>>)>=Vec::new();
            for k in i..=j{
                let f=&self.fields[k];
                let lo=if k==i{a}else{f.part.start};let hi=if k==j{b}else{f.part.end};
                if let Some((_,ranges))=spans.iter_mut().find(|(r,_)|*r==f.span){ranges.push(lo..hi);}
                else{spans.push((f.span.clone(),vec![lo..hi]));}
            }
            // Source order may differ from visual order when long table cells
            // are split across pages. Apply every source edit in reverse order.
            spans.sort_by_key(|(r,_)|std::cmp::Reverse(r.start));
            let mut out=text.to_owned();
            for (span,mut ranges) in spans{
                let runs=parse(&text[span.clone()]);let v=visible(&runs);let n=v.chars().count();
                ranges.sort_by_key(|r|r.start);
                let mut merged:Vec<Range<usize>>=Vec::new();
                for r in ranges{
                    if let Some(last)=merged.last_mut().filter(|last|r.start<=last.end){last.end=last.end.max(r.end);}
                    else{merged.push(r);}
                }
                let mut changed=v.clone();
                for range in merged.into_iter().rev(){changed.replace_range(byte(&v,range.start.min(n))..byte(&v,range.end.min(n)),"");}
                out.replace_range(span,&serialize(&edited(&runs,&changed)));
            }
            out
        }else{
            if !self.scenario{
                let blocks=document::blocks(text);let tables=table_rows(text,&blocks);
                if (first.slot.block..=last.slot.block).any(|k|{
                    blocks.get(k).is_some_and(|v|matches!(v.kind,Kind::Fence(_)|Kind::Rule))||
                    tables.get(k).is_some_and(|v|v.is_some())
                })||first.code!=last.code||self.fields[i..=j].iter().any(|f|f.code!=first.code){
                    return Err("표 또는 코드 블록 경계는 유지해야 합니다.".into());
                }
            }
            let left=if first.code{cut(&av,0,a).to_owned()}else{serialize(&fragment(&ar,0..a))};
            let right=if last.code{cut(&bv,b,bv.chars().count()).to_owned()}else{serialize(&fragment(&br,b..bv.chars().count()))};
            let inserted=if self.scenario||first.code{insert.to_owned()}else{escape(insert)};
            let (end,suffix)=if self.scenario{
                let line_end=|at:usize|text[at..].find(['\r','\n']).map(|n|at+n).unwrap_or(text.len());
                (line_end(last.span.end),&text[first.span.end..line_end(first.span.end)])
            }else{(last.span.end,"")};
            let mut out=text.to_owned();out.replace_range(first.span.start..end,&format!("{left}{inserted}{right}{suffix}"));out
        };
        self.clear_selection();self.active=None;self.fields.clear();self.goal_x=None;
        self.focus=Some(Focus{slot:first.slot,offset:a+len});
        Ok(next)
    }
    fn keyboard(&mut self,ui:&mut egui::Ui,text:&str)->Option<String>{
        // Use previous frame's actual text hit rectangles. Keep the native
        // single-field selection until a primary-button drag crosses a field.
        let (pressed,released,down,pos)=ui.input(|i|(i.pointer.button_pressed(egui::PointerButton::Primary),i.pointer.button_released(egui::PointerButton::Primary),i.pointer.primary_down(),i.pointer.interact_pos()));
        let hit=pos.and_then(|p|self.fields.iter().find(|f|f.hit_rect.contains(p)).map(|f|{
            let at=f.galley.cursor_from_pos(p-f.origin).ccursor.index.min(f.part.end-f.part.start);
            (Focus{slot:f.slot,offset:f.part.start+at},f.id,at)
        }));
        if pressed{
            self.clear_selection();self.mouse_crossed=false;self.mouse_anchor=hit.map(|(f,_,_)|f);
        }
        if (down||released)&&!pressed{
            if let (Some(anchor),Some((head,id,at)))=(self.mouse_anchor,hit){
                if anchor.slot!=head.slot||self.mouse_crossed{
                    self.mouse_crossed=true;self.selection_anchor=Some(anchor);self.selection_head=Some(head);
                    set_cursor(ui.ctx(),id,at,at);
                    self.goal_x=None;
                }
            }
        }
        if released{self.mouse_anchor=None;self.mouse_crossed=false;}
        if ui.input(|i|!i.focused||i.events.iter().any(|e|matches!(e,Event::Key{key:Key::Tab|Key::Escape,pressed:true,..}))){
            self.clear_selection();self.mouse_anchor=None;self.mouse_crossed=false;self.focus=None;
        }
        // The selection belongs to the document, not to a particular
        // TextEdit. egui can drop native focus when the active field crosses
        // a clipped page boundary. Keep the logical selection until an
        // explicit pointer interaction or external widget receives focus.
        let focused=ui.memory(|m|m.focused());
        let native_index=self.fields.iter().position(|f|Some(f.id)==focused);
        let logical_index=self.selection_head.and_then(|head|self.fields.iter().position(|f|f.slot==head.slot));
        // The logical endpoint is authoritative even when egui still reports
        // focus on the preceding field. Never navigate from its stale cursor.
        let index=logical_index.or(native_index)?;
        if logical_index.is_some(){
            if let Some(head)=self.selection_head{
                let f=&self.fields[index];
                let at=head.offset.saturating_sub(f.part.start).min(f.part.end-f.part.start);
                set_cursor(ui.ctx(),f.id,at,at);
            }
        }
        if ui.input_mut(|i|i.consume_key(Modifiers::COMMAND,Key::A)){
            if let (Some(first),Some(last))=(self.fields.first(),self.fields.last()){
                self.selection_anchor=Some(Focus{slot:first.slot,offset:first.part.start});
                self.selection_head=Some(Focus{slot:last.slot,offset:last.part.end});
                self.focus=self.selection_head;
                if let Some(target)=self.focus{
                    let at=target.offset.saturating_sub(last.part.start);
                    set_cursor(ui.ctx(),last.id,at,at);
                }
                ui.ctx().request_repaint();return None;
            }
        }
        if let Some((i,a,j,b))=self.selection_bounds().filter(|(i,a,j,b)|i!=j||a!=b){
            let mut replacement=None;
            let mut copied=false;
            ui.input_mut(|input|input.events.retain(|event|{
                match event{
                    Event::Copy=>{copied=true;false}
                    Event::Cut=>{copied=true;replacement=Some(String::new());false}
                    Event::Paste(s)|Event::Text(s)=>{replacement=Some(s.clone());false}
                    Event::Key{key:Key::Backspace|Key::Delete,pressed:true,modifiers,..} if *modifiers==Modifiers::NONE=>{
                        replacement=Some(String::new());false
                    }
                    _=>true
                }
            }));
            if copied{if let Some(s)=self.selection_text(){ui.ctx().copy_text(s);}}
            if let Some(insert)=replacement{
                match self.replace_selected(text,i,a,j,b,&insert){
                    Ok(next)=>{ui.ctx().request_repaint();return Some(next);}
                    Err(e)=>{self.edit_notice=Some(e);return None;}
                }
            }
        }
        let field=self.fields[index].clone();
        let cursor=if let Some(head)=self.selection_head.filter(|head|head.slot==field.slot){
            let at=head.offset.saturating_sub(field.part.start).min(field.part.end-field.part.start);
            let c=field.galley.from_ccursor(egui::text::CCursor::new(at));
            egui::text::CursorRange{primary:c,secondary:c}
        }else{field.selection.unwrap_or_else(||{
            let c=field.galley.end();
            egui::text::CursorRange{primary:c,secondary:c}
        })};
        if field.slot.cell.is_none(){
            let mut paste=None;
            ui.input_mut(|i|i.events.retain(|e|{
                if let Event::Paste(s)=e{if s.contains(['\r','\n']){paste=Some(s.clone());return false;}}true
            }));
            if let Some(paste)=paste{
                let a=field.part.start+cursor.primary.ccursor.index.min(cursor.secondary.ccursor.index);
                let b=field.part.start+cursor.primary.ccursor.index.max(cursor.secondary.ccursor.index);
                match self.replace_selected(text,index,a,index,b,&paste){
                    Ok(next)=>{ui.ctx().request_repaint();return Some(next);}
                    Err(e)=>{self.edit_notice=Some(e);return None;}
                }
            }
        }
        let mut pressed=Vec::new();
        ui.input_mut(|i|{
            i.events.retain(|event|{
                if let Event::Key{key,pressed:true,modifiers,repeat,..}=event{
                    let arrow=matches!(key,Key::ArrowUp|Key::ArrowDown|Key::ArrowLeft|Key::ArrowRight);
                    if (*modifiers==Modifiers::NONE && (arrow||matches!(key,Key::Insert|Key::Enter|Key::Backspace|Key::Delete))) || (*modifiers==Modifiers::SHIFT&&arrow){
                        if *key!=Key::Insert||!*repeat{pressed.push((*key,modifiers.shift,(*event).clone()));}
                        return false;
                    }
                }true
            });
        });
        let mut current=index;
        let mut cur=cursor.primary;
        let mut anchor=cursor.secondary;
        for (key,shift,event) in pressed{
            if key==Key::Insert{self.overwrite=!self.overwrite;continue;}
            let f=self.fields[current].clone();
            if matches!(key,Key::Backspace|Key::Delete){
                let at=cur.ccursor.index;
                let n=f.part.end-f.part.start;
                if at==anchor.ccursor.index && ((key==Key::Backspace&&at==0)||(key==Key::Delete&&at==n)){
                    let other=if key==Key::Backspace{current.checked_sub(1)}else{(current+1<self.fields.len()).then_some(current+1)};
                    if let Some(other)=other{
                        let g=&self.fields[other];
                        if f.slot.cell.is_none()&&g.slot.cell.is_none(){
                            let (i,a,j,b)=if key==Key::Backspace{(other,g.part.end,current,f.part.start)}else{(current,f.part.end,other,g.part.start)};
                            // At a wrap boundary in the same source paragraph,
                            // delete the adjacent grapheme rather than the break.
                            let (a,b)=if f.span==g.span{
                                let runs=self.runs(&text[f.span.clone()],f.code);let v=visible(&runs);
                                if key==Key::Backspace{(grapheme_step(&v,a,false),b)}else{(a,grapheme_step(&v,b,true))}
                            }else{(a,b)};
                            match self.replace_selected(text,i,a,j,b,""){
                                Ok(next)=>{ui.ctx().request_repaint();return Some(next);}
                                Err(e)=>{self.edit_notice=Some(e);continue;}
                            }
                        }
                    }
                }
                // Ordinary intra-field deletion uses egui's native behavior.
                ui.input_mut(|input|input.events.push(event));continue;
            }
            if key==Key::Enter{
                self.clear_selection();
                if f.slot.cell.is_some(){
                    // Enter in a table cell moves to the next editable cell,
                    // never injects a newline that breaks the pipe-table row.
                    if let Some(g)=self.fields.get(current+1){self.focus=Some(Focus{slot:g.slot,offset:g.part.start});}
                    continue;
                }
                if f.span.end>text.len()||!text.is_char_boundary(f.span.start)||!text.is_char_boundary(f.span.end){continue;}
                let a=f.part.start+cur.ccursor.index.min(anchor.ccursor.index);
                let b=f.part.start+cur.ccursor.index.max(anchor.ccursor.index);
                let (range,replacement,advance)=if self.scenario{
                    scenario_enter(text,f.span.clone(),a..b,f.prefix.as_deref().unwrap_or(""))
                }else{enter_edit(text,f.span.clone(),a..b,f.prefix.as_deref().unwrap_or(""),f.code)};
                let mut next=text.to_owned();next.replace_range(range,&replacement);
                self.focus=Some(Focus{slot:Slot{block:f.slot.block+advance,part:0,cell:None},offset:0});
                self.active=None;self.goal_x=None;
                self.fields.clear();
                ui.ctx().request_repaint();
                return Some(next);
            }
            let start=Focus{slot:f.slot,offset:f.part.start+anchor.ccursor.index};
            if shift&&self.selection_anchor.is_none(){self.selection_anchor=Some(start);}
            if !shift{
                if let Some((i,a,j,b))=self.selection_bounds(){
                    if i!=j||a!=b{
                        let (k,off)=if matches!(key,Key::ArrowLeft|Key::ArrowUp){(i,a)}else{(j,b)};
                        let g=&self.fields[k];
                        self.focus=Some(Focus{slot:g.slot,offset:off});
                        current=k;cur=g.galley.from_ccursor(egui::text::CCursor::new(off.saturating_sub(g.part.start)));anchor=cur;
                        self.clear_selection();continue;
                    }
                }
                self.clear_selection();
            }
            let moved=if !shift&&matches!(key,Key::ArrowLeft|Key::ArrowRight)&&cur.ccursor.index!=anchor.ccursor.index{
                let at=if key==Key::ArrowLeft{cur.ccursor.index.min(anchor.ccursor.index)}else{cur.ccursor.index.max(anchor.ccursor.index)};
                Some((current,at,None))
            }else{navigate(&self.fields,current,cur,key,self.goal_x)};
            if let Some((j,at,x))=moved{
                current=j;let g=&self.fields[j];
                cur=g.galley.from_ccursor(egui::text::CCursor::new(at));anchor=cur;
                self.goal_x=x;
                self.focus=Some(Focus{slot:g.slot,offset:g.part.start+at});
                if shift{self.selection_head=self.focus;}
            }
        }
        // Apply focus before widgets draw. This also permits typing immediately
        // after a boundary crossing, rather than losing the next key event.
        if let Some(target)=self.focus{
            if let Some(g)=self.fields.iter().find(|g|g.slot==target.slot){
                let at=target.offset.saturating_sub(g.part.start).min(g.part.end-g.part.start);
                set_cursor(ui.ctx(),g.id,at,at);
            }
        }
        None
    }
    pub fn draw_scenario(&mut self,ui:&mut egui::Ui,text:&str,settings:PageSettings)->Option<String>{self.scenario=true;self.draw(ui,text,settings)}
    pub fn draw(&mut self,ui:&mut egui::Ui,text:&str,settings:PageSettings)->Option<String>{
        if let Some(next)=self.keyboard(ui,text){return Some(next);}
        self.next_fields.clear();
        if let Some(message)=self.edit_notice.clone(){ui.horizontal(|ui|{ui.label(message);if ui.button("확인").clicked(){self.edit_notice=None;}});}

        self.prepare_font(ui);
        if let Some((range,value))=if self.hide_toolbar {None} else {self.toolbar(ui,text)} {let mut next=text.to_owned();next.replace_range(range,&value);self.active=None;self.fields.clear();self.clear_selection();ui.ctx().request_repaint();return Some(next);}
        let mut blocks=if self.scenario{
            let mut at=0;
            let mut rows:Vec<Block>=text.split_inclusive('\n').map(|s|{let range=at..at+s.len();at+=s.len();Block{range,kind:if s.trim().is_empty(){Kind::Blank}else{Kind::Paragraph}}}).collect();
            if rows.is_empty(){rows.push(Block{range:0..0,kind:Kind::Blank});}rows
        }else{document::blocks(text)};
        if text.ends_with('\n') {blocks.push(Block{range:text.len()..text.len(),kind:Kind::Blank});}
        let tables=table_rows(text,&blocks);
        let width=settings.width();
        let capacity=(settings.height()-12.0).max(40.0);
        let mut pieces=Vec::<Piece>::new();
        for (i,b) in blocks.iter().enumerate(){
            if let Some(row)=&tables[i]{
                if row.skip{continue;}
                let widths=column_widths(width,row.cells.len(),self.table_widths.get(&row.group));
                let parts:Vec<_>=row.cells.iter().enumerate().map(|(j,c)|{
                    if c.covered{return Vec::new();}
                    let runs=parse(&text[c.span.clone()]);
                    let cw:f32=widths[j..j+c.colspan].iter().sum();
                    self.split(ui,&runs,&self.font(false,0),row.header,cw-10.0,capacity-14.0)
                }).collect();
                let count=parts.iter().map(Vec::len).max().unwrap_or(1);
                for part in 0..count{
                    let mut ranges=Vec::new();let mut height=20.0_f32;
                    for p in &parts{
                        if let Some((range,h))=p.get(part){ranges.push(range.clone());height=height.max(*h);}
                        else{ranges.push(0..0);}
                    }
                    pieces.push(Piece{block:i,part,ranges,height:height+12.0});
                }
                continue;
            }
            if matches!(b.kind,Kind::Fence(_)|Kind::Rule){pieces.push(Piece{block:i,part:0,ranges:vec![0..0],height:22.0});continue;}
            let (span,prefix,heading,code)=self.body(text,b);
            let raw=&text[span];
            let runs=self.runs(raw,code);
            let font=self.font(code,heading);
            let content_width=if self.scenario{screenplay_geometry(width,&prefix,&visible(&runs)).1}else if matches!(b.kind,Kind::List|Kind::Quote){width-24.0}else{width};
            for (part,(range,h)) in self.split(ui,&runs,&font,heading>0&&!self.scenario,content_width-4.0,capacity-6.0).into_iter().enumerate(){
                pieces.push(Piece{block:i,part,ranges:vec![range],height:h+5.0});
            }
        }
        let mut pages=Vec::<Range<usize>>::new();let mut start=0;let mut height=0.0;
        for (i,p) in pieces.iter().enumerate(){if height+p.height>capacity&&i>start{pages.push(start..i);start=i;height=0.0;}height+=p.height;}
        pages.push(start..pieces.len());
        let mut change=None;
        egui::ScrollArea::both().show(ui,|ui|{
            for (page,r) in pages.iter().enumerate(){
                document::paper_with(ui,page+1,pages.len(),settings,|ui|{
                    ui.spacing_mut().item_spacing.y=0.0;
                    for index in r.clone(){
                        let piece=&pieces[index];let i=piece.block;
                        let b=&blocks[i];let id=egui::Id::new(("rich-doc",self.scenario,self.session,i,piece.part));
                        let (rect,_)=ui.allocate_exact_size(egui::vec2(width,piece.height),egui::Sense::hover());
                        if let Some(row)=&tables[i]{
                            let widths=column_widths(width,row.cells.len(),self.table_widths.get(&row.group));
                            let mut x=rect.left();
                            for (j,c) in row.cells.iter().enumerate(){
                                let start=x;x+=widths[j];
                                if c.covered{continue;}
                                let cw:f32=widths[j..j+c.colspan].iter().sum();
                                let cell=egui::Rect::from_min_size(egui::pos2(start,rect.top()),egui::vec2(cw,rect.height()));
                                let fill=if row.header{ui.visuals().faint_bg_color}else{Color32::TRANSPARENT};
                                ui.painter().rect_filled(cell,0.0,fill);
                                ui.painter().rect_stroke(cell,0.0,egui::Stroke::new(0.7_f32,ui.visuals().widgets.noninteractive.bg_stroke.color),egui::StrokeKind::Inside);
                                let inner=cell.shrink2(egui::vec2(5.0,5.0));
                                let mut child=ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
                                child.set_clip_rect(inner.intersect(ui.clip_rect()));
                                if piece.part>0&&piece.ranges[j].is_empty(){continue;}
                                if let Some(v)=self.field(&mut child,text,c.span.clone(),piece.ranges[j].clone(),id.with(j),Slot{block:i,part:piece.part,cell:Some(j)},self.font(false,0),row.header,false,None,inner.width(),c.align,true){change=Some(v);}
                            }
                            if row.header&&piece.part==0&&widths.len()>1{
                                let mut at=rect.left();
                                for j in 0..widths.len()-1{
                                    at+=widths[j];
                                    if row.cells[j+1].covered{continue;}
                                    let handle=egui::Rect::from_center_size(egui::pos2(at,rect.center().y),egui::vec2(8.0,rect.height()));
                                    let drag=ui.interact(handle,id.with(("resize",j)),egui::Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                                    if drag.dragged(){
                                        let mut sizes=widths.clone();
                                        let min=(width/widths.len() as f32*0.35).max(10.0);
                                        let delta=ui.input(|i|i.pointer.delta().x);
                                        let lo=min-sizes[j];let hi=sizes[j+1]-min;
                                        if lo<=hi{
                                            let delta=delta.clamp(lo,hi);sizes[j]+=delta;sizes[j+1]-=delta;
                                            self.table_widths.insert(row.group,sizes.iter().map(|w|w/width).collect());
                                            ui.ctx().request_repaint();
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                        if let Kind::Fence(lang)=&b.kind{
                            ui.painter().text(rect.left_top(),egui::Align2::LEFT_TOP,format!("Code · {lang}"),FontId::monospace(12.0),ui.visuals().weak_text_color());continue;
                        }
                        if matches!(b.kind,Kind::Rule){ui.painter().hline(rect.x_range(),rect.center().y,ui.visuals().widgets.noninteractive.bg_stroke);continue;}
                        let (span,prefix,heading,code)=self.body(text,b);
                        let font=self.font(code,heading);
                        let label=if matches!(b.kind,Kind::List){if prefix.trim_start().starts_with(['-','*','+']){"•".to_owned()}else{prefix.trim().to_owned()}}else if matches!(b.kind,Kind::Quote){"│".into()}else{String::new()};
                        let (indent,field_width,align)=if self.scenario{screenplay_geometry(width,&prefix,&visible(&self.runs(&text[span.clone()],code)))}else{(0.0,width,egui::Align::Min)};
                        let inner=if self.scenario{egui::Rect::from_min_size(rect.min+egui::vec2(indent,0.0),egui::vec2(field_width,rect.height()))}else if !label.is_empty(){
                            if piece.part==0{ui.painter().text(rect.left_top(),egui::Align2::LEFT_TOP,label,font.clone(),ui.visuals().text_color());}
                            egui::Rect::from_min_max(rect.min+egui::vec2(24.0,0.0),rect.max)
                        }else{rect};
                        if code{ui.painter().rect_filled(inner,0.0,ui.visuals().faint_bg_color);}
                        let mut child=ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
                        child.set_clip_rect(inner.intersect(ui.clip_rect()));
                        if let Some(v)=self.field(&mut child,text,span,piece.ranges[0].clone(),id,Slot{block:i,part:piece.part,cell:None},font,heading>0&&!self.scenario,code,Some(prefix),inner.width(),align,false){change=Some(v);}
                    }
                });
            }
        });
        self.fields=std::mem::take(&mut self.next_fields);
        // Retain the document selection's active endpoint after widgets have
        // processed the frame, including an endpoint below the viewport.
        if let Some(head)=self.selection_head{
            if let Some(f)=self.fields.iter().find(|f|f.slot==head.slot){
                let at=head.offset.saturating_sub(f.part.start).min(f.part.end-f.part.start);
                set_cursor(ui.ctx(),f.id,at,at);
            }
        }
        if self.scenario && change.is_none(){self.apply_source_jump(ui.ctx(),text);}
        if let Some((range,value))=change{
            let delta=value.len() as isize-(range.end-range.start) as isize;
            let shift=|n:usize| n.saturating_add_signed(delta);
            for f in &mut self.fields{
                if f.span==range{f.span.end=shift(f.span.end);}
                else if f.span.start>=range.end {f.span=shift(f.span.start)..shift(f.span.end);}
            }
            let mut next=text.to_owned();next.replace_range(range,&value);
            ui.ctx().request_repaint();
            return Some(next);
        }
        if !self.hide_toolbar && ui.button("문단 추가").clicked(){
            let mut next=text.to_owned();if !next.ends_with('\n')&&!next.is_empty(){next.push('\n');}next.push('\n');return Some(next);
        }
        None
    }
}
fn measure(ui:&egui::Ui,s:&str,font:FontId,width:f32)->f32{
    ui.fonts(|f|f.layout_job(egui::text::LayoutJob::simple(if s.is_empty(){" ".into()}else{s.into()},font,ui.visuals().text_color(),width.max(8.0))).size().y)
}
fn body(text:&str,b:&Block)->(Range<usize>,String,usize,bool){
    let line=text[b.range.clone()].trim_end_matches(['\r','\n']);
    let bom=if line.starts_with('\u{feff}') {3}else{0};
    let s=&line[bom..];let trimmed=s.trim_start();let lead=s.len()-trimmed.len();
    let (n,h,code)=match b.kind{
        Kind::Heading(h)=>(lead+h+1,h,false),
        Kind::List=>(lead+trimmed.find(' ').map(|n|n+1).unwrap_or(0),0,false),
        Kind::Quote=>(lead+2,0,false),
        Kind::Code(_)=>(0,0,true),
        _=>(0,0,false),
    };
    let n=(bom+n).min(line.len());
    (b.range.start+n..b.range.start+line.len(),line[..n].to_owned(),h,code)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn screenplay_layout_geometry(){
        assert_eq!(screenplay_geometry(400.0,"# ","INT. 역 - 밤"),(0.0,400.0,egui::Align::Min));
        let (x,w,align)=screenplay_geometry(400.0,"@@ ","기다렸어?");
        assert!((x-72.0).abs()<0.01&&(w-256.0).abs()<0.01);
        assert_eq!(align,egui::Align::Min);
        assert_eq!(screenplay_geometry(400.0,"@@ ","민준:").2,egui::Align::Center);
        assert!(screenplay_geometry(400.0,"@@ ","(잠시 침묵)").0>x);
        assert_eq!(screenplay_geometry(400.0,"","CUT TO:").2,egui::Align::Max);
    }
    #[test]
    fn screenplay_uses_uniform_twelve_point_type(){
        let mut state=State::default();state.scenario=true;
        assert_eq!(state.font(false,0).size,12.0);
        assert_eq!(state.font(false,2).size,12.0);
    }
    #[test]
    fn scenario_adapter_preserves_wrappers_and_object_identity(){
        let s="@@ [[장소:서울역]]으로 가자 @@\r\n";
        let b=Block{range:0..s.len(),kind:Kind::Paragraph};
        let (span,prefix,_,_)=scenario_body(s,&b);
        let runs=scenario_runs(&s[span.clone()]);
        assert_eq!(visible(&runs),"서울역으로 가자");
        assert_eq!(serialize(&runs),"[[장소:서울역]]으로 가자");
        let next=serialize(&edited(&runs,"서울역으로 간다"));
        assert_eq!(next,"[[장소:서울역]]으로 간다");
        let (r,v,_)=scenario_enter(s,span,5..5,&prefix);
        let mut out=s.to_owned();out.replace_range(r,&v);
        assert_eq!(out,"@@ [[장소:서울역]]으로 @@\r\n@@  가자 @@\r\n");
        let parsed:Vec<_>=out.lines().map(parse_line).collect();
        assert!(parsed.iter().all(|p|p.kind==ElementKind::Dialogue));
        assert_eq!(parsed[0].explicit_objects[0].object_type,"location");
        assert_eq!(visible_to_source(&runs,0), "[[장소:".len());
    }
    #[test]
    fn heading_enter_and_paragraph_split_preserve_markdown(){
        let s="# **제목**\r\n다음\r\n";
        let b=document::blocks(s);let (span,prefix,_,code)=body(s,&b[0]);
        let (range,value,advance)=enter_edit(s,span,2..2,&prefix,code);
        let mut actual=s.to_owned();actual.replace_range(range,&value);
        assert_eq!(actual,"# **제목**\r\n\r\n다음\r\n");assert_eq!(advance,1);
        let s="**가나다라**";
        let (range,value,advance)=enter_edit(s,0..s.len(),2..2,"",false);
        let mut actual=s.to_owned();actual.replace_range(range,&value);
        assert_eq!(actual,"**가나**\n\n**다라**");assert_eq!(advance,2);
        let s="1. 항목";
        let (range,value,advance)=enter_edit(s,3..s.len(),2..2,"1. ",false);
        let mut actual=s.to_owned();actual.replace_range(range,&value);
        assert_eq!(actual,"1. 항목\n2. \n");assert_eq!(advance,1);
        assert_eq!(grapheme_step("가👩‍💻나",1,true),4);
        assert_eq!(grapheme_step("가👩‍💻나",4,false),1);
    }
    #[test]
    fn document_select_all_and_multiline_paste_keep_scenario_wrappers(){
        for scenario in [false,true]{
            let ctx=egui::Context::default();let mut state=State::default();
            let mut text=if scenario{"@@ 가나다 @@\n## 다음 ##".to_owned()}else{"가나다\n다음".to_owned()};
            let mut t=0.0;
            let mut frame=|s:&mut State,text:&mut String,events:Vec<Event>|{
                t+=0.1;
                let _=ctx.run(egui::RawInput{time:Some(t),events,focused:true,
                    screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,800.0))),..Default::default()},|ctx|{
                    s.filter_input(ctx);
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let next=if scenario{s.draw_scenario(ui,text,PageSettings::default())}else{s.draw(ui,text,PageSettings::default())};
                        if let Some(next)=next{*text=next;}
                    });
                });
            };
            frame(&mut state,&mut text,vec![]);
            set_cursor(&ctx,state.fields[0].id,0,0);frame(&mut state,&mut text,vec![]);
            frame(&mut state,&mut text,vec![Event::Key{key:Key::A,physical_key:Some(Key::A),pressed:true,repeat:false,modifiers:Modifiers::COMMAND}]);
            assert_eq!(state.selection_text().as_deref(),Some("가나다\n다음"));
            frame(&mut state,&mut text,vec![Event::Paste("첫째\n둘째".into())]);
            frame(&mut state,&mut text,vec![]);
            assert_eq!(text,if scenario{"@@ 첫째 @@\n@@ 둘째 @@"}else{"첫째\n\n둘째"});
        }
    }
    #[test]
    fn both_modes_select_and_merge_across_paragraphs(){
        for scenario in [false,true]{
            let ctx=egui::Context::default();let mut state=State::default();
            let original=if scenario{"@@ 가나 @@\n## 다라 ##"}else{"가나\n다라"};
            let expected=if scenario{"@@ 가X라 @@"}else{"가X라"};
            let merged=if scenario{"@@ 가나다라 @@"}else{"가나다라"};
            let mut text=original.to_owned();let mut time=0.0;
            let mut frame=|state:&mut State,text:&mut String,events:Vec<Event>|{
                time+=0.1;
                let _=ctx.run(egui::RawInput{time:Some(time),events,focused:true,
                    screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,800.0))),..Default::default()},|ctx|{
                    state.filter_input(ctx);
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let next=if scenario{state.draw_scenario(ui,text,PageSettings::default())}else{state.draw(ui,text,PageSettings::default())};
                        if let Some(next)=next{*text=next;}
                    });
                });
            };
            let key=|key,modifiers|Event::Key{key,physical_key:Some(key),pressed:true,repeat:false,modifiers};
            frame(&mut state,&mut text,vec![]);
            set_cursor(&ctx,state.fields[0].id,1,1);frame(&mut state,&mut text,vec![]);
            for expected_selection in ["나","나\n","나\n다"]{
                frame(&mut state,&mut text,vec![key(Key::ArrowRight,Modifiers::SHIFT)]);
                assert_eq!(state.selection_text().as_deref(),Some(expected_selection),"scenario={scenario}, head={:?}, anchor={:?}, focused={:?}",state.selection_head,state.selection_anchor,ctx.memory(|m|m.focused()));
            }
            frame(&mut state,&mut text,vec![key(Key::ArrowLeft,Modifiers::SHIFT)]);
            assert_eq!(state.selection_text().as_deref(),Some("나\n"));
            frame(&mut state,&mut text,vec![key(Key::ArrowRight,Modifiers::SHIFT)]);
            assert_eq!(state.selection_text().as_deref(),Some("나\n다"));
            frame(&mut state,&mut text,vec![Event::Text("X".into())]);
            frame(&mut state,&mut text,vec![]);
            assert_eq!(text,expected,"selection replacement: notice={:?}, focus={:?}",state.edit_notice,ctx.memory(|m|m.focused()));
            state.invalidate();text=original.to_owned();frame(&mut state,&mut text,vec![]);
            set_cursor(&ctx,state.fields[1].id,0,0);frame(&mut state,&mut text,vec![]);
            frame(&mut state,&mut text,vec![key(Key::Backspace,Modifiers::NONE)]);
            frame(&mut state,&mut text,vec![]);
            assert_eq!(text,merged);
            state.invalidate();text=original.to_owned();frame(&mut state,&mut text,vec![]);
            set_cursor(&ctx,state.fields[0].id,2,2);frame(&mut state,&mut text,vec![]);
            frame(&mut state,&mut text,vec![key(Key::Delete,Modifiers::NONE)]);
            frame(&mut state,&mut text,vec![]);
            assert_eq!(text,merged);
        }
    }
    #[test]
    fn visual_keyboard_crosses_rows_and_preserves_table_column(){
        let ctx=egui::Context::default();let mut state=State::default();
        let s="# 제목\n본문\n| A | B |\n| --- | --- |\n| 값1 | 값2 |\n마지막\n";
        let mut text=s.to_owned();
        let mut time=0.0;
        let mut frame=|state:&mut State,text:&mut String,events:Vec<Event>|{
            time+=0.1;
            let _=ctx.run(egui::RawInput{time:Some(time),events,focused:true,
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,800.0))),..Default::default()},|ctx|{
                state.filter_input(ctx);
                egui::CentralPanel::default().show(ctx,|ui|{
                    if let Some(next)=state.draw(ui,text,PageSettings::default()){*text=next;}
                });
            });
        };
        let key=|key|Event::Key{key,physical_key:Some(key),pressed:true,repeat:false,modifiers:Modifiers::NONE};
        frame(&mut state,&mut text,vec![]);
        let first=state.fields[0].id;set_cursor(&ctx,first,2,2);
        frame(&mut state,&mut text,vec![]);
        frame(&mut state,&mut text,vec![key(Key::ArrowDown)]);
        assert!(ctx.memory(|m|m.has_focus(state.fields.iter().find(|f|f.slot.block==1).unwrap().id)));
        let header=state.fields.iter().find(|f|f.slot.block==2&&f.slot.cell==Some(1)).unwrap().id;
        set_cursor(&ctx,header,0,0);frame(&mut state,&mut text,vec![]);
        frame(&mut state,&mut text,vec![key(Key::ArrowDown)]);
        let cell=state.fields.iter().find(|f|f.slot.block==4&&f.slot.cell==Some(1)).unwrap();
        assert!(ctx.memory(|m|m.has_focus(cell.id)));
        frame(&mut state,&mut text,vec![key(Key::Insert)]);
        assert!(state.overwrite);
        frame(&mut state,&mut text,vec![Event::Text("X".into())]);
        assert!(text.contains("| 값1 | X2 |"),"{text}");
        let heading=state.fields.iter().find(|f|f.slot.block==0).unwrap().id;
        set_cursor(&ctx,heading,2,2);frame(&mut state,&mut text,vec![]);
        frame(&mut state,&mut text,vec![key(Key::Enter)]);
        frame(&mut state,&mut text,vec![]);
        assert!(text.starts_with("# 제목\n\n본문"),"{text}");
        let blank=state.fields.iter().find(|f|f.slot.block==1).unwrap().id;
        assert!(ctx.memory(|m|m.has_focus(blank)));
    }
    #[test]
    fn visible_edits_keep_markup_and_unicode(){
        let r=parse("**한글** and [문서](https://example.org) \x60x\x60");
        assert_eq!(visible(&r),"한글 and 문서 x");
        assert_eq!(serialize(&r),"**한글** and [문서](https://example.org) \x60x\x60");
        let r=edited(&r,"한😀글 and 문서 x");
        assert_eq!(serialize(&r),"**한😀글** and [문서](https://example.org) \x60x\x60");
        let r=styled(&parse("한글 문서"),0..2,Mark::Bold);
        assert_eq!(serialize(&r),"**한글** 문서");
    }
    #[test]
    fn visual_layout_handles_long_cells_and_paragraphs(){
        let text=format!("# 제목\n| 이름 | 값 |\n| --- | ---: |\n| {} | **100** |\n{}", "한글 ".repeat(1800),"문단 ".repeat(1600));
        let ctx=egui::Context::default();
        let mut state=State::default();
        let _=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,800.0))),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                assert!(state.draw(ui,&text,PageSettings{top:35.0,bottom:35.0,left:35.0,right:35.0}).is_none());
            });
        });
    }
    #[test]
    fn horizontal_merge_split_keeps_source_and_uses_real_span(){
        let s="| 이름 | 값 | 상태 |\n| --- | --- | --- |\n| A\\|B | 100 | 완료 |\n";
        let blocks=document::blocks(s);let tables=table_rows(s,&blocks);
        let (range,value)=table_edit(s,&blocks,&tables,2,0,TableAction::MergeRight).unwrap();
        let mut merged=s.to_owned();merged.replace_range(range,&value);
        let blocks=document::blocks(&merged);let tables=table_rows(&merged,&blocks);
        let row=tables[2].as_ref().unwrap();
        assert_eq!(row.cells[0].colspan,2);assert!(row.cells[1].covered);
        assert_eq!(table_text(&merged[row.cells[0].span.clone()]),"A|B 100");
        assert!(table_edit(&merged,&blocks,&tables,2,0,TableAction::ColumnAfter).is_none());
        let (range,value)=table_edit(&merged,&blocks,&tables,2,0,TableAction::Split).unwrap();
        merged.replace_range(range,&value);
        assert!(!merged.contains("repo-colspan"));assert!(merged.contains("A\\|B 100"));
    }
    #[test]
    fn table_structure_actions_preserve_alignment_and_escaped_content(){
        let s="| 이름 | 값 |\n| :--- | ---: |\n| A\\|B | 100 |\n";
        let apply=|text:&str,block,col,action|{
            let blocks=document::blocks(text);let tables=table_rows(text,&blocks);
            let (r,v)=table_edit(text,&blocks,&tables,block,col,action).unwrap();
            let mut next=text.to_owned();next.replace_range(r,&v);next
        };
        let s=apply(s,2,0,TableAction::RowAfter);
        let s=apply(&s,2,0,TableAction::ColumnAfter);
        assert!(s.contains("| --- | --- | ---: |"));
        assert!(s.contains("A\\|B"));
        let s=apply(&s,3,1,TableAction::DeleteRow);
        let s=apply(&s,2,1,TableAction::DeleteColumn);
        assert_eq!(s,"| 이름 | 값 |\n| --- | ---: |\n| A\\|B | 100 |\n");
        assert_eq!(column_widths(300.0,2,Some(&vec![1.0,2.0])),vec![100.0,200.0]);
    }
    #[test]
    fn tables_group_rows_and_retain_escaped_pipes(){
        let s="이전\n| 이름 | 값 |\n| :--- | ---: |\n| A\\|B | 100 |\n| 긴 셀 | 200 |\n다음\n";
        let b=document::blocks(s);let t=table_rows(s,&b);
        assert!(t[1].as_ref().unwrap().header);assert!(t[2].as_ref().unwrap().skip);
        let row=t[3].as_ref().unwrap();assert_eq!(row.cells.len(),2);
        assert_eq!(&s[row.cells[0].span.clone()],"A\\|B");
        assert_eq!(row.cells[1].align,egui::Align::Max);assert!(t[5].is_none());
    }
}

