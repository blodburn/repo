//! Direct visual Markdown text and table-cell editing.
//! Unchanged source is kept byte-for-byte. Only edited spans are encoded.
use crate::document::{self,Block,Kind,PageSettings};
use eframe::egui::{self,Color32,FontId,FontFamily,TextEdit,RichText};
use std::ops::Range;

#[derive(Clone,Debug,PartialEq,Eq)]
enum Mark{Plain,Bold,Italic,Strike,Code,Link(String)}
#[derive(Clone,Debug)]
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
fn visible(runs:&[Run])->String{runs.iter().map(|r|r.visible.as_str()).collect()}
fn serialize(runs:&[Run])->String{runs.iter().map(|r|r.raw.as_str()).collect()}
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
struct Cell{span:Range<usize>,align:egui::Align}
#[derive(Clone,Debug)]
struct TableRow{cells:Vec<Cell>,header:bool,skip:bool}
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
fn table_rows(text:&str,blocks:&[Block])->Vec<Option<TableRow>>{
    let mut out=vec![None;blocks.len()];let mut i=0;
    let line=|n:usize|text[blocks[n].range.clone()].trim_end_matches(['\r','\n']);
    let allowed=|n:usize|!matches!(blocks[n].kind,Kind::Code(_)|Kind::Fence(_)|Kind::Blank);
    while i+1<blocks.len(){
        if !allowed(i)||!allowed(i+1){i+=1;continue;}
        let head=split_cells(line(i));let sep=split_cells(line(i+1));
        let alignments:Option<Vec<_>>=sep.iter().map(|s|align(&line(i+1)[s.clone()])).collect();
        let Some(al)=alignments.filter(|a|!a.is_empty()&&a.len()==head.len())else{i+=1;continue;};
        let row=|n:usize,parts:Vec<Range<usize>>,header:bool|{
            let offset=blocks[n].range.start;
            TableRow{cells:parts.into_iter().zip(al.iter()).map(|(r,a)|Cell{span:offset+r.start..offset+r.end,align:*a}).collect(),header,skip:false}
        };
        out[i]=Some(row(i,head,true));out[i+1]=Some(TableRow{cells:Vec::new(),header:false,skip:true});i+=2;
        while i<blocks.len()&&allowed(i){
            let parts=split_cells(line(i));if parts.len()!=al.len(){break;}
            out[i]=Some(row(i,parts,false));i+=1;
        }
    }out
}

#[derive(Clone,Debug)]
struct Field{span:Range<usize>,prefix:Option<String>,raw_code:bool,selection:Range<usize>}
#[derive(Default)]
pub struct State{active:Option<Field>,font:usize,size:Option<f32>,session:u64}
impl State{
    fn font(&self,code:bool,heading:usize)->FontId{
        let size=self.size.unwrap_or(15.0)+if heading>0{(7.0-heading as f32).max(1.0)*1.7}else{0.0};
        let family=if code||self.font==1{FontFamily::Monospace}else if self.font==2{FontFamily::Name("repo-serif".into())}else{FontFamily::Proportional};
        FontId::new(size,family)
    }
    fn job(&self,ui:&egui::Ui,runs:&[Run],font:&FontId,header:bool)->egui::text::LayoutJob{
        let mut job=egui::text::LayoutJob::default();
        for r in runs{
            let mut fmt=egui::TextFormat{font_id:font.clone(),color:ui.visuals().text_color(),..Default::default()};
            if header||r.mark==Mark::Bold{fmt.font_id.size+=0.7;fmt.color=ui.visuals().strong_text_color();}
            match &r.mark{
                Mark::Italic=>fmt.italics=true,
                Mark::Strike=>fmt.strikethrough=egui::Stroke::new(1.0_f32,fmt.color),
                Mark::Code=>{fmt.font_id.family=FontFamily::Monospace;fmt.background=ui.visuals().faint_bg_color;}
                Mark::Link(_)=>{fmt.color=ui.visuals().hyperlink_color;fmt.underline=egui::Stroke::new(1.0_f32,fmt.color);}
                _=>{}
            }job.append(&r.visible,0.0,fmt);
        }job
    }
    fn field(&mut self,ui:&mut egui::Ui,text:&str,span:Range<usize>,id:egui::Id,font:FontId,header:bool,raw_code:bool,prefix:Option<String>,width:f32,alignment:egui::Align,cell:bool)->Option<(Range<usize>,String)>{
        let raw=&text[span.clone()];
        let runs=if raw_code{vec![Run{visible:raw.into(),raw:raw.into(),mark:Mark::Plain}]}else{parse(raw)};
        let mut value=visible(&runs);
        let mut layouter=|ui:&egui::Ui,new:&str,w:f32|{
            let mut job=if raw_code{document::code_layout(ui,new,"text")}else{self.job(ui,&edited(&runs,new),&font,header)};
            job.wrap.max_width=w;
            ui.fonts(|fonts|fonts.layout_job(job))
        };
        let output=TextEdit::multiline(&mut value).id(id).font(font.clone()).frame(false)
            .margin(egui::Margin::same(0)).desired_rows(1).desired_width(width.max(8.0))
            .horizontal_align(alignment).layouter(&mut layouter).show(ui);
        if output.response.has_focus(){
            let selection=output.cursor_range.map(|r|r.as_sorted_char_range()).unwrap_or(0..0);
            self.active=Some(Field{span:span.clone(),prefix,raw_code,selection});
        }
        if output.response.changed(){
            if cell{value=value.replace('\r',"").replace('\n',"<br>");}
            let new=if raw_code{value}else{serialize(&edited(&runs,&value))};
            if let Some(active)=&mut self.active{active.span.end=span.start+new.len();}
            Some((span,new))
        }else{None}
    }
    fn toolbar(&mut self,ui:&mut egui::Ui,text:&str)->Option<(Range<usize>,String)>{
        let mut op=None;
        ui.horizontal_wrapped(|ui|{
            egui::ComboBox::from_id_salt("md-font").selected_text(["기본 고딕","고정폭","명조"][self.font]).show_ui(ui,|ui|{
                ui.selectable_value(&mut self.font,0,"기본 고딕");ui.selectable_value(&mut self.font,1,"고정폭");ui.selectable_value(&mut self.font,2,"명조");
            });
            let mut size=self.size.unwrap_or(15.0);
            if ui.add(egui::DragValue::new(&mut size).range(9.0..=28.0).suffix(" pt")).changed(){self.size=Some(size);}
            ui.separator();
            for (label,mark) in [("B",Mark::Bold),("I",Mark::Italic),("S",Mark::Strike),("Code",Mark::Code)]{
                if ui.button(label).clicked(){op=Some(mark);}
            }
        });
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
    pub fn draw(&mut self,ui:&mut egui::Ui,text:&str,settings:PageSettings)->Option<String>{
        if let Some((range,value))=self.toolbar(ui,text){let mut next=text.to_owned();next.replace_range(range,&value);self.active=None;return Some(next);}
        let blocks=document::blocks(text);
        let tables=table_rows(text,&blocks);
        let width=settings.width();
        let mut metrics=Vec::new();
        for (i,b) in blocks.iter().enumerate(){
            if let Some(row)=&tables[i]{
                if row.skip{metrics.push(0.0);continue;}
                let cw=width/row.cells.len().max(1) as f32;
                let height=row.cells.iter().map(|c|measure(ui,&visible(&parse(&text[c.span.clone()])),self.font(false,0),cw-12.0)).fold(22.0_f32,f32::max)+12.0;
                metrics.push(height);continue;
            }
            let (span,_,heading,code)=body(text,b);
            let s=if code{text[span].to_owned()}else{visible(&parse(&text[span]))};
            metrics.push(if matches!(b.kind,Kind::Fence(_)|Kind::Rule){22.0}else{measure(ui,&s,self.font(code,heading),width-20.0)+5.0});
        }
        let mut pages=Vec::<Range<usize>>::new();let mut start=0;let mut height=0.0;
        for (i,h) in metrics.iter().enumerate(){if height+*h>settings.height()-10.0&&i>start{pages.push(start..i);start=i;height=0.0;}height+=*h;}
        pages.push(start..blocks.len());
        let mut change=None;
        egui::ScrollArea::both().show(ui,|ui|{
            for (page,r) in pages.iter().enumerate(){
                document::paper_with(ui,page+1,pages.len(),settings,|ui|{
                    ui.spacing_mut().item_spacing.y=0.0;
                    for i in r.clone(){
                        let b=&blocks[i];let id=egui::Id::new(("rich-md",self.session,i));
                        if let Some(row)=&tables[i]{
                            if row.skip{continue;}
                            let cw=width/row.cells.len().max(1) as f32;
                            let (rect,_)=ui.allocate_exact_size(egui::vec2(width,metrics[i]),egui::Sense::hover());
                            for (j,c) in row.cells.iter().enumerate(){
                                let cell=egui::Rect::from_min_size(rect.min+egui::vec2(cw*j as f32,0.0),egui::vec2(cw,rect.height()));
                                let fill=if row.header{ui.visuals().faint_bg_color}else{Color32::TRANSPARENT};
                                ui.painter().rect_filled(cell,0.0,fill);
                                ui.painter().rect_stroke(cell,0.0,egui::Stroke::new(0.7_f32,ui.visuals().widgets.noninteractive.bg_stroke.color),egui::StrokeKind::Inside);
                                let inner=cell.shrink2(egui::vec2(5.0,5.0));
                                let mut child=ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
                                child.set_clip_rect(inner.intersect(ui.clip_rect()));
                                if let Some(v)=self.field(&mut child,text,c.span.clone(),id.with(j),self.font(false,0),row.header,false,None,inner.width(),c.align,true){change=Some(v);}
                            }
                            continue;
                        }
                        if let Kind::Fence(lang)=&b.kind{ui.label(RichText::new(format!("Code · {lang}")).monospace().weak());continue;}
                        if matches!(b.kind,Kind::Rule){ui.separator();continue;}
                        let (span,prefix,heading,code)=body(text,b);
                        let font=self.font(code,heading);
                        let label=if matches!(b.kind,Kind::List){if prefix.starts_with("-")||prefix.starts_with("*")||prefix.starts_with("+"){"•".to_owned()}else{prefix.trim().to_owned()}}else if matches!(b.kind,Kind::Quote){"│".into()}else{String::new()};
                        ui.horizontal(|ui|{
                            if !label.is_empty(){ui.label(label);}
                            let w=ui.available_width();
                            if let Some(v)=self.field(ui,text,span,id,font,heading>0,code,Some(prefix),w,egui::Align::Min,false){change=Some(v);}
                        });
                        ui.add_space(5.0);
                    }
                });
            }
        });
        if let Some((range,value))=change{
            let mut next=text.to_owned();next.replace_range(range,&value);return Some(next);
        }
        if ui.button("문단 추가").clicked(){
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
    fn tables_group_rows_and_retain_escaped_pipes(){
        let s="이전\n| 이름 | 값 |\n| :--- | ---: |\n| A\\|B | 100 |\n| 긴 셀 | 200 |\n다음\n";
        let b=document::blocks(s);let t=table_rows(s,&b);
        assert!(t[1].as_ref().unwrap().header);assert!(t[2].as_ref().unwrap().skip);
        let row=t[3].as_ref().unwrap();assert_eq!(row.cells.len(),2);
        assert_eq!(&s[row.cells[0].span.clone()],"A\\|B");
        assert_eq!(row.cells[1].align,egui::Align::Max);assert!(t[5].is_none());
    }
}
