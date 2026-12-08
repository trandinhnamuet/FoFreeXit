//! Điền & Ký (Fill & Sign kiểu Foxit): đóng dấu chữ ký/chữ viết tắt (ảnh),
//! chữ, dấu ✓ ✗ ●, đường kẻ, ngày… vào NỘI DUNG trang (flatten như Foxit —
//! không còn là annotation sửa/xoá được).
//!
//! - Chữ: đi qua `edit::apply_edits` (AddText) để dùng chung cơ chế chọn/nhúng
//!   font Unicode (tiếng Việt, CJK…) của chế độ Sửa.
//! - Ảnh chữ ký: AddImage (PNG có alpha → PDFium tạo SMask, nền trong suốt).
//! - Dấu ✓ ✗ ● và đường kẻ: path VECTOR (nét tròn đầu) — sắc nét mọi mức zoom/in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;
use serde::Deserialize;

use crate::{EditOp, EngineError};

/// Loại dấu vector.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MarkKind {
    Check,
    Cross,
    Dot,
    Line,
}

/// 1 phần tử Điền & Ký đã đặt trên trang. Toạ độ điểm PDF, gốc dưới-trái.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FillItem {
    /// Ảnh (chữ ký / chữ viết tắt) trong khung (x,y,w,h).
    #[serde(rename_all = "camelCase")]
    Image { page: u16, x: f32, y: f32, width: f32, height: f32, image_path: String },
    /// Chữ: (x,y) = góc dưới-trái dòng ĐẦU (baseline); `\n` = xuống dòng.
    #[serde(rename_all = "camelCase")]
    Text {
        page: u16,
        x: f32,
        y: f32,
        text: String,
        font_size: f32,
        #[serde(default = "black")]
        color: [u8; 4],
        #[serde(default)]
        font_family: Option<String>,
        #[serde(default)]
        line_height: Option<f32>,
    },
    /// Dấu vector trong khung (x,y,w,h). Line: từ (x, y+h/2) tới (x+w, y+h/2).
    #[serde(rename_all = "camelCase")]
    Mark {
        page: u16,
        mark: MarkKind,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        #[serde(default = "black")]
        color: [u8; 4],
        #[serde(default)]
        stroke: Option<f32>,
    },
}

fn black() -> [u8; 4] {
    [0, 0, 0, 255]
}

impl FillItem {
    fn page(&self) -> u16 {
        match self {
            FillItem::Image { page, .. } | FillItem::Text { page, .. } | FillItem::Mark { page, .. } => *page,
        }
    }
}

/// Hình học hiển thị của 1 trang: UI Điền & Ký đặt phần tử theo KHÔNG GIAN
/// HIỂN THỊ (gốc dưới-trái của trang đã xoay /Rotate, trừ gốc hộp CropBox —
/// `heightPt - top - h`). PDFium tạo object ở không gian user CHƯA xoay → nếu
/// không quy đổi, trang /Rotate hay CropBox lệch gốc sẽ bị đóng dấu sai chỗ
/// (và chữ/ảnh nằm ngang thành dọc).
#[derive(Clone, Copy)]
struct Disp {
    rot: u16,
    l: f32,
    b: f32,
    bw: f32,
    bh: f32,
}

impl Disp {
    /// hiển thị (y lên) → user space (cùng công thức `links.rs`/`pdfToView` của UI).
    fn to_user(&self, xd: f32, yd: f32) -> (f32, f32) {
        match self.rot {
            90 => (self.l + self.bw - yd, self.b + xd),
            180 => (self.l + self.bw - xd, self.b + self.bh - yd),
            270 => (self.l + yd, self.b + self.bh - xd),
            _ => (self.l + xd, self.b + yd),
        }
    }
    /// Khung (x,y,w,h hiển thị) → khung user (x,y,w,h).
    fn rect_to_user(&self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let (ax, ay) = self.to_user(x, y);
        let (bx, by) = self.to_user(x + w, y + h);
        (ax.min(bx), ay.min(by), (ax - bx).abs(), (ay - by).abs())
    }
}

fn tmp_path(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("ff_fill_{tag}_{}_{n}.pdf", std::process::id()))
}

/// Đóng dấu `items` vào `input`, ghi ra `output`. Trả số phần tử đã đóng.
pub fn apply_fill_sign(
    pdfium: &Pdfium,
    input: &Path,
    items: &[FillItem],
    output: &Path,
    password: Option<&str>,
) -> Result<usize, EngineError> {
    if items.is_empty() {
        return Err(EngineError::Pdfium("chưa có gì để đóng vào tài liệu".into()));
    }
    let npages = crate::render::page_count(pdfium, input, password)?;
    for it in items {
        if it.page() >= npages {
            return Err(EngineError::Pdfium(format!("trang {} không tồn tại", it.page() + 1)));
        }
    }

    let dims = crate::page_dims(pdfium, input, password)?;
    let disp = |page: u16| -> Disp {
        match dims.get(page as usize) {
            Some(d) => Disp { rot: d.rotation, l: d.box_left, b: d.box_bottom, bw: d.box_width, bh: d.box_height },
            None => Disp { rot: 0, l: 0.0, b: 0.0, bw: 0.0, bh: 0.0 },
        }
    };
    let mut temps: Vec<PathBuf> = Vec::new();

    // (1) Chữ + ảnh: gom theo trang → apply_edits nối tiếp qua file tạm.
    let mut by_page: BTreeMap<u16, Vec<EditOp>> = BTreeMap::new();
    for it in items {
        match it {
            FillItem::Image { page, x, y, width, height, image_path } => {
                let d = disp(*page);
                let (ux, uy, uw, uh) = d.rect_to_user(*x, *y, *width, *height);
                // Trang xoay: ảnh đặt ở user space sẽ hiện nghiêng → xoay sẵn điểm
                // ảnh NGƯỢC /Rotate (CCW) để khi PDFium xoay trang lại thì đứng thẳng.
                let path = if d.rot == 0 {
                    image_path.clone()
                } else {
                    let img = image::open(image_path)
                        .map_err(|e| EngineError::Pdfium(format!("đọc ảnh {image_path}: {e}")))?;
                    let img = match d.rot {
                        90 => img.rotate270(),
                        180 => img.rotate180(),
                        _ => img.rotate90(),
                    };
                    let tmp = tmp_path("img").with_extension("png");
                    img.save(&tmp).map_err(|e| EngineError::Pdfium(format!("ghi ảnh tạm: {e}")))?;
                    temps.push(tmp.clone());
                    tmp.to_string_lossy().into_owned()
                };
                by_page.entry(*page).or_default().push(EditOp::AddImage {
                    x: ux,
                    y: uy,
                    width_pt: uw,
                    height_pt: uh,
                    image_path: path,
                });
            }
            FillItem::Text { page, x, y, text, font_size, color, font_family, line_height } => {
                let lh = line_height.unwrap_or(font_size * 1.2);
                let d = disp(*page);
                for (i, line) in text.split('\n').enumerate() {
                    if line.trim().is_empty() {
                        continue;
                    }
                    // Neo baseline-trái từng dòng quy từ hiển thị → user; AddText tự
                    // xoay chữ ngược /Rotate quanh neo này (edit.rs).
                    let (ux, uy) = d.to_user(*x, *y - lh * i as f32);
                    by_page.entry(*page).or_default().push(EditOp::AddText {
                        x: ux,
                        y: uy,
                        text: line.to_string(),
                        font_size: font_size.max(1.0),
                        color: *color,
                        font_family: font_family.clone().filter(|f| !f.trim().is_empty()),
                        bold: false,
                        italic: false,
                    });
                }
            }
            FillItem::Mark { .. } => {}
        }
    }
    let mut cur: PathBuf = input.to_path_buf();
    let mut cur_pw = password;
    for (page, ops) in &by_page {
        if ops.is_empty() {
            continue;
        }
        let next = tmp_path("t");
        let r = crate::edit::apply_edits(pdfium, &cur, *page, ops, &next, cur_pw);
        if let Err(e) = r {
            for t in &temps {
                let _ = std::fs::remove_file(t);
            }
            return Err(e);
        }
        temps.push(next.clone());
        cur = next;
        cur_pw = None; // PDFium lưu lại không mã hoá
    }

    // (2) Dấu vector.
    let marks: Vec<&FillItem> = items.iter().filter(|i| matches!(i, FillItem::Mark { .. })).collect();
    let res = (|| -> Result<(), EngineError> {
        if marks.is_empty() {
            if cur == input {
                std::fs::copy(input, output)?;
            } else {
                std::fs::copy(&cur, output)?;
            }
            return Ok(());
        }
        let err = |e: PdfiumError| EngineError::Pdfium(format!("điền & ký: {e}"));
        let document = pdfium.load_pdf_from_file(&cur, cur_pw).map_err(err)?;
        for m in marks {
            let FillItem::Mark { page, mark, x, y, width, height, color, stroke } = m else { continue };
            let mut pg = document.pages().get(*page).map_err(err)?;
            let c = PdfColor::new(color[0], color[1], color[2], color[3]);
            let (x, y, w, h) = (*x, *y, width.max(1.0), height.max(1.0));
            let sw = stroke.unwrap_or((w.min(h) * 0.12).max(0.8));
            // Toạ độ phần tử theo KHÔNG GIAN HIỂN THỊ → từng điểm quy sang user space
            // (xoay / gốc CropBox) trước khi vẽ; hình tròn/nét vẫn nguyên dạng khi xoay.
            let d = disp(*page);
            let q = |px: f32, py: f32| {
                let (ux, uy) = d.to_user(px, py);
                (PdfPoints::new(ux), PdfPoints::new(uy))
            };
            let mut path = match mark {
                MarkKind::Dot => {
                    let r = w.min(h) / 2.0;
                    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
                    let s0 = q(cx + r, cy);
                    let mut o = PdfPagePathObject::new(&document, s0.0, s0.1, None, None, Some(c)).map_err(err)?;
                    // 4 cung Bézier (k = 0.5523) — hình tròn đặc.
                    let k = 0.5523 * r;
                    let mut bz = |a: (f32, f32), c1: (f32, f32), c2: (f32, f32)| {
                        let (a, c1, c2) = (q(a.0, a.1), q(c1.0, c1.1), q(c2.0, c2.1));
                        o.bezier_to(a.0, a.1, c1.0, c1.1, c2.0, c2.1).map_err(err)
                    };
                    bz((cx, cy + r), (cx + r, cy + k), (cx + k, cy + r))?;
                    bz((cx - r, cy), (cx - k, cy + r), (cx - r, cy + k))?;
                    bz((cx, cy - r), (cx - r, cy - k), (cx - k, cy - r))?;
                    bz((cx + r, cy), (cx + k, cy - r), (cx + r, cy - k))?;
                    o.close_path().map_err(err)?;
                    o
                }
                MarkKind::Check => {
                    let s0 = q(x + w * 0.08, y + h * 0.52);
                    let mut o = PdfPagePathObject::new(&document, s0.0, s0.1, Some(c), Some(PdfPoints::new(sw)), None)
                        .map_err(err)?;
                    let a = q(x + w * 0.38, y + h * 0.15);
                    o.line_to(a.0, a.1).map_err(err)?;
                    let b = q(x + w * 0.92, y + h * 0.88);
                    o.line_to(b.0, b.1).map_err(err)?;
                    o
                }
                MarkKind::Cross => {
                    let i = sw / 2.0 + w.min(h) * 0.08;
                    let s0 = q(x + i, y + i);
                    let mut o = PdfPagePathObject::new(&document, s0.0, s0.1, Some(c), Some(PdfPoints::new(sw)), None).map_err(err)?;
                    let a = q(x + w - i, y + h - i);
                    o.line_to(a.0, a.1).map_err(err)?;
                    let b = q(x + i, y + h - i);
                    o.move_to(b.0, b.1).map_err(err)?;
                    let e = q(x + w - i, y + i);
                    o.line_to(e.0, e.1).map_err(err)?;
                    o
                }
                MarkKind::Line => {
                    let sw = stroke.unwrap_or(1.0);
                    let s0 = q(x, y + h / 2.0);
                    let mut o = PdfPagePathObject::new(&document, s0.0, s0.1, Some(c), Some(PdfPoints::new(sw)), None).map_err(err)?;
                    let a = q(x + w, y + h / 2.0);
                    o.line_to(a.0, a.1).map_err(err)?;
                    o
                }
            };
            let _ = path.set_line_cap(PdfPageObjectLineCap::Round);
            let _ = path.set_line_join(PdfPageObjectLineJoin::Round);
            pg.objects_mut().add_path_object(path).map_err(err)?;
        }
        document.save_to_file(output).map_err(err)?;
        Ok(())
    })();
    for t in &temps {
        let _ = std::fs::remove_file(t);
    }
    res?;
    Ok(items.len())
}
