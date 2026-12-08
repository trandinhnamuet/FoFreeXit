//! Tổ chức trang (trích / xoay / xoá / sắp xếp / trộn / tách) trên tài liệu
//! chỉ có MẬT KHẨU CHỦ: PDFium dựng tài liệu MỚI nên từng cho ra bản KHÔNG mã
//! hoá — tháo sạch bảo vệ mà không báo. Nay phải giữ nguyên lớp bảo vệ của
//! nguồn. Tài liệu có mật khẩu MỞ (người dùng đã nhập mật khẩu) vẫn chạy như
//! trước (ra bản không mã hoá: không có mật khẩu rỗng để áp lại).

use std::path::{Path, PathBuf};
use std::process::Command;

use ff_engine::*;

fn workspace_root() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().expect("workspace root");
    let s = p.to_string_lossy().into_owned();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
}

fn pdfium() -> &'static pdfium_render::prelude::Pdfium {
    struct Shared(pdfium_render::prelude::Pdfium);
    unsafe impl Send for Shared {}
    unsafe impl Sync for Shared {}
    static P: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();
    &P.get_or_init(|| {
        if std::env::var("FOFREEXIT_PDFIUM_PATH").is_err() {
            std::env::set_var("FOFREEXIT_PDFIUM_PATH", workspace_root());
        }
        Shared(ff_engine::bind_pdfium().expect("nạp PDFium"))
    })
    .0
}

fn sample() -> PathBuf {
    workspace_root().join("corpus").join("sample-multipage.pdf")
}

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ff_enc2org_{}_{name}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn encrypt(src: &Path, out: &Path, user: &str, owner: &str, bits: &str, aes: bool, extra: &[&str]) -> bool {
    let Ok(qpdf) = ff_engine::find_qpdf() else { return false };
    let mut args: Vec<String> = vec!["--allow-weak-crypto".into(), "--encrypt".into(), user.into(), owner.into(), bits.into()];
    if bits == "128" {
        args.push(if aes { "--use-aes=y".into() } else { "--use-aes=n".into() });
    }
    args.extend(extra.iter().map(|s| s.to_string()));
    args.push("--".into());
    args.push(src.to_string_lossy().into_owned());
    args.push(out.to_string_lossy().into_owned());
    let _ = std::fs::remove_file(out);
    Command::new(qpdf).args(&args).status().map(|s| s.success()).unwrap_or(false) && out.exists()
}

fn encryption_of(p: &Path) -> Option<String> {
    let qpdf = ff_engine::find_qpdf().expect("qpdf");
    let out = Command::new(qpdf).args(["--show-encryption", &p.to_string_lossy()]).output().expect("qpdf");
    let s = String::from_utf8_lossy(&out.stdout).into_owned();
    if s.contains("File is not encrypted") {
        None
    } else {
        Some(s)
    }
}

fn enc_signature(p: &Path) -> Option<String> {
    let s = encryption_of(p)?;
    Some(
        s.lines()
            .filter(|l| l.starts_with("R =") || l.starts_with("P =") || l.contains("encryption method"))
            .collect::<Vec<_>>()
            .join(" | "),
    )
}

/// `qpdf --check` phải sạch (không lỗi) và owner password cũ còn hiệu lực.
fn assert_valid_and_owner_kept(out: &Path, what: &str) {
    let qpdf = find_qpdf().unwrap();
    let c = Command::new(&qpdf).args(["--password=chu-so-huu", "--check", &out.to_string_lossy()]).output().unwrap();
    assert!(
        matches!(c.status.code(), Some(0) | Some(3)),
        "{what}: qpdf --check lỗi:\n{}{}",
        String::from_utf8_lossy(&c.stdout),
        String::from_utf8_lossy(&c.stderr)
    );
    let o = Command::new(&qpdf).args(["--password=chu-so-huu", "--show-encryption", &out.to_string_lossy()]).output().unwrap();
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(s.contains("owner password"), "{what}: mất mật khẩu chủ:\n{s}");
}

const CASES: [(&str, &str, bool); 3] = [("rc4128", "128", false), ("aes128", "128", true), ("aes256", "256", true)];

fn owner_only(name: &str, bits: &str, aes: bool, file: &str) -> Option<PathBuf> {
    let enc = tmp(&format!("{file}_{name}.pdf"));
    if encrypt(&sample(), &enc, "", "chu-so-huu", bits, aes, &["--extract=n", "--modify=none"]) {
        Some(enc)
    } else {
        eprintln!("bỏ qua {name}: không chạy được qpdf");
        None
    }
}

#[test]
fn page_operations_keep_owner_password_protection() {
    let pdf = pdfium();
    let mut ran = 0;
    for (name, bits, aes) in CASES {
        let Some(enc) = owner_only(name, bits, aes, "src") else { continue };
        ran += 1;
        let want = enc_signature(&enc).expect("fixture phải mã hoá");

        let o = tmp(&format!("extract_{name}.pdf"));
        extract_pages(pdf, &enc, &[2, 0], &o, None).unwrap_or_else(|e| panic!("extract {name}: {e}"));
        assert_eq!(enc_signature(&o).as_deref(), Some(want.as_str()), "extract/{name}: RÒ RỈ bảo vệ");
        assert_valid_and_owner_kept(&o, &format!("extract/{name}"));
        assert_eq!(page_count(pdf, &o, None).unwrap(), 2);

        let o = tmp(&format!("rotate_{name}.pdf"));
        rotate_pages(pdf, &enc, &[0], 90, &o, None).unwrap_or_else(|e| panic!("rotate {name}: {e}"));
        assert_eq!(enc_signature(&o).as_deref(), Some(want.as_str()), "rotate/{name}: RÒ RỈ bảo vệ");
        assert_valid_and_owner_kept(&o, &format!("rotate/{name}"));

        let o = tmp(&format!("delete_{name}.pdf"));
        delete_pages(pdf, &enc, &[1], &o, None).unwrap_or_else(|e| panic!("delete {name}: {e}"));
        assert_eq!(enc_signature(&o).as_deref(), Some(want.as_str()), "delete/{name}: RÒ RỈ bảo vệ");
        assert_eq!(page_count(pdf, &o, None).unwrap(), 2);

        // Sắp xếp lại + trang trắng qua build_document trực tiếp.
        let o = tmp(&format!("reorder_{name}.pdf"));
        let plan = vec![PagePlanEntry::existing(2), PagePlanEntry::blank(200.0, 200.0), PagePlanEntry::existing(0)];
        build_document(pdf, &enc, &plan, &o, None).unwrap_or_else(|e| panic!("reorder {name}: {e}"));
        assert_eq!(enc_signature(&o).as_deref(), Some(want.as_str()), "reorder/{name}: RÒ RỈ bảo vệ");
        assert_valid_and_owner_kept(&o, &format!("reorder/{name}"));

        // Lưu ĐÈ chính tệp đang mở (output == input): bảo vệ vẫn phải còn.
        let inplace = tmp(&format!("inplace_{name}.pdf"));
        std::fs::copy(&enc, &inplace).unwrap();
        rotate_pages(pdf, &inplace, &[1], 180, &inplace, None).unwrap_or_else(|e| panic!("in-place {name}: {e}"));
        assert_eq!(enc_signature(&inplace).as_deref(), Some(want.as_str()), "in-place/{name}: RÒ RỈ bảo vệ");
        assert_valid_and_owner_kept(&inplace, &format!("in-place/{name}"));

        // Bookmark (đọc bằng lopdf) vẫn mang sang và đọc ra là chữ THẬT.
        let ob = get_outline(&o).expect("outline");
        assert!(ob.iter().any(|b| b.title.starts_with("Chapter")), "{name}: bookmark rác/mất: {ob:?}");
    }
    assert!(ran > 0, "không chạy được fixture nào");
}

#[test]
fn split_and_merge_keep_owner_password_protection() {
    let pdf = pdfium();
    let mut ran = 0;
    for (name, bits, aes) in CASES {
        let Some(enc) = owner_only(name, bits, aes, "sm") else { continue };
        ran += 1;
        let want = enc_signature(&enc).unwrap();

        let dir = std::env::temp_dir().join(format!("ff_enc2org_split_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let parts = split_by_page_count(pdf, &enc, 1, &dir, "p", None).expect("split");
        assert_eq!(parts.len(), 3);
        for p in &parts {
            assert_eq!(enc_signature(p).as_deref(), Some(want.as_str()), "split/{name}: RÒ RỈ bảo vệ ({})", p.display());
            assert_valid_and_owner_kept(p, &format!("split/{name}"));
        }

        // Trộn 2 tệp CÙNG lớp bảo vệ → giữ lớp bảo vệ đó.
        let enc2 = tmp(&format!("sm2_{name}.pdf"));
        assert!(encrypt(&sample(), &enc2, "", "chu-so-huu", bits, aes, &["--extract=n", "--modify=none"]));
        let o = tmp(&format!("merge_same_{name}.pdf"));
        merge_files(pdf, &[enc.clone(), enc2], &o).unwrap_or_else(|e| panic!("merge {name}: {e}"));
        assert_eq!(enc_signature(&o).as_deref(), Some(want.as_str()), "merge/{name}: RÒ RỈ bảo vệ");
        assert_eq!(page_count(pdf, &o, None).unwrap(), 6);
        assert_valid_and_owner_kept(&o, &format!("merge/{name}"));

        // Trộn tệp bảo vệ với tệp thường (hoặc bảo vệ KHÁC): không được tháo
        // âm thầm bảo vệ của tệp kia → từ chối rõ ràng, không để lại tệp ra.
        let o = tmp(&format!("merge_mixed_{name}.pdf"));
        let err = merge_files(pdf, &[enc.clone(), sample()], &o).expect_err("trộn bảo vệ + thường phải bị từ chối");
        assert!(err.to_string().contains("mã hoá"), "{name}: thông báo khó hiểu: {err}");
        assert!(!o.exists(), "{name}: vẫn ghi tệp ra dù từ chối");
        let o = tmp(&format!("merge_mixed2_{name}.pdf"));
        assert!(merge_files(pdf, &[sample(), enc.clone()], &o).is_err());
        assert!(!o.exists());
    }
    assert!(ran > 0, "không chạy được fixture nào");
}

#[test]
fn plain_and_password_opened_documents_unchanged() {
    let pdf = pdfium();
    // Tài liệu thường: ra tệp thường, như trước.
    let o = tmp("plain_extract.pdf");
    extract_pages(pdf, &sample(), &[0, 1], &o, None).unwrap();
    assert!(encryption_of(&o).is_none());
    let o = tmp("plain_merge.pdf");
    merge_files(pdf, &[sample(), sample()], &o).unwrap();
    assert!(encryption_of(&o).is_none());
    assert_eq!(page_count(pdf, &o, None).unwrap(), 6);

    // Có mật khẩu MỞ, người dùng đã nhập mật khẩu → vẫn chạy được (như trước).
    let enc = tmp("userpw.pdf");
    if !encrypt(&sample(), &enc, "mo-tai-lieu", "chu-so-huu", "256", true, &[]) {
        eprintln!("bỏ qua: không chạy được qpdf");
        return;
    }
    let o = tmp("userpw_extract.pdf");
    extract_pages(pdf, &enc, &[0, 2], &o, Some("mo-tai-lieu")).expect("tài liệu đã mở bằng mật khẩu phải chạy được");
    assert_eq!(page_count(pdf, &o, None).unwrap(), 2);
    let o = tmp("userpw_rotate.pdf");
    rotate_pages(pdf, &enc, &[], 90, &o, Some("mo-tai-lieu")).expect("xoay");
    assert_eq!(page_count(pdf, &o, None).unwrap(), 3);
}
