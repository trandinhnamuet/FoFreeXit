//! Hunt3: watermark / header-footer / Bates trên trang xoay + MediaBox/CropBox lệch gốc
//! + thuộc tính trang KẾ THỪA từ nút /Pages. Đo bằng render (pixel đỏ).

use std::path::{Path, PathBuf};

use ff_engine::{Anchor, FontChoice, HeaderFooterSpec, StampSource, TextStyle, WatermarkSpec};
use lopdf::{dictionary, Document, Object, Stream};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().unwrap()
}
fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", workspace_root());
    }
    ff_engine::bind_pdfium().expect("nạp PDFium")
}
fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&p);
    p
}

#[derive(Clone, Copy, Debug)]
struct Geo {
    media: [f32; 4],
    crop: Option<[f32; 4]>,
    rotate: i64,
    inherit: bool,
}
impl Geo {
    fn visible(&self) -> [f32; 4] {
        let m = self.media;
        match self.crop {
            Some(c) => [c[0].max(m[0]), c[1].max(m[1]), c[2].min(m[2]), c[3].min(m[3])],
            None => m,
        }
    }
    fn display_wh(&self) -> (f32, f32) {
        let v = self.visible();
        let (w, h) = (v[2] - v[0], v[3] - v[1]);
        if self.rotate % 180 == 0 { (w, h) } else { (h, w) }
    }
}

fn make_pdf(path: &Path, g: Geo) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let cid = doc.add_object(Stream::new(dictionary! {}, b"BT /F1 12 Tf 0 0 0 rg 0 0 Td ( ) Tj ET\n".to_vec()));
    let r = |a: [f32; 4]| a.iter().map(|x| Object::Real(*x)).collect::<Vec<_>>();
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => cid,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
    };
    let mut pages = dictionary! { "Type" => "Pages" };
    {
        let target = if g.inherit { &mut pages } else { &mut page };
        target.set("MediaBox", r(g.media));
        if let Some(c) = g.crop {
            target.set("CropBox", r(c));
        }
        if g.rotate != 0 {
            target.set("Rotate", g.rotate);
        }
    }
    let pid = doc.add_object(page);
    pages.set("Kids", vec![pid.into()]);
    pages.set("Count", 1);
    doc.objects.insert(pages_id, Object::Dictionary(pages));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).unwrap();
}

fn geos() -> Vec<Geo> {
    let mut v = Vec::new();
    for inherit in [false, true] {
        for rot in [0i64, 90, 180, 270] {
            v.push(Geo { media: [0.0, 0.0, 400.0, 500.0], crop: None, rotate: rot, inherit });
            v.push(Geo { media: [100.0, 200.0, 500.0, 700.0], crop: None, rotate: rot, inherit });
            v.push(Geo { media: [0.0, 0.0, 600.0, 800.0], crop: Some([50.0, 100.0, 450.0, 600.0]), rotate: rot, inherit });
        }
    }
    v
}

fn red_bbox(pdf: &pdfium_render::prelude::Pdfium, p: &Path) -> Option<(f32, f32, f32, f32, u32, u32)> {
    let img = ff_engine::render::render_page(pdf, p, 0, 600, None).unwrap().image.to_rgba8();
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1, mut n) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN, 0);
    for y in 0..h {
        for x in 0..w {
            let q = img.get_pixel(x, y).0;
            if q[0] > 180 && q[1] < 90 && q[2] < 90 {
                x0 = x0.min(x as f32);
                y0 = y0.min(y as f32);
                x1 = x1.max(x as f32);
                y1 = y1.max(y as f32);
                n += 1;
            }
        }
    }
    (n > 10).then_some((x0, y0, x1, y1, w, h))
}

#[test]
fn watermark_centered_everywhere() {
    let pdf = pdfium();
    let mut bad = Vec::new();
    for g in geos() {
        let src = tmp("h3_m_src.pdf");
        let out = tmp("h3_m_out.pdf");
        make_pdf(&src, g);
        let mut spec = WatermarkSpec::text("WATERMARK");
        spec.source = StampSource::Text {
            text: "WATERMARK".into(),
            style: TextStyle { font_size: 30.0, color: [255, 0, 0], ..Default::default() },
        };
        spec.rotation_deg = 0.0;
        spec.opacity = 1.0;
        spec.anchor = Anchor::Center;
        if let Err(e) = ff_engine::add_watermark(&pdf, &src, &spec, &out, None) {
            bad.push(format!("{g:?}: lỗi {e}"));
            continue;
        }
        match red_bbox(&pdf, &out) {
            None => bad.push(format!("{g:?}: không thấy watermark")),
            Some((x0, y0, x1, y1, w, h)) => {
                let (cx, cy) = ((x0 + x1) / 2.0 / w as f32, (y0 + y1) / 2.0 / h as f32);
                let upright = (x1 - x0) > (y1 - y0);
                if (cx - 0.5).abs() > 0.05 || (cy - 0.5).abs() > 0.05 || !upright {
                    bad.push(format!("{g:?}: tâm=({cx:.2},{cy:.2}) upright={upright}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn footer_at_displayed_bottom_everywhere() {
    let pdf = pdfium();
    let mut bad = Vec::new();
    for g in geos() {
        let src = tmp("h3_m_src.pdf");
        let out = tmp("h3_m_out.pdf");
        make_pdf(&src, g);
        let spec = HeaderFooterSpec {
            bottom_center: "FOOTERFOOTER".into(),
            top_left: "HEADERHEADER".into(),
            font_size: 16.0,
            font: FontChoice::Sans,
            color: [255, 0, 0, 255],
            margin_bottom: 20.0,
            margin_top: 20.0,
            margin_left: 20.0,
            margin_right: 20.0,
            ..Default::default()
        };
        if let Err(e) = ff_engine::add_header_footer(&pdf, &src, &spec, &out, None) {
            bad.push(format!("{g:?}: lỗi {e}"));
            continue;
        }
        let (dw, dh) = g.display_wh();
        match red_bbox(&pdf, &out) {
            None => bad.push(format!("{g:?}: không thấy header/footer")),
            Some((x0, y0, x1, y1, w, h)) => {
                let s = w as f32 / dw;
                let _ = dh;
                // Cả header (trên-trái) lẫn footer (dưới-giữa) → bbox hợp phải chạm gần
                // mép trên, mép dưới, mép trái hiển thị (margin 20pt ± chút).
                let (l, t, b) = (x0 / s, y0 / s, (h as f32 - y1) / s);
                if l > 40.0 || t > 40.0 || b > 40.0 {
                    bad.push(format!("{g:?}: mép trái={l:.0} trên={t:.0} dưới={b:.0} (pt hiển thị)"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
