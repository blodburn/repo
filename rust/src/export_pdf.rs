//! Searchable Korean manuscript PDF with real A4 pagination.
//! Uses a predefined Adobe-Korea1 CID font. Font substitution is required
//! on readers without this font; this is not an embedded-font/PDF-A exporter.
use std::collections::BTreeSet;
use std::fmt::Write;
use repo_core::syntax::{parse_line, ElementKind};

const COLUMNS: usize = 37; // 37 * 12 pt <= 451 pt printable width
const ROWS: usize = 44; // 44 rows at 16 pt; bottom margin stays >= 72 pt

fn hex_char(ch: char) -> String {
    let mut units = [0u16; 2];
    ch.encode_utf16(&mut units).iter().map(|u| format!("{u:04X}")).collect::<Vec<_>>().join("")
}

fn wrap_line(line: &str, rows: &mut Vec<String>) {
    // Full-em conservative wrapping; do not split a UTF-16 surrogate pair.
    let line = line.replace('\t', "    ");
    if line.is_empty() {
        rows.push(String::new());
        return;
    }
    let mut row = String::new();
    let mut count = 0;
    for ch in line.chars().filter(|c| !c.is_control()) {
        if count == COLUMNS {
            rows.push(std::mem::take(&mut row));
            count = 0;
        }
        row.push(ch);
        count += 1;
    }
    rows.push(row);
}

fn unicode_cmap(chars: &BTreeSet<char>) -> Vec<u8> {
    let mut cmap = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /RepoUnicode def\n/CMapType 2 def\n3 begincodespacerange\n<0000> <D7FF>\n<D800DC00> <DBFFDFFF>\n<E000> <FFFF>\nendcodespacerange\n");
    let codes: Vec<String> = chars.iter().copied().map(hex_char).collect();
    for block in codes.chunks(100) {
        writeln!(cmap, "{} beginbfchar", block.len()).unwrap();
        for code in block {
            writeln!(cmap, "<{code}> <{code}>").unwrap();
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    cmap.into_bytes()
}

fn stream(bytes: &[u8]) -> Vec<u8> {
    let mut result = format!("<< /Length {} >>\nstream\n", bytes.len()).into_bytes();
    result.extend_from_slice(bytes);
    result.extend_from_slice(b"\nendstream");
    result
}

pub fn generate_pdf(manuscript: &str, title: &str) -> Vec<u8> {
    let mut rows = Vec::new();
    if !title.is_empty() {
        for line in title.lines() { wrap_line(line, &mut rows); }
        rows.push(String::new());
    }
    for line in manuscript.lines() {
        let parsed = parse_line(line);
        if parsed.kind == ElementKind::Note { continue; }
        let prefix = match parsed.kind {
            ElementKind::Scene => "[SCENE] ",
            ElementKind::Dialogue => "    ",
            ElementKind::Narration => "  (Narration) ",
            _ => "",
        };
        wrap_line(&format!("{prefix}{}", parsed.content), &mut rows);
    }
    if rows.is_empty() { rows.push(String::new()); }
    let chars = rows.iter().flat_map(|row| row.chars()).collect::<BTreeSet<_>>();
    let pages: Vec<&[String]> = rows.chunks(ROWS).collect();

    // Object IDs 1..6: catalog, pages, Type0, CIDFont, descriptor, ToUnicode.
    // Each page gets its own content stream and page object.
    let kids = (0..pages.len()).map(|i| format!("{} 0 R", 7 + i * 2)).collect::<Vec<_>>().join(" ");
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()).into_bytes(),
        b"<< /Type /Font /Subtype /Type0 /BaseFont /HYSMyeongJo-Medium /Encoding /UniKS-UTF16-H /DescendantFonts [4 0 R] /ToUnicode 6 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /HYSMyeongJo-Medium /CIDSystemInfo << /Registry (Adobe) /Ordering (Korea1) /Supplement 2 >> /FontDescriptor 5 0 R /DW 1000 >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /HYSMyeongJo-Medium /Flags 6 /FontBBox [-100 -250 1100 1000] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>".to_vec(),
        stream(&unicode_cmap(&chars)),
    ];
    for (i, lines) in pages.iter().enumerate() {
        let content_id = 8 + i * 2;
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595.28 841.89] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>").into_bytes());
        let mut body = String::from("BT\n/F1 12 Tf\n16 TL\n72 780 Td\n");
        for line in *lines {
            let hex: String = line.chars().map(hex_char).collect::<Vec<_>>().join("");
            writeln!(body, "<{hex}> Tj T*").unwrap();
        }
        body.push_str("ET\n");
        objects.push(stream(body.as_bytes()));
    }
    serialize_pdf(objects)
}

fn serialize_pdf(objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = b"%PDF-1.5\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        pdf.extend_from_slice(obj);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    let size = objects.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    pdf
}


// Print-mode rows are positioned by the caller on the common A4 paper plan.
// The legacy terminal export remains unchanged.
#[derive(Clone, Debug)]
pub struct PrintRow {
    pub text: String,
    pub size: f32,
    pub x: f32,
    pub y: f32,
    pub color: [f32; 3],
    pub code: bool,
}

pub fn generate_print_pdf(pages: &[Vec<PrintRow>], numbered: bool) -> Vec<u8> {
    generate_print_pdf_with(pages,numbered,48.0,27.0)
}
#[derive(Clone,Debug)]
pub struct PrintBox { pub x:f32,pub y:f32,pub width:f32,pub height:f32,pub header:bool }

pub fn generate_print_pdf_with(pages: &[Vec<PrintRow>], numbered: bool,right_margin:f32,footer_y:f32) -> Vec<u8> {
    generate_print_pdf_layout(pages,&[],numbered,right_margin,footer_y)
}
pub fn generate_print_pdf_layout(pages: &[Vec<PrintRow>], boxes:&[Vec<PrintBox>],numbered: bool,right_margin:f32,footer_y:f32) -> Vec<u8> {
    let empty = vec![Vec::new()];
    let pages = if pages.is_empty() { &empty[..] } else { pages };
    let mut chars = pages.iter().flatten().flat_map(|row| row.text.chars()).collect::<BTreeSet<_>>();
    if numbered { chars.extend("0123456789 /".chars()); }
    let kids = (0..pages.len()).map(|i| format!("{} 0 R", 7+i*2)).collect::<Vec<_>>().join(" ");
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>",pages.len()).into_bytes(),
        b"<< /Type /Font /Subtype /Type0 /BaseFont /HYSMyeongJo-Medium /Encoding /UniKS-UTF16-H /DescendantFonts [4 0 R] /ToUnicode 6 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /HYSMyeongJo-Medium /CIDSystemInfo << /Registry (Adobe) /Ordering (Korea1) /Supplement 2 >> /FontDescriptor 5 0 R /DW 1000 >>".to_vec(),
        b"<< /Type /FontDescriptor /FontName /HYSMyeongJo-Medium /Flags 6 /FontBBox [-100 -250 1100 1000] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>".to_vec(),
        stream(&unicode_cmap(&chars)),
    ];
    for (i, rows) in pages.iter().enumerate() {
        let content_id=8+i*2;
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595.28 841.89] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>").into_bytes());
        let mut body=String::new();
        if let Some(cells)=boxes.get(i){
            for cell in cells {
                let y=841.89-cell.y-cell.height;
                if cell.header{
                    writeln!(body,"q 0.91 0.93 0.95 rg {:.2} {:.2} {:.2} {:.2} re f Q",cell.x,y,cell.width,cell.height).unwrap();
                }
                writeln!(body,"q 0.60 G 0.65 w {:.2} {:.2} {:.2} {:.2} re S Q",cell.x,y,cell.width,cell.height).unwrap();
            }
        }
        for row in rows {
            let y=841.89-row.y;
            if row.code {
                writeln!(body,"q 0.94 0.95 0.97 rg {:.2} {:.2} {:.2} {:.2} re f Q",row.x-3.0,y-3.0,595.28-row.x-right_margin+3.0,row.size+5.0).unwrap();
            }
            let hex=row.text.chars().map(hex_char).collect::<Vec<_>>().join("");
            writeln!(body,"BT /F1 {:.2} Tf {:.3} {:.3} {:.3} rg 1 0 0 1 {:.2} {:.2} Tm <{hex}> Tj ET",row.size,row.color[0],row.color[1],row.color[2],row.x,y).unwrap();
        }
        if numbered {
            let footer=format!("{} / {}",i+1,pages.len());
            let hex=footer.chars().map(hex_char).collect::<Vec<_>>().join("");
            let x=(595.28-footer.chars().count() as f32*9.0)/2.0;
            writeln!(body,"BT /F1 9 Tf 0.4 0.4 0.4 rg 1 0 0 1 {x:.2} {footer_y:.2} Tm <{hex}> Tj ET").unwrap();
        }
        objects.push(stream(body.as_bytes()));
    }
    serialize_pdf(objects)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn korean_text_is_utf16_and_mapped() {
        let pdf = generate_pdf("@@ 한글 대사 @@\n// 비밀메모", "작품");
        let s = String::from_utf8_lossy(&pdf);
        assert!(s.contains("/UniKS-UTF16-H"));
        assert!(s.contains("/ToUnicode 6 0 R"));
        assert!(s.contains("<D55CAE00>") || s.contains("D55CAE00"));
        assert!(s.contains("<D55C> <D55C>"));
        assert!(!s.contains("BE44BC00BAA8BAA8"));
    }

    #[test]
    fn long_manuscript_creates_real_pages_with_valid_offsets() {
        let raw = (0..90).map(|i| format!("행 {i}")).collect::<Vec<_>>().join("\n");
        let pdf = generate_pdf(&raw, "");
        let s = String::from_utf8_lossy(&pdf);
        assert!(s.contains("/Count 3"));
        assert_eq!(s.matches("/Type /Page /Parent").count(), 3);
        let xref = pdf.windows(5).position(|w| w == b"xref\n").unwrap();
        let trailer = format!("startxref\n{xref}\n");
        assert!(s.contains(&trailer));
        let table = std::str::from_utf8(&pdf[xref..]).unwrap();
        for (i, line) in table.lines().skip(3).take(12).enumerate() {
            let offset: usize = line[..10].parse().unwrap();
            assert!(pdf[offset..].starts_with(format!("{} 0 obj\n", i+1).as_bytes()));
        }
    }

    #[test]
    fn wrapping_keeps_unicode_scalars() {
        let input = "한".repeat(80) + "😀";
        let mut rows = Vec::new();
        wrap_line(&input, &mut rows);
        assert_eq!(rows.concat(), input);
        assert!(rows.iter().all(|r| r.chars().count() <= COLUMNS));
    }
}
