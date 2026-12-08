//! Hồi quy cho các lỗi tìm thấy khi ném PDF DỊ DẠNG (cấu trúc sai kiểu đời
//! thực) vào engine. Mọi fixture dựng bằng byte thô ngay trong test — không
//! phụ thuộc corpus.
//!
//! 1. Outline có vòng lặp /Next hoặc /First → `meta::outline` (đường PDFium)
//!    sinh 100.000 mục rác (vài MB, treo UI một lúc).
//! 2. `/Count` của cây trang lớn hơn số trang THẬT → `page_count` nói dối,
//!    `identity_plan` dựng thừa khe, mọi thao tác Xoay/Xoá/Tách chết ở
//!    `copy_page` ("lỗi xử lý PDF (Unknown)") — tệp không dùng được nữa.
//! 3. /Dest ghi SỐ trang ngoài tài liệu → bookmark/liên kết hiện trang không
//!    tồn tại, và `set_outline` từ chối lưu CẢ cây.
//! 4. CropBox rời hẳn MediaBox → PDFium cho trang 0×0: `page_dims` trả 0 và
//!    `render_page` lỗi, trang không xem được.
//! 5. Tài liệu còn mã hoá (mật khẩu chủ sở hữu) → `split_by_bookmarks` đọc
//!    tiêu đề bookmark là BẢN MÃ: tên tệp phần tách thành rác, ranh giới sai.
//! 6. /Rect và /MediaBox ghi bằng tham chiếu gián tiếp → `list_links` bỏ hẳn
//!    liên kết và tính toạ độ theo hộp trang mặc định.
//! 7. `compare_documents` duyệt trang theo `/Count` → hỏng y như (2).

use std::path::PathBuf;

/// Dựng PDF từ bảng `(số object, thân object)` + bảng xref đúng.
fn build_pdf(objs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets: Vec<(u32, usize)> = Vec::new();
    for (n, body) in objs {
        offsets.push((*n, out.len()));
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let max = objs.iter().map(|(n, _)| *n).max().unwrap_or(0);
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", max + 1).as_bytes());
    for n in 1..=max {
        match offsets.iter().find(|(o, _)| *o == n) {
            Some((_, off)) => out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\n", max + 1).as_bytes());
    out.extend_from_slice(format!("startxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

fn obj(n: u32, body: &str) -> (u32, Vec<u8>) {
    (n, body.as_bytes().to_vec())
}

/// Stream nội dung trang đơn giản (có chữ "Hello").
fn content_obj(n: u32) -> (u32, Vec<u8>) {
    let data = b"BT /F1 24 Tf 72 700 Td (Hello) Tj ET";
    let mut v = format!("<< /Length {} >>\nstream\n", data.len()).into_bytes();
    v.extend_from_slice(data);
    v.extend_from_slice(b"\nendstream");
    (n, v)
}

const FONT: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
const PAGE: &str = "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /MediaBox [0 0 612 792] \
                    /Resources << /Font << /F1 90 0 R >> >> >>";

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().expect("workspace root")
}

fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", workspace_root());
    }
    ff_engine::bind_pdfium().expect("nạp PDFium")
}

fn write_tmp(name: &str, bytes: &[u8]) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ff_robust_{}_{name}", std::process::id()));
    std::fs::write(&p, bytes).expect("ghi fixture");
    p
}

fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ff_robust_{}_{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("tạo thư mục tạm");
    d
}

// ---------------------------------------------------------------- 1. outline vòng lặp

/// Outline có /Next trỏ ngược về anh em trước và /First trỏ về chính nút đó.
/// Trước khi sửa: `outline()` trả 100.000 mục (chặn bằng số lượng, không bằng
/// nút đã thăm). Giờ phải đúng số nút THẬT.
#[test]
fn outline_with_cyclic_next_and_first_is_not_expanded() {
    let pdf = pdfium();

    // A -> B, B.Next = A (vòng lặp anh em).
    let cyclic_next = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /Outlines 10 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, PAGE),
        content_obj(4),
        obj(10, "<< /Type /Outlines /First 11 0 R /Last 12 0 R /Count 2 >>"),
        obj(11, "<< /Title (A) /Parent 10 0 R /Next 12 0 R /Dest [3 0 R /Fit] >>"),
        obj(12, "<< /Title (B) /Parent 10 0 R /Prev 11 0 R /Next 11 0 R /Dest [3 0 R /Fit] >>"),
        obj(90, FONT),
    ]);
    let p = write_tmp("cyclic_next.pdf", &cyclic_next);
    let items = ff_engine::outline(&pdf, &p, None).expect("outline");
    assert_eq!(
        items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(),
        ["A", "B"],
        "vòng lặp /Next bị bung thành {} mục",
        items.len()
    );

    // Nút tự làm con của chính nó (vòng lặp /First).
    let cyclic_first = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /Outlines 10 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, PAGE),
        content_obj(4),
        obj(10, "<< /Type /Outlines /First 11 0 R /Last 11 0 R /Count 1 >>"),
        obj(11, "<< /Title (Self) /Parent 10 0 R /First 11 0 R /Last 11 0 R /Count 1 /Dest [3 0 R /Fit] >>"),
        obj(90, FONT),
    ]);
    let p = write_tmp("cyclic_first.pdf", &cyclic_first);
    let items = ff_engine::outline(&pdf, &p, None).expect("outline");
    assert_eq!(items.len(), 1, "vòng lặp /First bung thành {} mục", items.len());
    assert_eq!(items[0].level, 0);
}

// ---------------------------------------------------------------- 2. /Count nói dối

/// `/Count 5` nhưng chỉ có 1 trang thật: `page_count` phải trả số trang MỞ
/// ĐƯỢC, và Xoay/Tách phải chạy được thay vì chết ở `copy_page`.
#[test]
fn page_count_lies_do_not_break_organize() {
    let pdf = pdfium();
    let bytes = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 5 >>"),
        obj(3, PAGE),
        content_obj(4),
        obj(90, FONT),
    ]);
    let p = write_tmp("count5.pdf", &bytes);
    assert_eq!(ff_engine::page_count(&pdf, &p, None).expect("page_count"), 1);
    assert_eq!(ff_engine::identity_plan(&pdf, &p, None).expect("plan").len(), 1);
    let out = write_tmp("count5_rot.pdf", b"");
    ff_engine::rotate_pages(&pdf, &p, &[], 90, &out, None).expect("xoay trang");
    assert_eq!(ff_engine::page_count(&pdf, &out, None).expect("page_count"), 1);

    // Kid đầu là nút /Pages rỗng (không nạp được): 3 khai báo, 2 trang thật.
    let bytes = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [9 0 R 3 0 R 5 0 R] /Count 3 >>"),
        obj(9, "<< /Type /Pages /Parent 2 0 R /Kids [] /Count 0 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /MediaBox [0 0 200 200] >>"),
        obj(5, "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /MediaBox [0 0 300 300] >>"),
        content_obj(4),
        obj(90, FONT),
    ]);
    let p = write_tmp("broken_kid.pdf", &bytes);
    assert_eq!(ff_engine::page_count(&pdf, &p, None).expect("page_count"), 2);
    let out = write_tmp("broken_kid_rot.pdf", b"");
    ff_engine::rotate_pages(&pdf, &p, &[], 90, &out, None).expect("xoay trang");

    // Không còn trang nào nạp được → 0, không phải con số trong /Count.
    let bytes = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [5 0 R] /Count 2 >>"),
        obj(5, "<< /Type /Pages /Parent 2 0 R /Kids [2 0 R] /Count 1 >>"),
        content_obj(4),
        obj(90, FONT),
    ]);
    let p = write_tmp("cyclic_tree.pdf", &bytes);
    assert_eq!(ff_engine::page_count(&pdf, &p, None).expect("page_count"), 0);
}

// ---------------------------------------------------------------- 3. /Dest số ngoài tài liệu

/// `/Dest [999999 /XYZ …]`: số trang ngoài tài liệu → không có đích, và cây
/// bookmark vẫn LƯU LẠI được (trước đây `set_outline` từ chối cả cây).
#[test]
fn out_of_range_integer_dest_is_dropped_and_outline_still_saves() {
    let bytes = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /Outlines 10 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /MediaBox [0 0 612 792] /Annots [20 0 R] >>"),
        content_obj(4),
        obj(10, "<< /Type /Outlines /First 11 0 R /Last 11 0 R /Count 1 >>"),
        obj(11, "<< /Title (Far) /Parent 10 0 R /Dest [999999 /XYZ 0 700 0] >>"),
        obj(20, "<< /Type /Annot /Subtype /Link /Rect [10 10 100 100] /Dest [4242 /XYZ 0 700 0] >>"),
        obj(90, FONT),
    ]);
    let p = write_tmp("dest_far.pdf", &bytes);

    let tree = ff_engine::get_outline(&p).expect("get_outline");
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0].title, "Far");
    assert_eq!(tree[0].page_index, None, "trang 1000000 không có trong tài liệu 1 trang");

    let links = ff_engine::list_links(&p).expect("list_links");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].dest_page, None, "liên kết trỏ tới trang 4243 không tồn tại");

    // Đường PDFium (mục lục chỉ để xem) cũng không được mời nhảy tới trang ma:
    // PDFium cắt 999999 thành một chỉ số bừa (16959) thay vì báo "không có".
    let pdf = pdfium();
    let items = ff_engine::outline(&pdf, &p, None).expect("outline");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].page_index, None, "mục lục trỏ tới trang không tồn tại");

    // Luồng UI: đọc cây → sửa → lưu. Trước khi sửa, bước lưu hỏng hoàn toàn.
    let out = write_tmp("dest_far_saved.pdf", b"");
    ff_engine::set_outline(&p, &out, &tree).expect("lưu lại cây bookmark đã đọc");
    assert_eq!(ff_engine::get_outline(&out).expect("đọc lại").len(), 1);

    // Số trang HỢP LỆ dạng số nguyên vẫn phải giải đúng.
    let bytes = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /Outlines 10 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>"),
        obj(3, PAGE),
        obj(5, PAGE),
        content_obj(4),
        obj(10, "<< /Type /Outlines /First 11 0 R /Last 11 0 R /Count 1 >>"),
        obj(11, "<< /Title (IntDest) /Parent 10 0 R /Dest [1 /XYZ null 700 null] >>"),
        obj(90, FONT),
    ]);
    let p = write_tmp("dest_int_ok.pdf", &bytes);
    let tree = ff_engine::get_outline(&p).expect("get_outline");
    assert_eq!(tree[0].page_index, Some(1), "số trang trong dải phải giữ nguyên");
}

// ---------------------------------------------------------------- 4. CropBox rời MediaBox

/// CropBox [2000 2000 3000 3000] trên trang A4: PDFium giao ra hộp rỗng.
/// `page_dims` phải trả kích thước MediaBox và trang phải render được.
#[test]
fn cropbox_disjoint_from_mediabox_still_renders() {
    let pdf = pdfium();
    let bytes = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /MediaBox [0 0 612 792] \
             /CropBox [2000 2000 3000 3000] /Resources << /Font << /F1 90 0 R >> >> >>",
        ),
        content_obj(4),
        obj(90, FONT),
    ]);
    let p = write_tmp("crop_outside.pdf", &bytes);

    let dims = ff_engine::page_dims(&pdf, &p, None).expect("page_dims");
    assert_eq!(dims.len(), 1);
    assert!(
        dims[0].width_pt > 0.0 && dims[0].height_pt > 0.0,
        "trang 0×0 gửi lên viewer: {:?}",
        dims[0]
    );
    assert_eq!((dims[0].width_pt, dims[0].height_pt), (612.0, 792.0));

    let png = write_tmp("crop_outside.png", b"");
    let img = ff_engine::render_page_png(&pdf, &p, 0, &png, 200, None).expect("render trang");
    assert_eq!(img.width, 200);
    assert!(img.height > 0);
}

// ---------------------------------------------------------------- 5. tách tệp còn mã hoá

/// Tệp mã hoá CHỈ có mật khẩu chủ sở hữu vẫn mở xem được; lopdf KHÔNG tự giải mã
/// mọi thuật toán, nên outline phải đọc qua bản giải mã (không được ra tên tệp rác
/// / ranh giới trang sai). Từ vòng 4: tách ĐƯỢC, tên theo tiêu đề thật, các phần
/// giữ mã hoá (xem thêm fix4_split_text.rs); tệp cần mật khẩu MỞ mà không có mật
/// khẩu vẫn bị từ chối rõ ràng.
#[test]
fn split_by_bookmarks_refuses_encrypted_document() {
    let pdf = pdfium();
    let bytes = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /Outlines 10 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>"),
        obj(3, PAGE),
        obj(5, PAGE),
        content_obj(4),
        obj(10, "<< /Type /Outlines /First 11 0 R /Last 12 0 R /Count 2 >>"),
        obj(11, "<< /Title (Phan mot) /Parent 10 0 R /Next 12 0 R /Dest [3 0 R /Fit] >>"),
        obj(12, "<< /Title (Phan hai) /Parent 10 0 R /Prev 11 0 R /Dest [5 0 R /Fit] >>"),
        obj(90, FONT),
    ]);
    let plain = write_tmp("to_encrypt.pdf", &bytes);
    let enc = write_tmp("encrypted.pdf", b"");
    // Chỉ mật khẩu chủ sở hữu → mở không cần mật khẩu, nhưng chuỗi vẫn mã hoá.
    if ff_engine::encrypt_with_password(&plain, &enc, "", "chu-so-huu").is_err() {
        eprintln!("bỏ qua: không chạy được qpdf");
        return;
    }
    let dir = tmp_dir("split_enc");

    let outs = ff_engine::split_by_bookmarks(&pdf, &enc, &dir, "base", None).expect("tách tệp owner-only");
    let enc_names: Vec<String> = outs
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(enc_names, ["Phan mot.pdf", "Phan hai.pdf"], "tên phải là tiêu đề thật, không phải bản mã");
    for o in &outs {
        let raw = std::fs::read(o).unwrap();
        assert!(raw.windows(8).any(|w| w == b"/Encrypt"), "phần tách phải giữ mã hoá: {}", o.display());
    }

    // Có mật khẩu MỞ tài liệu mà không đưa mật khẩu → vẫn từ chối, không ghi tệp.
    let locked = write_tmp("encrypted_user.pdf", b"");
    if ff_engine::encrypt_with_password(&plain, &locked, "mo-tai-lieu", "chu-so-huu").is_ok() {
        let dir_l = tmp_dir("split_enc_locked");
        let err = ff_engine::split_by_bookmarks(&pdf, &locked, &dir_l, "base", None)
            .expect_err("tách tệp cần mật khẩu mở phải báo lỗi");
        assert!(err.to_string().contains("mã hoá"), "thông báo lỗi khó hiểu: {err}");
        assert_eq!(std::fs::read_dir(&dir_l).unwrap().count(), 0, "đã ghi ra tệp dù lỗi");
    }

    // Bản KHÔNG mã hoá vẫn tách bình thường, tên tệp theo tiêu đề thật.
    let dir2 = tmp_dir("split_plain");
    let outs = ff_engine::split_by_bookmarks(&pdf, &plain, &dir2, "base", None).expect("tách");
    let names: Vec<String> = outs
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["Phan mot.pdf", "Phan hai.pdf"]);
}

// ---------------------------------------------------------------- 6. số gián tiếp trong hộp

/// /MediaBox và /Rect có phần tử là tham chiếu gián tiếp (vài bộ sinh PDF ghi
/// như vậy): liên kết vẫn phải liệt kê được, với toạ độ theo hộp trang THẬT.
#[test]
fn indirect_numbers_in_rect_and_mediabox() {
    // Trang gốc ở (100, 50), cao 400 → liên kết user [120 70 220 170] phải ra
    // toạ độ hiển thị [20 20 120 120].
    let bytes = build_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /MediaBox [50 0 R 51 0 R 52 0 R 53 0 R] \
             /Annots [20 0 R] /Resources << /Font << /F1 90 0 R >> >> >>",
        ),
        content_obj(4),
        obj(20, "<< /Type /Annot /Subtype /Link /Rect 21 0 R /A << /S /URI /URI (http://x) >> >>"),
        obj(21, "[120 70 220 170]"),
        obj(50, "100"),
        obj(51, "50"),
        obj(52, "400"),
        obj(53, "450"),
        obj(90, FONT),
    ]);
    let p = write_tmp("indirect_boxes.pdf", &bytes);
    let links = ff_engine::list_links(&p).expect("list_links");
    assert_eq!(links.len(), 1, "liên kết có /Rect gián tiếp bị bỏ");
    let r = links[0].rect;
    assert_eq!(
        (r.left, r.bottom, r.right, r.top),
        (20.0, 20.0, 120.0, 120.0),
        "toạ độ tính theo hộp trang mặc định thay vì /MediaBox gián tiếp: {r:?}"
    );
}

// ---------------------------------------------------------------- 7. so sánh tệp khai thừa trang

/// So sánh hai tài liệu mà một bên khai `/Count` thừa: trước đây
/// `compare_documents` duyệt theo `/Count` và chết ở "trang 1: …".
#[test]
fn compare_handles_inflated_page_count() {
    let pdf = pdfium();
    let make = |count: &str, text: &str| -> Vec<u8> {
        let data = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET");
        let mut stream = format!("<< /Length {} >>\nstream\n", data.len()).into_bytes();
        stream.extend_from_slice(data.as_bytes());
        stream.extend_from_slice(b"\nendstream");
        build_pdf(&[
            obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, format!("<< /Type /Pages /Kids [3 0 R] /Count {count} >>").into_bytes()),
            obj(3, PAGE),
            (4, stream),
            obj(90, FONT),
        ])
    };
    let a = write_tmp("cmp_a.pdf", &make("7", "Hello world"));
    let b = write_tmp("cmp_b.pdf", &make("1", "Hello there"));
    let mut progress = |_: ff_engine::CompareProgress| true;
    let res = ff_engine::compare_documents(&pdf, &a, &b, &Default::default(), &mut progress)
        .expect("so sánh tài liệu khai thừa trang");
    assert_eq!(res.page_map.len(), 1);
    assert!(!res.changes.is_empty(), "phải thấy khác biệt chữ");
}
