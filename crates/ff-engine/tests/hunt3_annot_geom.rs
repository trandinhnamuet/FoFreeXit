//! Hunt3: chú thích tạo mới trên trang /Rotate 90/180/270 và trang có MediaBox/CropBox
//! không bắt đầu ở (0,0). Thước đo: render trang, tìm pixel màu của annotation và so
//! với vị trí HIỂN THỊ suy ra từ toạ độ user-space.

use std::path::{Path, PathBuf};

use ff_engine::{
    AnnotKind, AnnotMeta, AnnotSaveRequest, AnnotSpec, Rect, ShapeKind, ShapeSpec, StampSpec,
};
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
}

impl Geo {
    fn visible(&self) -> [f32; 4] {
        self.crop.unwrap_or(self.media)
    }
}

/// 1 trang, nội dung trống trắng (chỉ 1 dòng chữ để trang không rỗng).
fn make_pdf(path: &Path, g: Geo) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let v = g.visible();
    let content = format!("BT /F1 12 Tf {} {} Td (anchor) Tj ET\n", v[0] + 5.0, v[1] + 5.0);
    let cid = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let mb: Vec<Object> = g.media.iter().map(|x| Object::Real(*x)).collect();
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => mb, "Contents" => cid,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
    };
    if let Some(c) = g.crop {
        page.set("CropBox", c.iter().map(|x| Object::Real(*x)).collect::<Vec<_>>());
    }
    if g.rotate != 0 {
        page.set("Rotate", g.rotate);
    }
    let pid = doc.add_object(page);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![pid.into()], "Count" => 1 }),
    );
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).unwrap();
}

/// user-space (x,y) → pixel hiển thị (tỉ lệ s px/pt).
fn to_px(g: Geo, x: f32, y: f32, s: f32) -> (f32, f32) {
    let v = g.visible();
    let (w, h) = (v[2] - v[0], v[3] - v[1]);
    let (u, vv) = (x - v[0], y - v[1]);
    let (px, py) = match g.rotate.rem_euclid(360) {
        0 => (u, h - vv),
        90 => (vv, u),
        180 => (w - u, vv),
        270 => (h - vv, w - u),
        _ => unreachable!(),
    };
    (px * s, py * s)
}

/// Bao pixel (min/max) của các pixel gần màu `rgb`.
fn color_bbox(pdf: &pdfium_render::prelude::Pdfium, p: &Path, rgb: [u8; 3]) -> Option<(f32, f32, f32, f32, usize, u32, u32)> {
    let img = ff_engine::render::render_page(pdf, p, 0, 600, None).unwrap().image.to_rgba8();
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1, mut n) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN, 0usize);
    for y in 0..h {
        for x in 0..w {
            let q = img.get_pixel(x, y).0;
            if (0..3).all(|i| (q[i] as i16 - rgb[i] as i16).abs() < 40) {
                x0 = x0.min(x as f32);
                y0 = y0.min(y as f32);
                x1 = x1.max(x as f32);
                y1 = y1.max(y as f32);
                n += 1;
            }
        }
    }
    (n > 0).then_some((x0, y0, x1, y1, n, w, h))
}

fn geos() -> Vec<Geo> {
    let mut v = Vec::new();
    for rot in [0i64, 90, 180, 270] {
        v.push(Geo { media: [0.0, 0.0, 400.0, 500.0], crop: None, rotate: rot });
        v.push(Geo { media: [100.0, 200.0, 500.0, 700.0], crop: None, rotate: rot });
        v.push(Geo { media: [0.0, 0.0, 600.0, 800.0], crop: Some([50.0, 100.0, 450.0, 600.0]), rotate: rot });
    }
    v
}

const RED: [u8; 3] = [255, 0, 0];

fn check_shape(name: &str, mk: impl Fn(Geo) -> (ShapeSpec, Rect)) {
    let pdf = pdfium();
    let mut failures = Vec::new();
    for g in geos() {
        let src = tmp("h3_g_src.pdf");
        make_pdf(&src, g);
        let (spec, area) = mk(g);
        let out = tmp("h3_g_out.pdf");
        ff_engine::apply_shape_annotations(&pdf, &src, &out, &[spec], &AnnotMeta::default()).unwrap();
        let Some((x0, y0, x1, y1, n, w, _h)) = color_bbox(&pdf, &out, RED) else {
            failures.push(format!("{g:?}: không thấy pixel đỏ"));
            continue;
        };
        let s = w as f32 / {
            let v = g.visible();
            if g.rotate % 180 == 0 { v[2] - v[0] } else { v[3] - v[1] }
        };
        let (ax, ay) = to_px(g, area.left, area.bottom, s);
        let (bx, by) = to_px(g, area.right, area.top, s);
        let (ex0, ex1) = (ax.min(bx), ax.max(bx));
        let (ey0, ey1) = (ay.min(by), ay.max(by));
        let tol = 6.0;
        if x0 < ex0 - tol || x1 > ex1 + tol || y0 < ey0 - tol || y1 > ey1 + tol || n < 20 {
            failures.push(format!(
                "{g:?}: pixel đỏ bbox=({x0},{y0},{x1},{y1}) n={n}, mong đợi trong ({ex0},{ey0},{ex1},{ey1})"
            ));
        }
    }
    assert!(failures.is_empty(), "{name}:\n{}", failures.join("\n"));
}

fn centered(g: Geo) -> Rect {
    let v = g.visible();
    let cx = (v[0] + v[2]) / 2.0;
    let cy = (v[1] + v[3]) / 2.0;
    Rect { left: cx - 60.0, bottom: cy - 30.0, right: cx + 60.0, top: cy + 30.0 }
}

#[test]
fn square_geometry_all_pages() {
    check_shape("square", |g| {
        let r = centered(g);
        let mut s = ShapeSpec::new(ShapeKind::Square, 0, RED);
        s.rect = r;
        s.fill = Some(RED);
        (s, r)
    });
}

#[test]
fn circle_geometry_all_pages() {
    check_shape("circle", |g| {
        let r = centered(g);
        let mut s = ShapeSpec::new(ShapeKind::Circle, 0, RED);
        s.rect = r;
        s.fill = Some(RED);
        (s, r)
    });
}

#[test]
fn line_geometry_all_pages() {
    check_shape("line", |g| {
        let r = centered(g);
        let mut s = ShapeSpec::new(ShapeKind::Line, 0, RED);
        s.points = vec![[r.left, r.bottom], [r.right, r.top]];
        (s, r)
    });
}

#[test]
fn ink_geometry_all_pages() {
    check_shape("ink", |g| {
        let r = centered(g);
        let mut s = ShapeSpec::new(ShapeKind::Ink, 0, RED);
        s.strokes = vec![vec![[r.left, r.bottom], [r.right, r.top], [r.left, r.top]]];
        (s, r)
    });
}

#[test]
fn polygon_geometry_all_pages() {
    check_shape("polygon", |g| {
        let r = centered(g);
        let mut s = ShapeSpec::new(ShapeKind::Polygon, 0, RED);
        s.points = vec![[r.left, r.bottom], [r.right, r.bottom], [r.left + 60.0, r.top]];
        s.fill = Some(RED);
        (s, r)
    });
}

#[test]
fn stamp_geometry_all_pages() {
    check_shape("stamp", |g| {
        let r = centered(g);
        let mut s = ShapeSpec::new(ShapeKind::Stamp, 0, RED);
        s.rect = r;
        s.stamp = Some(StampSpec { name: "Approved".into(), label: "APPROVED".into(), sub: None, image: None });
        (s, r)
    });
}

#[test]
fn highlight_geometry_all_pages() {
    let pdf = pdfium();
    let mut failures = Vec::new();
    for g in geos() {
        let src = tmp("h3_g_src.pdf");
        make_pdf(&src, g);
        let r = centered(g);
        let spec = AnnotSpec::markup(AnnotKind::Square, 0, r, [255, 0, 0, 255]);
        let out = tmp("h3_g_out.pdf");
        let req = AnnotSaveRequest { specs: vec![spec], ..Default::default() };
        ff_engine::save_annotations(&pdf, &src, &out, &req).unwrap();
        let Some((x0, y0, x1, y1, n, w, _)) = color_bbox(&pdf, &out, RED) else {
            failures.push(format!("{g:?}: không thấy pixel đỏ"));
            continue;
        };
        let v = g.visible();
        let s = w as f32 / if g.rotate % 180 == 0 { v[2] - v[0] } else { v[3] - v[1] };
        let (ax, ay) = to_px(g, r.left, r.bottom, s);
        let (bx, by) = to_px(g, r.right, r.top, s);
        let tol = 8.0;
        if x0 < ax.min(bx) - tol || x1 > ax.max(bx) + tol || y0 < ay.min(by) - tol || y1 > ay.max(by) + tol || n < 20 {
            failures.push(format!("{g:?}: bbox=({x0},{y0},{x1},{y1}) n={n}"));
        }
    }
    assert!(failures.is_empty(), "square(PDFium):\n{}", failures.join("\n"));
}

#[test]
fn freetext_geometry_all_pages() {
    let pdf = pdfium();
    let mut failures = Vec::new();
    for g in geos() {
        let src = tmp("h3_g_src.pdf");
        make_pdf(&src, g);
        let r = centered(g);
        let mut spec = AnnotSpec::markup(AnnotKind::FreeText, 0, r, [255, 0, 0, 255]);
        spec.contents = Some("HELLO TEXT".into());
        spec.font_size = 24.0;
        let out = tmp("h3_g_out.pdf");
        let req = AnnotSaveRequest { specs: vec![spec], ..Default::default() };
        ff_engine::save_annotations(&pdf, &src, &out, &req).unwrap();
        let Some((x0, y0, x1, y1, n, w, _)) = color_bbox(&pdf, &out, RED) else {
            failures.push(format!("{g:?}: không thấy chữ đỏ"));
            continue;
        };
        let v = g.visible();
        let s = w as f32 / if g.rotate % 180 == 0 { v[2] - v[0] } else { v[3] - v[1] };
        let (ax, ay) = to_px(g, r.left, r.bottom, s);
        let (bx, by) = to_px(g, r.right, r.top, s);
        let tol = 8.0;
        if x0 < ax.min(bx) - tol || x1 > ax.max(bx) + tol || y0 < ay.min(by) - tol || y1 > ay.max(by) + tol || n < 20 {
            failures.push(format!("{g:?}: bbox=({x0},{y0},{x1},{y1}) n={n}"));
        }
    }
    assert!(failures.is_empty(), "freetext:\n{}", failures.join("\n"));
}
