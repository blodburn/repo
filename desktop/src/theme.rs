//! Warm writing surface. Screen appearance only: PDF remains white paper.
use eframe::egui::{self,Color32,Stroke};
pub const DESK:Color32=Color32::from_rgb(205,199,190);
pub const SHELL:Color32=Color32::from_rgb(232,227,218);
pub const PAPER:Color32=Color32::from_rgb(237,230,216);
pub const INK:Color32=Color32::from_rgb(58,49,42);
pub const MUTED:Color32=Color32::from_rgb(115,103,91);
pub const RULE:Color32=Color32::from_rgb(193,180,163);
pub const ACCENT:Color32=Color32::from_rgb(113,88,67);
pub const TABLE_HEAD:Color32=Color32::from_rgb(222,212,195);
pub fn visuals()->egui::Visuals{
    let mut v=egui::Visuals::light();
    v.panel_fill=SHELL;v.window_fill=PAPER;v.extreme_bg_color=PAPER;
    v.faint_bg_color=TABLE_HEAD;v.code_bg_color=TABLE_HEAD;
    v.window_stroke=Stroke::new(1.0,RULE);
    v.hyperlink_color=ACCENT;
    v.selection.bg_fill=Color32::from_rgb(208,190,162);
    v.selection.stroke=Stroke::new(1.0,INK);
    v.warn_fg_color=Color32::from_rgb(128,86,40);
    v.error_fg_color=Color32::from_rgb(145,62,53);
    v.button_frame=false;
    v.widgets.noninteractive.bg_fill=SHELL;
    v.widgets.noninteractive.weak_bg_fill=SHELL;
    v.widgets.noninteractive.bg_stroke=Stroke::new(1.0,RULE);
    v.widgets.noninteractive.fg_stroke=Stroke::new(1.0,INK);
    v.widgets.inactive.bg_fill=Color32::from_rgb(224,216,203);
    v.widgets.inactive.weak_bg_fill=Color32::TRANSPARENT;
    v.widgets.inactive.bg_stroke=Stroke::new(1.0,RULE);
    v.widgets.inactive.fg_stroke=Stroke::new(1.0,INK);
    for w in [&mut v.widgets.hovered,&mut v.widgets.active,&mut v.widgets.open]{
        w.bg_fill=Color32::from_rgb(217,205,186);w.weak_bg_fill=w.bg_fill;
        w.bg_stroke=Stroke::new(1.0,RULE);w.fg_stroke=Stroke::new(1.0,INK);
    }
    v
}
pub fn install(ctx:&egui::Context){
    ctx.set_theme(egui::Theme::Light);
    ctx.set_visuals(visuals());
}
pub fn desk_frame(ctx:&egui::Context)->egui::Frame{
    egui::Frame::central_panel(&ctx.style()).fill(DESK)
}
pub fn paint_paper(ui:&egui::Ui,sheet:egui::Rect){
    if !ui.is_rect_visible(sheet){return;}
    let p=ui.painter();
    p.rect_filled(sheet.translate(egui::vec2(2.0,4.0)).expand(2.0),2.0,Color32::from_black_alpha(12));
    p.rect_filled(sheet,0.0,PAPER);
    p.rect_stroke(sheet,0.0,Stroke::new(0.8,Color32::from_rgb(187,174,156)),egui::StrokeKind::Inside);
    // Very subtle, deterministic paper grain. No image/font assets needed.
    // Keep the body clear of decorative rules, artificial stains and noise.
    let mut seed=0x98123u32;
    for _ in 0..220{
        seed=seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let x=(seed%10000) as f32/10000.0;
        seed=seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let y=(seed%10000) as f32/10000.0;
        let pos=sheet.min+egui::vec2(x*sheet.width(),y*sheet.height());
        p.circle_filled(pos,0.45,Color32::from_rgba_unmultiplied(118,98,73,15));
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn writing_palette_has_light_paper_and_dark_ink(){
        let v=visuals();
        assert!(!v.dark_mode);
        assert_eq!(v.text_color(),INK);
        assert!(PAPER.r()>INK.r()&&PAPER.g()>INK.g()&&PAPER.b()>INK.b());
        assert_ne!(PAPER,Color32::WHITE);
        assert_ne!(PAPER,DESK);
    }
}
