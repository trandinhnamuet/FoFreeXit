//! Đo & bảo vệ bộ nhớ đệm tài liệu lopdf (pdfobj::load).
//!
//! - `cache_never_serves_stale`: ghi đè CÙNG đường dẫn (kể cả giữ nguyên kích
//!   thước tệp và trong cùng một "tick" đồng hồ) → lần đọc sau phải thấy nội
//!   dung mới. Đây là bài kiểm tra an toàn quan trọng nhất của bộ nhớ đệm.
//! - `bench_load_vs_clone` (--ignored): in thời gian phân tích lần đầu so với
//!   lần sau (đã có đệm) cho từng tệp mẫu.

use std::path::{Path, PathBuf};
use std::time::Instant;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ff_perf_d1_{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

/// PDF 1 trang với /Title cho trước; `pad` để ép kích thước tệp bằng nhau.
fn make_pdf(path: &Path, title: &str, pad: usize) {
    use lopdf::{dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let content = format!("% {}\n", "x".repeat(pad));
    let cont_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Contents" => cont_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }),
    );
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    let info = doc.add_object(dictionary! { "Title" => Object::string_literal(title) });
    doc.trailer.set("Root", cat);
    doc.trailer.set("Info", info);
    doc.save(path).unwrap();
}

/// Đặt lại giờ sửa của tệp (ép trường hợp xấu nhất cho khoá dựa trên mtime).
fn set_mtime(path: &Path, t: std::time::SystemTime) {
    let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_times(std::fs::FileTimes::new().set_modified(t)).unwrap();
}

fn title_of(path: &Path) -> String {
    ff_engine::read_properties(None, path, None).unwrap().title
}

/// Ghi đè tệp rồi đọc lại — không bao giờ được trả nội dung cũ.
#[test]
fn cache_never_serves_stale() {
    let p = tmp("stale.pdf");

    // 1) Ghi A, đọc A.
    make_pdf(&p, "TITLE-A", 64);
    assert_eq!(title_of(&p), "TITLE-A");

    // 2) Ghi B với CÙNG kích thước tệp VÀ CÙNG mtime (đặt lại giờ sửa về đúng
    //    giá trị cũ) — tức khoá (đường dẫn, cỡ, giờ sửa) KHÔNG phân biệt được
    //    hai bản. Chỉ vân tay nội dung mới cứu được trường hợp này.
    let before = std::fs::metadata(&p).unwrap();
    let (len0, mt0) = (before.len(), before.modified().unwrap());
    make_pdf(&p, "TITLE-B", 64);
    set_mtime(&p, mt0);
    let after = std::fs::metadata(&p).unwrap();
    assert_eq!(after.len(), len0, "mẫu thử phải giữ nguyên cỡ tệp");
    assert_eq!(after.modified().unwrap(), mt0, "mẫu thử phải giữ nguyên giờ sửa");
    assert_eq!(title_of(&p), "TITLE-B", "đệm trả nội dung cũ: cùng cỡ + cùng mtime");

    // 3) Ghi C với cỡ khác hẳn.
    make_pdf(&p, "TITLE-C", 4096);
    assert_eq!(title_of(&p), "TITLE-C");

    // 4) Quay lại nội dung giống hệt bước 1 (cùng byte) rồi lại đổi — kiểm tra
    //    khoá không "dính" vào bản đã đệm.
    make_pdf(&p, "TITLE-A", 64);
    assert_eq!(title_of(&p), "TITLE-A");
    make_pdf(&p, "TITLE-D", 64);
    assert_eq!(title_of(&p), "TITLE-D");

    // 5) Nhiều lần liên tiếp đổi trong vòng lặp chặt (ép cùng tick đồng hồ).
    for i in 0..12 {
        let want = format!("T{i:03}");
        make_pdf(&p, &want, 64);
        assert_eq!(title_of(&p), want, "vòng {i}: đệm trả nội dung cũ");
    }

    // 6) Tệp bị xoá → lỗi, không trả bản đệm.
    std::fs::remove_file(&p).unwrap();
    assert!(ff_engine::read_properties(None, &p, None).is_err(), "tệp đã xoá vẫn đọc được từ đệm");
}

/// Hai tệp khác nhau cùng cỡ không được lẫn vào nhau.
#[test]
fn cache_distinguishes_paths() {
    let a = tmp("pa.pdf");
    let b = tmp("pb.pdf");
    make_pdf(&a, "AAAAA", 128);
    make_pdf(&b, "BBBBB", 128);
    assert_eq!(title_of(&a), "AAAAA");
    assert_eq!(title_of(&b), "BBBBB");
    assert_eq!(title_of(&a), "AAAAA");
    assert_eq!(title_of(&b), "BBBBB");
}

/// Sửa tài liệu rồi ghi ra CHÍNH tệp đó → lần đọc sau thấy bản mới.
#[test]
fn cache_invalidated_by_in_place_write() {
    let p = tmp("inplace.pdf");
    make_pdf(&p, "BEFORE", 256);
    assert_eq!(title_of(&p), "BEFORE");
    // write_properties ghi ra tệp khác rồi ta thay thế tại chỗ (như luồng Lưu).
    let out = tmp("inplace_out.pdf");
    let upd = ff_engine::DocPropsUpdate { title: Some("AFTER".into()), ..Default::default() };
    ff_engine::write_properties(&p, &out, &upd).unwrap();
    std::fs::copy(&out, &p).unwrap();
    assert_eq!(title_of(&p), "AFTER", "đệm còn giữ bản trước khi lưu");
}

/// `formx_widgets` của app bỏ phép thử "lopdf mở được chưa?" (phép thử đó phân
/// tích cả tệp rồi vứt đi) và tin vào bước chuẩn hoá qpdf bên trong
/// `pdfobj::load`. Bài này chứng minh niềm tin đó đúng: tệp có `startxref` sai
/// mà lopdf từ chối thì `list_widgets` (và các hàm đọc khác) vẫn chạy được.
#[test]
fn readers_recover_from_broken_startxref() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/sample-multipage.pdf");
    if !src.exists() {
        return;
    }
    let mut b = std::fs::read(&src).unwrap();
    let at = b
        .windows(9)
        .rposition(|w| w == b"startxref")
        .expect("tệp mẫu phải có startxref");
    // Ghi đè số offset bằng một giá trị vô nghĩa → lopdf không dựng lại được
    // bảng xref, qpdf thì sửa được.
    let mut i = at + 9;
    while i < b.len() && (b[i] == b'\r' || b[i] == b'\n' || b[i] == b' ') {
        i += 1;
    }
    let mut j = i;
    while j < b.len() && b[j].is_ascii_digit() {
        j += 1;
    }
    let bad = b"999999999";
    let digits = j - i;
    for (k, c) in bad.iter().take(digits).enumerate() {
        b[i + k] = *c;
    }
    let p = tmp("bad_startxref.pdf");
    std::fs::write(&p, &b).unwrap();

    assert!(lopdf::Document::load(&p).is_err(), "mẫu thử phải là tệp lopdf KHÔNG đọc nổi");

    // Đọc.
    assert!(ff_engine::list_widgets(&p).is_ok(), "list_widgets phải tự chuẩn hoá qua qpdf");
    assert!(ff_engine::get_outline(&p).is_ok(), "get_outline phải tự chuẩn hoá qua qpdf");
    assert!(ff_engine::list_attachments(&p).is_ok(), "list_attachments phải tự chuẩn hoá qua qpdf");
    assert!(ff_engine::read_properties(None, &p, None).is_ok(), "read_properties phải tự chuẩn hoá qua qpdf");

    // Ghi (các lệnh form của app cũng đã bỏ bước chuẩn hoá thừa ở tầng app).
    let out = tmp("bad_startxref_out.pdf");
    let nf = ff_engine::NewField {
        name: "T1".into(),
        kind: ff_engine::FieldKind::Text,
        page_index: 0,
        rect: [72.0, 700.0, 300.0, 722.0],
        value: "xin chào".into(),
        options: vec![],
    };
    ff_engine::create_form_fields(&p, std::slice::from_ref(&nf), &out).expect("create_form_fields trên tệp xref hỏng");
    assert!(std::fs::metadata(&out).unwrap().len() > 0);
    // Tệp vừa tạo đọc lại được và có đúng field vừa thêm.
    let w = ff_engine::list_widgets(&out).expect("đọc lại tệp vừa ghi");
    assert!(w.iter().any(|x| x.name == "T1"), "field vừa tạo phải có trong tệp ra");

    let out2 = tmp("bad_startxref_out2.pdf");
    let vals = [ff_engine::FieldValue { name: "T1".into(), value: "ABC".into() }];
    ff_engine::fill_form_fields(&out, &vals, &out2).expect("fill_form_fields trên tệp vừa tạo");
    let out3 = tmp("bad_startxref_out3.pdf");
    ff_engine::reset_form(&p, &out3, &[], true).expect("reset_form trên tệp xref hỏng");
    let fdf = tmp("bad_startxref.fdf");
    ff_engine::export_form_data(&p, &fdf).expect("export_form_data trên tệp xref hỏng");
}

fn corpus() -> Vec<(String, PathBuf)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus");
    let scratch = Path::new(r"C:\Users\Lecoo\AppData\Local\Temp\claude\s\187527011444\scratchpad");
    let mut v: Vec<(String, PathBuf)> = Vec::new();
    for n in ["hello.pdf", "sample-multipage.pdf", "big-1000.pdf"] {
        v.push((n.into(), root.join(n)));
    }
    for n in ["testpdfs/fw9.pdf", "testpdfs/attention.pdf", "a3/pdfs/latex2/arxiv2301.pdf",
              "a3/pdfs/tables/i1040gi.pdf", "a3/pdfs/cjk_ja/ja_wiki.pdf"] {
        v.push((n.into(), scratch.join(n)));
    }
    v.into_iter().filter(|(_, p)| p.exists()).collect()
}

/// `cargo test -p ff-engine --test perf_doc_cache -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_load_vs_clone() {
    println!("{:<34} {:>8} {:>10} {:>10} {:>10}", "tệp", "MB", "parse ms", "đệm ms", "lần/s");
    for (name, p) in corpus() {
        let mb = std::fs::metadata(&p).map(|m| m.len() as f64 / 1e6).unwrap_or(0.0);
        // parse "lạnh" đo bằng lopdf trực tiếp (không qua đệm của engine).
        let t = Instant::now();
        let d = lopdf::Document::load(&p);
        let parse = t.elapsed().as_secs_f64() * 1000.0;
        let Ok(d) = d else {
            println!("{name:<34} {mb:>8.2}   (lopdf không đọc được)");
            continue;
        };
        let t = Instant::now();
        let n = 5;
        for _ in 0..n {
            std::hint::black_box(d.clone());
        }
        let clone = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
        println!("{name:<34} {mb:>8.2} {parse:>10.1} {clone:>10.1} {:>10.1}", parse / clone.max(0.001));
    }
}

/// Đo đường đi thật của engine: cùng một tệp đọc 5 lần qua 5 lệnh sidebar.
/// `cargo test -p ff-engine --test perf_doc_cache -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_sidebar_fanout() {
    for (name, p) in corpus() {
        let mut total = 0.0;
        let mut parts = Vec::new();
        let mut one = |label: &str, f: &dyn Fn()| {
            let t = Instant::now();
            f();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            parts.push(format!("{label}={ms:.0}"));
            total += ms;
        };
        one("annot", &|| { let _ = ff_engine::list_annotations_detailed_lopdf(&p); });
        one("bm", &|| { let _ = ff_engine::get_outline(&p); });
        one("link", &|| { let _ = ff_engine::list_links(&p); });
        one("attach", &|| { let _ = ff_engine::list_attachments(&p); });
        one("formx", &|| { let _ = ff_engine::list_widgets(&p); });
        one("props", &|| { let _ = ff_engine::read_properties(None, &p, None); });
        println!("{name:<34} tổng={total:>8.0}ms  [{}]", parts.join(" "));
    }
}

/// Trích 1 ảnh ra PNG đo được ~4 s. Tách chi phí: nạp tài liệu PDFium, duyệt
/// object (list_objects làm đúng 2 việc đầu), rồi phần còn lại = đọc điểm ảnh
/// + ghi PNG.
/// `cargo test -p ff-engine --test perf_doc_cache -- --ignored --nocapture bench_extract`
#[test]
#[ignore]
fn bench_extract_image() {
    let pdfium = ff_engine::bind_pdfium().unwrap();
    let scratch = Path::new(r"C:\Users\Lecoo\AppData\Local\Temp\claude\s\187527011444\scratchpad");
    let cands = [
        scratch.join("a3/pdfs/generated/scanned.pdf"),
        scratch.join("a3/pdfs/cjk_ja/ja_wiki.pdf"),
        scratch.join("testpdfs/attention.pdf"),
    ];
    for p in cands.iter().filter(|p| p.exists()) {
        for page in 0..3u16 {
            let t = Instant::now();
            let Ok(objs) = ff_engine::list_objects(&pdfium, p, page, None) else { continue };
            let list_ms = t.elapsed().as_secs_f64() * 1000.0;
            let Some(o) = objs.iter().find(|o| matches!(o.kind, ff_engine::ObjectKind::Image)) else { continue };
            let px = o.image_px.map(|(w, h)| format!("{w}x{h}")).unwrap_or_default();
            let out = tmp("extracted.png");
            let t = Instant::now();
            let r = ff_engine::extract_image(&pdfium, p, page, o.index, &out, None);
            let ex_ms = t.elapsed().as_secs_f64() * 1000.0;
            let sz = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
            println!(
                "{:<40} trang {page} ảnh {px:<10} list_objects={list_ms:>8.0}ms  extract_image={ex_ms:>8.0}ms  png={}KB  {:?}",
                p.file_name().unwrap().to_string_lossy(), sz / 1024,
                r.map(|_| ()).map_err(|e| e.to_string())
            );
            break;
        }
    }
}

/// Tách riêng chi phí MÃ HOÁ PNG của ảnh cỡ thật: mức nén mặc định so với mức
/// "nhanh" mà app đã dùng cho ảnh trang.
/// `cargo test -p ff-engine --test perf_doc_cache -- --ignored --nocapture bench_png`
#[test]
#[ignore]
fn bench_png_encode() {
    use image::{codecs::png::{CompressionType, FilterType, PngEncoder}, ImageEncoder};
    let (w, h) = (1520u32, 2239u32);
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([(x % 251) as u8, (y % 241) as u8, ((x ^ y) % 239) as u8, 255])
    });
    let p = tmp("enc.png");
    let t = Instant::now();
    img.save_with_format(&p, image::ImageFormat::Png).unwrap();
    let def = t.elapsed().as_secs_f64() * 1000.0;
    let def_kb = std::fs::metadata(&p).unwrap().len() / 1024;

    let mut buf = Vec::new();
    let t = Instant::now();
    PngEncoder::new_with_quality(&mut buf, CompressionType::Fast, FilterType::Sub)
        .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .unwrap();
    let fast = t.elapsed().as_secs_f64() * 1000.0;
    println!("PNG {w}x{h}: mặc định={def:.0}ms ({def_kb}KB)   nhanh={fast:.0}ms ({}KB)", buf.len() / 1024);
}

/// Render 1 trang nạp LẠI cả tài liệu bằng PDFium mỗi lần. Đo phần "nạp tài
/// liệu" so với phần "vẽ" để biết có đáng đệm tài liệu PDFium hay không.
/// `cargo test -p ff-engine --test perf_doc_cache -- --ignored --nocapture bench_render`
#[test]
#[ignore]
fn bench_render_load_vs_draw() {
    let pdfium = ff_engine::bind_pdfium().unwrap();
    println!("{:<34} {:>10} {:>12} {:>12}", "tệp", "nạp ms", "render x6 ms", "nạp/tổng %");
    for (name, p) in corpus() {
        // Làm nóng bộ đệm tệp của HĐH.
        let _ = ff_engine::render::page_count(&pdfium, &p, None);
        let t = Instant::now();
        let mut n = 0u32;
        for _ in 0..6 {
            if pdfium.load_pdf_from_file(&p, None).is_ok() {
                n += 1;
            }
        }
        let load6 = t.elapsed().as_secs_f64() * 1000.0;
        if n == 0 {
            println!("{name:<34}   (PDFium không mở được)");
            continue;
        }
        let t = Instant::now();
        for i in 0..6u16 {
            let _ = ff_engine::render::render_page(&pdfium, &p, i, 900, None);
        }
        let draw6 = t.elapsed().as_secs_f64() * 1000.0;
        println!("{name:<34} {:>10.1} {draw6:>12.1} {:>11.0}%", load6 / 6.0, 100.0 * load6 / draw6.max(0.001));
    }
}
