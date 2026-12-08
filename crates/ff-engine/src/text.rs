//! Trích xuất & tìm kiếm text trên trang PDF.

use std::path::Path;

use pdfium_render::prelude::*;

use crate::EngineError;

/// Hình chữ nhật theo điểm PDF (gốc toạ độ ở góc dưới-trái trang).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
    pub top: f32,
}

/// Một kết quả tìm kiếm.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub page_index: u16,
    /// Vị trí ký tự bắt đầu: chỉ số trong danh sách ký tự THÔ của PDFium —
    /// CHÍNH LÀ chỉ số phần tử trong `page_char_boxes` của cùng trang (UI ghép
    /// hai thứ này để lấy khung từng dòng của kết quả).
    ///
    /// KHÔNG phải chỉ số `char` trong chuỗi `extract_text` trả về: chuỗi đó
    /// gộp các dấu ngắt do PDFium sinh ra và ghép cặp surrogate (xem
    /// `all_page_text`).
    pub char_start: usize,
    /// Số ký tự khớp.
    pub char_len: usize,
    /// Khung bao (hợp của các ký tự khớp). Có thể None nếu không lấy được bounds.
    pub rect: Option<Rect>,
}

/// Hộp bao một ký tự trên trang (cho text-layer / selection).
#[derive(Debug, Clone, PartialEq)]
pub struct CharBox {
    /// Ký tự (chuỗi để xử lý cả ký tự ngoài BMP / không có glyph).
    pub ch: String,
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
    pub top: f32,
}

/// Lấy hộp bao từng ký tự của một trang, theo thứ tự đọc của PDFium.
/// Dùng để dựng "text layer" cho phép chọn & copy text trên ảnh render.
///
/// Một phần tử cho ĐÚNG MỘT ký tự trong danh sách thô của PDFium, nên chỉ số
/// ở đây trùng với `SearchHit.char_start`/`char_len` (UI ghép hai thứ này).
/// Nó KHÔNG trùng với chỉ số `char` của chuỗi `extract_text` trả về: chuỗi đó
/// gộp dấu ngắt dòng PDFium sinh ra và ghép cặp surrogate — ghép hai thứ đó
/// với nhau là lệch.
pub fn page_char_boxes(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    password: Option<&str>,
) -> Result<Vec<CharBox>, EngineError> {
    let document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;
    let page = document
        .pages()
        .get(page_index)
        .map_err(|e| EngineError::Pdfium(format!("trang {page_index}: {e}")))?;
    let text = page
        .text()
        .map_err(|e| EngineError::Pdfium(format!("đọc text trang {page_index}: {e}")))?;

    let mut boxes: Vec<CharBox> = Vec::new();
    for ch in text.chars().iter() {
        let s = ch
            .unicode_char()
            .map(|c| c.to_string())
            .unwrap_or_default();

        // Ưu tiên loose_bounds (gồm advance/khoảng cách) cho ký tự như dấu cách.
        let bounds = ch.loose_bounds().or_else(|_| ch.tight_bounds()).ok();
        let bx = match bounds {
            Some(b) => CharBox {
                ch: s,
                left: b.left().value,
                bottom: b.bottom().value,
                right: b.right().value,
                top: b.top().value,
            },
            None => {
                // Không có hộp (vd. dấu cách ở vài file): suy ra hộp mảnh ngay sau
                // ký tự trước để giữ thứ tự & vị trí hợp lý cho selection.
                let prev = boxes.last();
                let (l, b, r, t) = match prev {
                    Some(p) => {
                        let h = (p.top - p.bottom).max(6.0);
                        (p.right, p.bottom, p.right + h * 0.3, p.top)
                    }
                    None => (0.0, 0.0, 0.0, 0.0),
                };
                CharBox { ch: s, left: l, bottom: b, right: r, top: t }
            }
        };
        boxes.push(bx);
    }
    Ok(boxes)
}

/// Trích toàn bộ text của một trang.
pub fn extract_text(
    pdfium: &Pdfium,
    input: &Path,
    page_index: u16,
    password: Option<&str>,
) -> Result<String, EngineError> {
    let document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;
    let page = document
        .pages()
        .get(page_index)
        .map_err(|e| EngineError::Pdfium(format!("trang {page_index}: {e}")))?;
    let text = page
        .text()
        .map_err(|e| EngineError::Pdfium(format!("đọc text trang {page_index}: {e}")))?;
    Ok(all_page_text(&text))
}

/// Chủ tài liệu có cho phép SAO CHÉP/trích text (cờ /P bit 5) hay không. Tệp không
/// mã hoá → true.
///
/// [`extract_text`] / [`search`] / [`page_char_boxes`] CỐ Ý bỏ qua cờ này: người dùng
/// xem tài liệu của chính mình vẫn cần tìm kiếm + chọn chữ trên màn hình. Hàm này chỉ
/// CUNG CẤP thông tin để luồng XUẤT chữ ra ngoài (Lưu .txt/DOCX, chép vào clipboard,
/// gửi cho AI…) tự quyết định có tôn trọng quyền hay không — không đổi hành vi trích.
pub fn text_copy_allowed(pdfium: &Pdfium, input: &Path) -> bool {
    crate::docprops::read_security(Some(pdfium), input).map_or(true, |s| s.allow_copy)
}

/// Hộp ký tự rút gọn — chỉ để quyết định ngắt dòng / dấu cách.
#[derive(Clone, Copy)]
struct Geo {
    left: f32,
    right: f32,
    bottom: f32,
    top: f32,
}

/// Toàn bộ text của trang, ghép từ DANH SÁCH KÝ TỰ THÔ của PDFium
/// (`FPDFText_CountChars`/`GetUnicode`) — cùng một danh sách mà
/// `page_char_boxes` và `SearchHit.char_start` đánh chỉ số.
///
/// Vì sao KHÔNG dùng `PdfPageText::all()` / `inside_rect()`:
/// - `all()` của pdfium-render 0.8.37 chỉ lấy text trong hộp
///   `(0, 0, width, height)` (`page_size()`), trong khi toạ độ ký tự của PDFium
///   ở không gian người dùng CHƯA xoay: trang xoay 90/270 (width/height bị đổi
///   chỗ) hoặc có CropBox gốc khác (0,0) sẽ mất một phần/toàn bộ text.
/// - Cả hai đều gọi `FPDFText_GetBoundedText`, mà hàm này BỎ HẲN các ký tự
///   "sinh" (generated) CR/LF của PDFium rồi tự chèn lại ngắt dòng CHỈ KHI
///   baseline y đổi. Đổi text object giữa dòng (chỉ số dưới, đổi cỡ/font) thì
///   baseline gần như không đổi → KHÔNG ngắt mà cũng KHÔNG có dấu cách, hai
///   chữ DÍNH LIỀN: `perelman.pdf` trang 7 ra `biis a one-form` thay vì
///   `bi is a one-form`. Text dính như vậy đi thẳng vào xuất .txt/DOCX, so
///   sánh tài liệu, OCR (đếm chữ sẵn có) và ngữ cảnh gửi cho AI.
///
/// Cách làm ở đây: duyệt danh sách thô, giữ mọi ký tự thật, còn mỗi dấu ngắt
/// CR/LF do PDFium sinh ra thì TỰ quyết định bằng HÌNH HỌC của ký tự thật
/// trước và sau nó:
/// - hộp hai bên không chồng nhau theo chiều dọc → xuống dòng thật (`\r\n`);
/// - cùng dòng, hở ngang ≥ 0,2 chiều cao chữ → một dấu cách (ca `bi is`);
/// - cùng dòng, sát nhau → không chèn gì (PDFium cắt text object giữa TỪ:
///   `Futu|re`, `1|0|40` ở mẫu IRS — chèn ngắt dòng ở đây là xé chữ).
///
/// Chuẩn hoá ký tự (giống `inside_rect` để không đổi kết quả sẵn có):
/// - NBSP (U+00A0) → dấu cách thường (PDFium bản mới trả dấu cách giữa từ
///   thành NBSP);
/// - cặp surrogate UTF-16 (ký tự ngoài BMP: `𝑘`, Hán mở rộng B) ghép lại
///   thành 1 `char`; nửa cặp lẻ loi và U+0000 (glyph không ánh xạ được sang
///   Unicode) bị bỏ, không để lọt ký tự NUL/U+FFFD vào file xuất ra.
///
/// LƯU Ý về chỉ số: chuỗi này KHÔNG khớp 1-1 với chỉ số ký tự thô (dấu ngắt bị
/// gộp, cặp surrogate thành 1 `char`). `SearchHit.char_start` phải ghép với
/// `page_char_boxes`, không phải với chuỗi này — xem doc của hai hàm đó.
pub(crate) fn all_page_text(text: &PdfPageText) -> String {
    let chars = text.chars();
    let mut out = String::with_capacity(chars.len());
    // (giá trị UTF-16 thô, hộp) — cần nhìn trước để ghép cặp surrogate.
    let raw: Vec<(u32, Option<Geo>)> = chars
        .iter()
        .map(|ch| {
            let geo = ch
                .loose_bounds()
                .or_else(|_| ch.tight_bounds())
                .ok()
                .map(|b| Geo {
                    left: b.left().value,
                    right: b.right().value,
                    bottom: b.bottom().value,
                    top: b.top().value,
                })
                .filter(|g| g.right > g.left && g.top > g.bottom);
            (ch.unicode_value(), geo)
        })
        .collect();

    let mut prev: Option<Geo> = None;
    let mut pending_break = false;
    let mut i = 0usize;
    while i < raw.len() {
        let (v, geo) = raw[i];
        i += 1;
        if v == 0x0d || v == 0x0a {
            pending_break = true;
            continue;
        }
        // Cặp surrogate: PDFium lưu từng đơn vị mã UTF-16 thành 1 "ký tự".
        let mut value = v;
        if (0xd800..0xdc00).contains(&v) {
            match raw.get(i).map(|x| x.0) {
                Some(lo) if (0xdc00..0xe000).contains(&lo) => {
                    value = 0x1_0000 + ((v - 0xd800) << 10) + (lo - 0xdc00);
                    i += 1;
                }
                _ => continue, // nửa cặp lẻ loi: bỏ
            }
        } else if (0xdc00..0xe000).contains(&v) || v == 0 {
            continue; // nửa cặp lẻ loi / glyph không có Unicode: bỏ
        }
        let Some(c) = char::from_u32(value) else { continue };
        if pending_break {
            pending_break = false;
            out.push_str(break_filler(prev, geo, out.chars().next_back()));
        }
        out.push(if c == '\u{a0}' { ' ' } else { c });
        if geo.is_some() {
            prev = geo;
        }
    }
    if pending_break && !out.is_empty() {
        out.push_str("\r\n");
    }
    out
}

/// Chuỗi thay cho một dấu ngắt CR/LF do PDFium sinh ra, quyết định bằng hình
/// học của ký tự thật trước (`prev`) và sau (`next`) nó.
fn break_filler(prev: Option<Geo>, next: Option<Geo>, last_ch: Option<char>) -> &'static str {
    if last_ch.is_none() {
        return ""; // đầu trang: không mở màn bằng dòng trống
    }
    let (Some(p), Some(n)) = (prev, next) else {
        return "\r\n"; // không có hình học → giữ nguyên ý định của PDFium
    };
    // Chồng dọc: chỉ số dưới/trên vẫn chồng nhiều với chữ thường cùng dòng,
    // còn dòng kế tiếp thì không chồng chút nào.
    let overlap = p.top.min(n.top) - p.bottom.max(n.bottom);
    let min_h = (p.top - p.bottom).min(n.top - n.bottom).max(0.01);
    if overlap < 0.4 * min_h {
        return "\r\n";
    }
    if last_ch.map(char::is_whitespace).unwrap_or(false) {
        return ""; // đã có dấu cách rồi
    }
    // Hở ngang, tính cả chiều viết phải→trái (Ả Rập, Do Thái).
    let gap = if n.left >= p.right {
        n.left - p.right
    } else if n.right <= p.left {
        p.left - n.right
    } else {
        0.0
    };
    let h = (p.top - p.bottom).max(n.top - n.bottom).max(0.01);
    if gap > 0.2 * h {
        " "
    } else {
        ""
    }
}

/// Tìm `query` trong toàn tài liệu. `case_sensitive=false` -> không phân biệt hoa thường.
pub fn search(
    pdfium: &Pdfium,
    input: &Path,
    query: &str,
    case_sensitive: bool,
    password: Option<&str>,
) -> Result<Vec<SearchHit>, EngineError> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let document = pdfium
        .load_pdf_from_file(input, password)
        .map_err(|e| EngineError::Pdfium(e.to_string()))?;

    let needle: Vec<char> = query
        .chars()
        .map(|c| fold(c, case_sensitive))
        .collect();

    let mut hits = Vec::new();
    for (pi, page) in document.pages().iter().enumerate() {
        let text = match page.text() {
            Ok(t) => t,
            Err(_) => continue,
        };
        // Ghép theo TỪNG ký tự của text page (không lọc theo hộp trang — trang
        // xoay/crop vẫn tìm được); vị trí trong `hay` trùng đúng chỉ số ký tự
        // PDFium nên `char_range_rect` lấy đúng khung của đoạn khớp.
        let hay: Vec<char> = text
            .chars()
            .iter()
            .map(|ch| fold(ch.unicode_char().unwrap_or('\u{FFFD}'), case_sensitive))
            .collect();

        // Tìm tất cả vị trí khớp (sliding window đơn giản).
        if hay.len() < needle.len() {
            continue;
        }
        let mut start = 0usize;
        while start + needle.len() <= hay.len() {
            if hay[start..start + needle.len()] == needle[..] {
                let rect = char_range_rect(&text, start, needle.len());
                hits.push(SearchHit {
                    page_index: pi as u16,
                    char_start: start,
                    char_len: needle.len(),
                    rect,
                });
                start += needle.len();
            } else {
                start += 1;
            }
        }
    }
    Ok(hits)
}

fn fold(c: char, case_sensitive: bool) -> char {
    if case_sensitive {
        c
    } else {
        // Hạ thường đơn giản; với ASCII là đủ, Unicode dùng to_lowercase ký tự đầu.
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// Khung bao hợp của các ký tự [start, start+len) trên trang.
fn char_range_rect(text: &PdfPageText, start: usize, len: usize) -> Option<Rect> {
    let mut acc: Option<Rect> = None;
    for ch in text.chars().iter() {
        let idx = ch.index();
        if idx < start || idx >= start + len {
            continue;
        }
        if let Ok(b) = ch.tight_bounds() {
            let r = Rect {
                left: b.left().value,
                bottom: b.bottom().value,
                right: b.right().value,
                top: b.top().value,
            };
            acc = Some(match acc {
                None => r,
                Some(a) => Rect {
                    left: a.left.min(r.left),
                    bottom: a.bottom.min(r.bottom),
                    right: a.right.max(r.right),
                    top: a.top.max(r.top),
                },
            });
        }
    }
    acc
}
