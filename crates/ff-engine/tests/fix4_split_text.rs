//! Vòng sửa 4: split_by_bookmarks cho tài liệu chỉ có mật khẩu chủ (giữ bảo vệ ở
//! mọi phần), vẫn từ chối tài liệu cần mật khẩu mở mà không có; text_copy_allowed.

use std::path::{Path, PathBuf};

use ff_engine::Bookmark;
use lopdf::{dictionary, Document, Object, Stream};

fn pdfium() -> pdfium_render::prelude::Pdfium {
    if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().unwrap();
        std::env::set_var("FOFREEXIT_PDFIUM_PATH", root);
    }
    ff_engine::bind_pdfium().expect("nạp PDFium")
}

fn tmp_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ff_fix4_{name}"));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// 4 trang, mỗi trang có dòng chữ "Page k hello"; outline: "Phan mot" → trang 1,
/// "Phan hai" → trang 3.
fn bookmarked_pdf(path: &Path) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let mut kids = Vec::new();
    for k in 1..=4 {
        let c = doc.add_object(Stream::new(
            dictionary! {},
            format!("BT /F1 18 Tf 72 700 Td (Page {k} hello) Tj ET").into_bytes(),
        ));
        let p = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Contents" => c,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        });
        kids.push(Object::Reference(p));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 4 }),
    );
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    doc.save(path).unwrap();
    ff_engine::set_outline(
        path,
        path,
        &[Bookmark::to_page("Phan mot", 0), Bookmark::to_page("Phan hai", 2)],
    )
    .unwrap();
}

fn names(outs: &[PathBuf]) -> Vec<String> {
    outs.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

#[test]
fn split_by_bookmarks_works_on_owner_only_and_keeps_protection() {
    let dir = tmp_dir("split_owner");
    let plain = dir.join("plain.pdf");
    let enc = dir.join("enc.pdf");
    bookmarked_pdf(&plain);
    ff_engine::qpdf::encrypt_with_password_perms(
        &plain,
        &enc,
        "",
        "chu-so-huu",
        ff_engine::qpdf::Permissions { allow_extract: false, ..Default::default() },
    )
    .unwrap();
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let outs = ff_engine::split_by_bookmarks(&pdfium(), &enc, &out_dir, "base", None).expect("tách tệp owner-only");
    assert_eq!(names(&outs), ["Phan mot.pdf", "Phan hai.pdf"]);
    let pages: Vec<usize> = outs
        .iter()
        .enumerate()
        .map(|(i, o)| {
            // Vẫn mã hoá, mật khẩu chủ vẫn là "chu-so-huu", cờ sao chép vẫn bị cấm.
            let raw = std::fs::read(o).unwrap();
            assert!(raw.windows(8).any(|w| w == b"/Encrypt"), "phần {i} mất mã hoá");
            let dec = dir.join(format!("dec{i}.pdf"));
            ff_engine::qpdf::decrypt_remove_password(o, "chu-so-huu", &dec).expect("mật khẩu chủ còn hiệu lực");
            let sec = ff_engine::read_security(Some(&pdfium()), o).expect("còn bảo mật");
            assert!(!sec.allow_copy, "phần {i} mất cờ cấm sao chép");
            assert!(!sec.has_user_password);
            Document::load(&dec).unwrap().get_pages().len()
        })
        .collect();
    assert_eq!(pages, [2, 2]);
    // Outline của phần tách còn đúng tiêu đề.
    let t = ff_engine::get_outline(&outs[1]).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].title, "Phan hai");
    assert_eq!(t[0].page_index, Some(0));
}

#[test]
fn split_by_bookmarks_still_refuses_user_locked_without_password() {
    let dir = tmp_dir("split_locked");
    let plain = dir.join("plain.pdf");
    let enc = dir.join("enc.pdf");
    bookmarked_pdf(&plain);
    ff_engine::qpdf::encrypt_with_password(&plain, &enc, "mat-khau-mo", "chu").unwrap();
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    for pw in [None, Some("sai-mat-khau")] {
        let err = ff_engine::split_by_bookmarks(&pdfium(), &enc, &out_dir, "base", pw)
            .expect_err("thiếu/sai mật khẩu mở phải báo lỗi");
        assert!(err.to_string().contains("mã hoá") || err.to_string().to_lowercase().contains("password") || err.to_string().contains("mật khẩu"), "{err}");
    }
    assert_eq!(std::fs::read_dir(&out_dir).unwrap().count(), 0, "đã ghi tệp dù lỗi");
}

#[test]
fn split_by_bookmarks_user_locked_with_password_gives_right_titles() {
    let dir = tmp_dir("split_locked_pw");
    let plain = dir.join("plain.pdf");
    let enc = dir.join("enc.pdf");
    bookmarked_pdf(&plain);
    ff_engine::qpdf::encrypt_with_password(&plain, &enc, "mat-khau-mo", "chu").unwrap();
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let outs = ff_engine::split_by_bookmarks(&pdfium(), &enc, &out_dir, "base", Some("mat-khau-mo")).expect("tách có mật khẩu");
    assert_eq!(names(&outs), ["Phan mot.pdf", "Phan hai.pdf"]);
}

#[test]
fn text_copy_allowed_reflects_p_bit_5_but_extract_text_still_works() {
    let dir = tmp_dir("copy_perm");
    let plain = dir.join("plain.pdf");
    bookmarked_pdf(&plain);
    let pdf = pdfium();
    assert!(ff_engine::text::text_copy_allowed(&pdf, &plain), "tệp thường: cho phép");

    let denied = dir.join("denied.pdf");
    ff_engine::qpdf::encrypt_with_password_perms(
        &plain,
        &denied,
        "",
        "chu",
        ff_engine::qpdf::Permissions { allow_extract: false, ..Default::default() },
    )
    .unwrap();
    assert!(!ff_engine::text::text_copy_allowed(&pdf, &denied), "cờ sao chép tắt phải báo false");
    // Hành vi trích text KHÔNG đổi: người dùng vẫn tìm/chọn được trên tài liệu của mình.
    let t = ff_engine::extract_text(&pdf, &denied, 0, None).unwrap();
    assert!(t.contains("Page 1 hello"), "extract_text phải vẫn hoạt động: {t:?}");

    let allowed = dir.join("allowed.pdf");
    ff_engine::qpdf::encrypt_with_password_perms(&plain, &allowed, "", "chu", Default::default()).unwrap();
    assert!(ff_engine::text::text_copy_allowed(&pdf, &allowed));
}

// RC4-128 / AES-128 / AES-256 chỉ-mật-khẩu-chủ trên mẫu thật trong corpus (chỉ ĐỌC,
// không sửa): tách theo bookmark cho đúng tên theo tiêu đề và giữ nguyên lớp bảo vệ.
// (Thay cho phần "bookmark phải từ chối" của enc2_sign_split — xem báo cáo.)
fn qpdf_enc_signature(p: &Path) -> Option<String> {
    let qpdf = ff_engine::find_qpdf().expect("qpdf");
    let out = std::process::Command::new(qpdf).args(["--show-encryption", &p.to_string_lossy()]).output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout).into_owned();
    if s.contains("File is not encrypted") {
        return None;
    }
    Some(
        s.lines()
            .filter(|l| l.starts_with("R =") || l.starts_with("P =") || l.contains("encryption method"))
            .collect::<Vec<_>>()
            .join(" | "),
    )
}

#[test]
fn split_by_bookmarks_owner_only_all_algorithms_on_corpus_sample() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().unwrap();
    let root_s = root.to_string_lossy().into_owned();
    let root = PathBuf::from(root_s.strip_prefix(r"\\?\").unwrap_or(&root_s).to_string());
    let sample = root.join("corpus").join("sample-multipage.pdf");
    if !sample.exists() {
        eprintln!("bỏ qua: không có corpus");
        return;
    }
    let dir = tmp_dir("split_algos");
    let pdf = pdfium();
    // Đối chứng không mã hoá: tên tệp mong đợi.
    let plain_out = dir.join("plain_out");
    std::fs::create_dir_all(&plain_out).unwrap();
    let want_names = names(&ff_engine::split_by_bookmarks(&pdf, &sample, &plain_out, "b", None).unwrap());
    assert!(!want_names.is_empty());
    let qpdf = ff_engine::find_qpdf().expect("qpdf");
    let mut ran = 0;
    for (name, bits, aes) in [("rc4128", "128", false), ("aes128", "128", true), ("aes256", "256", true)] {
        let enc = dir.join(format!("enc_{name}.pdf"));
        let mut args: Vec<String> =
            vec!["--allow-weak-crypto".into(), "--encrypt".into(), "".into(), "chu-so-huu".into(), bits.into()];
        if bits == "128" {
            args.push(if aes { "--use-aes=y".into() } else { "--use-aes=n".into() });
        }
        args.extend(["--extract=n".into(), "--".into(), sample.to_string_lossy().into_owned(), enc.to_string_lossy().into_owned()]);
        if !std::process::Command::new(&qpdf).args(&args).status().map(|s| s.success()).unwrap_or(false) {
            continue;
        }
        ran += 1;
        let want = qpdf_enc_signature(&enc).unwrap();
        let out_dir = dir.join(format!("out_{name}"));
        std::fs::create_dir_all(&out_dir).unwrap();
        let outs = ff_engine::split_by_bookmarks(&pdf, &enc, &out_dir, "b", None)
            .unwrap_or_else(|e| panic!("{name}: tách owner-only phải chạy: {e}"));
        assert_eq!(names(&outs), want_names, "{name}: tên tệp phải theo tiêu đề thật");
        for f in &outs {
            assert_eq!(qpdf_enc_signature(f).as_deref(), Some(want.as_str()), "{name}: RÒ RỈ bảo vệ {}", f.display());
        }
    }
    assert!(ran > 0, "không mã hoá được mẫu nào (qpdf?)");
}
