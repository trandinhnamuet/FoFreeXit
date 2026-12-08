//! Tài liệu MÃ HOÁ / GIỚI HẠN QUYỀN: các lệnh dùng lopdf không được
//!
//! 1. ghi ra bản ĐÃ GIẢI MÃ của tài liệu người dùng chưa mở khoá
//!    (tệp chỉ có mật khẩu chủ: lopdf tự giải bằng mật khẩu rỗng rồi GỠ
//!    `/Encrypt`, nên mọi `doc.save()` sau đó cho ra tệp KHÔNG mã hoá);
//! 2. báo "thành công" khi tài liệu còn khoá — chuỗi mới sẽ bị ghi ở dạng rõ
//!    vào tệp mã hoá và người đọc giải ra rác (mất dữ liệu âm thầm);
//! 3. hiển thị chuỗi BẢN MÃ như là Tiêu đề/Tác giả thật;
//! 4. báo sai "có mật khẩu mở tài liệu" cho tệp ai cũng mở được.
//!
//! Và ngược lại: tệp KHÔNG mã hoá, cũng như các thao tác CHỈ ĐỌC trên tệp chỉ
//! có mật khẩu chủ (người dùng mở xem được mà không cần mật khẩu), phải chạy
//! bình thường như trước.

use std::path::{Path, PathBuf};
use std::process::Command;

use ff_engine::*;

fn workspace_root() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().expect("workspace root");
    // qpdf.exe hiểu nhầm tiền tố verbatim "\\?\" của canonicalize thành UNC.
    let s = p.to_string_lossy().into_owned();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
}

/// Nạp PDFium MỘT lần cho cả tệp test và không bao giờ huỷ: `Pdfium::drop`
/// lấy khoá luồng toàn cục của pdfium-render, nên một test panic là khoá bị
/// "poison" và MỌI test sau đó panic theo — che mất lỗi thật.
fn pdfium() -> &'static pdfium_render::prelude::Pdfium {
    /// `Pdfium` không tự Send/Sync (con trỏ hàm trong Box<dyn ...>), nhưng bản
    /// dựng dùng feature `thread_safe` của pdfium-render tuần tự hoá mọi lời
    /// gọi qua khoá toàn cục, nên dùng chung giữa các luồng test là an toàn.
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
    let p = std::env::temp_dir().join(format!("ff_encg_{}_{name}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

/// Tạo bản mã hoá của `src` bằng qpdf. `user` rỗng = CHỈ mật khẩu chủ.
/// `bits`: 256 | 128 | 40. `aes`: chỉ áp dụng cho 128.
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

/// `qpdf --show-encryption` của tệp: `None` = tệp KHÔNG mã hoá.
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

/// Mọi lệnh GHI dùng lopdf trong phạm vi tài liệu/form/trợ năng.
/// Trả về (tên lệnh, kết quả, đường dẫn tệp ra).
fn run_all_writers(input: &Path, tag: &str) -> Vec<(&'static str, Result<(), String>, PathBuf)> {
    let mut out = Vec::new();
    let mut go = |name: &'static str, suffix: &str, f: &dyn Fn(&Path) -> Result<(), String>| {
        let o = tmp(&format!("{tag}_{suffix}.pdf"));
        let r = f(&o);
        out.push((name, r, o));
    };
    let es = |e: EngineError| e.to_string();
    go("sanitize_apply", "san", &|o| sanitize_document(input, o, &SanitizeOptions::default()).map(|_| ()).map_err(es));
    go("docprops_write", "props", &|o| {
        write_properties(input, o, &DocPropsUpdate { title: Some("GHI DE".into()), ..Default::default() }).map_err(es)
    });
    go("a11y_fix", "a11y", &|o| {
        fix_accessibility(input, o, &A11yFixes { lang: Some("vi-VN".into()), ..Default::default() }).map(|_| ()).map_err(es)
    });
    go("a11y_set_alt", "alt", &|o| set_alt_texts(input, o, &[]).map(|_| ()).map_err(es));
    go("security_strip_metadata", "strip", &|o| strip_metadata(input, o).map_err(es));
    go("attach_apply", "att", &|o| apply_attachment_ops(input, &[], o).map(|_| ()).map_err(es));
    go("bookmarks_set", "bm", &|o| set_outline(input, o, &[Bookmark::to_page("X", 0)]).map_err(es));
    go("links_edit", "lnk", &|o| edit_links(input, o, &[], &[]).map_err(es));
    go("formx_fill", "fill", &|o| formx::fill_form(input, &[], o).map(|_| ()).map_err(es));
    go("formx_reset", "reset", &|o| formx::reset_form(input, o, &[], true).map(|_| ()).map_err(es));
    go("formx_create_fields", "create", &|o| formx::create_fields(input, &[], o).map(|_| ()).map_err(es));
    out
}

/// Mọi lệnh CHỈ ĐỌC dùng lopdf. Trả (tên, Ok/Err).
fn run_all_readers(pdf: &pdfium_render::prelude::Pdfium, input: &Path) -> Vec<(&'static str, Result<(), String>)> {
    let es = |e: EngineError| e.to_string();
    vec![
        ("sanitize_examine", examine_document(input).map(|_| ()).map_err(es)),
        ("a11y_check", check_accessibility(pdf, input, true).map(|_| ()).map_err(es)),
        ("a11y_list_figures", list_figures(input).map(|_| ()).map_err(es)),
        ("form_list", list_form_fields(input).map(|_| ()).map_err(es)),
        ("formx_list_widgets", formx::list_widgets(input).map(|_| ()).map_err(es)),
        ("attach_list", list_attachments(input).map(|_| ()).map_err(es)),
        ("bookmarks_get", get_outline(input).map(|_| ()).map_err(es)),
        ("links_list", list_links(input).map(|_| ()).map_err(es)),
        ("formdata_export", export_form_data(input, &tmp("fdata.xfdf")).map_err(es)),
    ]
}

// ------------------------------------------------- 1. rò bản đã giải mã

/// Dòng `R = ` và `P = ` của `qpdf --show-encryption` (danh tính lớp bảo vệ).
fn enc_signature(p: &Path) -> Option<String> {
    let s = encryption_of(p)?;
    Some(
        s.lines()
            .filter(|l| l.starts_with("R =") || l.starts_with("P =") || l.contains("encryption method"))
            .collect::<Vec<_>>()
            .join(" | "),
    )
}

/// RÒ RỈ BẢN GIẢI MÃ: tệp CHỈ có mật khẩu chủ (RC4-128, AES-128 — lopdf mở
/// được bằng mật khẩu rỗng rồi GỠ `/Encrypt`) từng khiến MỌI lệnh ghi bằng
/// lopdf đẻ ra tệp KHÔNG mã hoá: người dùng "làm sạch"/"sửa thuộc tính" một
/// hợp đồng bị khoá quyền, nhận lại bản đã tháo sạch bảo vệ mà không hề được
/// báo. Nay phải giữ NGUYÊN lớp bảo vệ (cùng thuật toán + cùng cờ quyền /P).
#[test]
fn owner_password_only_writers_never_emit_a_decrypted_copy() {
    let pdf = pdfium();
    let src = sample();
    let cases: [(&str, &str, bool); 3] =
        [("rc4128", "128", false), ("aes128", "128", true), ("aes256", "256", true)];
    let mut ran = 0;
    for (name, bits, aes) in cases {
        let enc = tmp(&format!("owner_{name}.pdf"));
        // Cấm sao chép để kiểm cả việc cờ quyền /P được giữ nguyên.
        if !encrypt(&src, &enc, "", "chu-so-huu", bits, aes, &["--extract=n"]) {
            eprintln!("bỏ qua {name}: không chạy được qpdf");
            continue;
        }
        ran += 1;
        let want = enc_signature(&enc).expect("fixture phải được mã hoá");
        // Mở xem KHÔNG cần mật khẩu (đúng bản chất "chỉ mật khẩu chủ").
        assert!(pdf.load_pdf_from_file(&enc, None).is_ok(), "{name}: phải mở được không mật khẩu");

        for (cmd, res, out) in run_all_writers(&enc, &format!("owner_{name}")) {
            res.unwrap_or_else(|e| panic!("{cmd} trên {name} (chỉ mật khẩu chủ) phải chạy được: {e}"));
            assert!(out.exists(), "{cmd}/{name}: thiếu tệp ra");
            let got = enc_signature(&out).unwrap_or_else(|| {
                panic!("{cmd}/{name}: RÒ RỈ — tệp ra KHÔNG còn mã hoá ({})", out.display())
            });
            assert_eq!(got, want, "{cmd}/{name}: lớp bảo vệ của tệp ra khác bản gốc");
            // Mật khẩu chủ cũ vẫn mở được quyền (chứng minh /Encrypt là bản sao thật).
            let qpdf = find_qpdf().unwrap();
            let o = Command::new(qpdf)
                .args(["--password=chu-so-huu", "--show-encryption", &out.to_string_lossy()])
                .output()
                .expect("qpdf");
            let s = String::from_utf8_lossy(&o.stdout);
            assert!(s.contains("owner password"), "{cmd}/{name}: mất mật khẩu chủ:\n{s}");
        }
    }
    assert!(ran > 0, "không chạy được fixture nào");
}

// ------------------------------------------------- 2. tài liệu còn khoá

/// Tài liệu có MẬT KHẨU MỞ: lopdf đọc được cấu trúc nhưng mọi chuỗi là bản mã.
/// Trước đây các lệnh ghi báo THÀNH CÔNG, giữ `/Encrypt`, nhưng chuỗi mới nằm
/// ở dạng rõ → trình đọc giải mã nó thành rác (Tiêu đề người dùng gõ biến mất).
#[test]
fn locked_document_commands_refuse_instead_of_silently_corrupting() {
    let pdf = pdfium();
    let src = sample();
    let mut ran = 0;
    for (name, bits, aes) in [("rc4128", "128", false), ("aes128", "128", true), ("aes256", "256", true)] {
        let enc = tmp(&format!("user_{name}.pdf"));
        if !encrypt(&src, &enc, "mo-tai-lieu", "chu-so-huu", bits, aes, &[]) {
            eprintln!("bỏ qua {name}: không chạy được qpdf");
            continue;
        }
        ran += 1;
        assert!(pdf.load_pdf_from_file(&enc, None).is_err(), "{name}: phải cần mật khẩu");

        for (cmd, res, out) in run_all_writers(&enc, &format!("user_{name}")) {
            let err = res.expect_err(&format!("{cmd} trên {name} (có mật khẩu mở) phải bị từ chối"));
            assert!(err.contains("mã hoá"), "{cmd}/{name}: thông báo khó hiểu: {err}");
            assert!(!out.exists(), "{cmd}/{name}: vẫn ghi ra tệp dù báo lỗi");
        }
        for (cmd, res) in run_all_readers(pdf, &enc) {
            let err = res.expect_err(&format!("{cmd} trên {name} phải từ chối (chỉ đọc được bản mã)"));
            assert!(err.contains("mã hoá"), "{cmd}/{name}: thông báo khó hiểu: {err}");
        }
    }
    assert!(ran > 0, "không chạy được fixture nào");
}

// ------------------------------------------------- 3. luồng hợp lệ không gãy

/// Tệp chỉ có mật khẩu chủ MỞ XEM ĐƯỢC → các lệnh CHỈ ĐỌC phải chạy bình
/// thường (không được "sửa lỗi bảo mật" bằng cách chặn cả việc xem).
#[test]
fn owner_password_only_reads_still_work() {
    let pdf = pdfium();
    let src = sample();
    let mut ran = 0;
    for (name, bits, aes) in [("rc4128", "128", false), ("aes128", "128", true)] {
        let enc = tmp(&format!("ownerread_{name}.pdf"));
        if !encrypt(&src, &enc, "", "chu-so-huu", bits, aes, &[]) {
            continue;
        }
        ran += 1;
        for (cmd, res) in run_all_readers(pdf, &enc) {
            res.unwrap_or_else(|e| panic!("{cmd} trên tệp chỉ-mật-khẩu-chủ {name} phải chạy được: {e}"));
        }
        // Nội dung đọc ra phải THẬT, không phải bản mã.
        let n = get_outline(&enc).expect("outline");
        assert!(n.iter().any(|b| b.title.starts_with("Chapter")), "đọc ra tiêu đề rác: {n:?}");
    }
    assert!(ran > 0, "không chạy được fixture nào");
}

/// Tệp KHÔNG mã hoá: mọi lệnh ghi vẫn phải chạy y như trước.
#[test]
fn plain_document_writers_unchanged() {
    for (cmd, res, out) in run_all_writers(&sample(), "plain") {
        res.unwrap_or_else(|e| panic!("{cmd} trên tệp thường phải chạy được: {e}"));
        assert!(out.exists(), "{cmd}: thiếu tệp ra");
        assert!(encryption_of(&out).is_none(), "{cmd}: tệp thường không được tự nhiên có mã hoá");
    }
}

/// Luồng hợp lệ của tệp có mật khẩu: gỡ mật khẩu (có mật khẩu đúng) rồi mới
/// chạy lệnh — đúng như app làm khi người dùng nhập đúng mật khẩu.
#[test]
fn unlocked_copy_runs_every_command() {
    let pdf = pdfium();
    let enc = tmp("unlock_src.pdf");
    if !encrypt(&sample(), &enc, "mo-tai-lieu", "chu-so-huu", "256", true, &[]) {
        eprintln!("bỏ qua: không chạy được qpdf");
        return;
    }
    let plain = tmp("unlock_plain.pdf");
    decrypt_remove_password(&enc, "mo-tai-lieu", &plain).expect("gỡ mật khẩu");
    assert!(encryption_of(&plain).is_none(), "sau khi gỡ phải hết mã hoá");
    for (cmd, res, out) in run_all_writers(&plain, "unlocked") {
        res.unwrap_or_else(|e| panic!("{cmd} sau khi gỡ mật khẩu phải chạy được: {e}"));
        assert!(out.exists(), "{cmd}: thiếu tệp ra");
    }
    for (cmd, res) in run_all_readers(pdf, &plain) {
        res.unwrap_or_else(|e| panic!("{cmd} sau khi gỡ mật khẩu phải chạy được: {e}"));
    }
}

// ------------------------------------------------- 4. báo cáo trung thực

/// Bảng Thuộc tính của tệp còn khoá: KHÔNG được bày chuỗi bản mã ra như Tiêu
/// đề/Tác giả, nhưng vẫn phải mở được và báo đủ thông tin bảo mật + số trang.
#[test]
fn properties_of_locked_document_are_blank_not_ciphertext() {
    let pdf = pdfium();
    let titled = tmp("titled.pdf");
    write_properties(
        &sample(),
        &titled,
        &DocPropsUpdate { title: Some("BAO CAO MAT".into()), author: Some("Nguyen Van A".into()), ..Default::default() },
    )
    .expect("ghi tiêu đề");
    // Đọc bản thường: thấy đúng tiêu đề.
    let p0 = read_properties(Some(pdf), &titled, None).expect("props");
    assert_eq!(p0.title, "BAO CAO MAT");
    assert!(p0.security.is_none(), "tệp thường không có thông tin bảo mật");

    let enc = tmp("titled_locked.pdf");
    if !encrypt(&titled, &enc, "mo-tai-lieu", "chu-so-huu", "256", true, &[]) {
        eprintln!("bỏ qua: không chạy được qpdf");
        return;
    }
    let p = read_properties(Some(pdf), &enc, None).expect("đọc thuộc tính tệp khoá vẫn phải được");
    assert_eq!(p.title, "", "tiêu đề của tệp khoá phải để trống, không phải chuỗi bản mã: {:?}", p.title);
    assert_eq!(p.author, "", "tác giả: {:?}", p.author);
    assert_eq!(p.page_count, 3, "vẫn phải đếm đúng số trang");
    let s = p.security.expect("phải có thông tin bảo mật");
    assert!(s.has_user_password, "tệp này CÓ mật khẩu mở tài liệu");
    assert_eq!(s.method, "AES 256-bit");

    // Tệp chỉ-mật-khẩu-chủ: đọc ra tiêu đề THẬT và báo KHÔNG có mật khẩu mở.
    let owner = tmp("titled_owner.pdf");
    if encrypt(&titled, &owner, "", "chu-so-huu", "256", true, &[]) {
        let po = read_properties(Some(pdf), &owner, None).expect("props");
        assert_eq!(po.title, "BAO CAO MAT", "tệp mở xem được phải hiện tiêu đề thật");
        assert_eq!(po.author, "Nguyen Van A");
        let so = po.security.expect("bảo mật");
        assert!(
            !so.has_user_password,
            "tệp AES-256 chỉ có mật khẩu chủ MỞ ĐƯỢC không cần mật khẩu — không được báo là có mật khẩu mở"
        );
        assert_eq!(so.method, "AES 256-bit");
    }
}

/// `SecurityInfo` phải khớp với `qpdf --show-encryption` trên từng quyền bị
/// cấm riêng lẻ, ở cả tệp AES-256 (lopdf KHÔNG giải được) lẫn RC4-128 (lopdf
/// tự giải → trước đây phải đoán quyền qua PDFium).
#[test]
fn security_info_matches_qpdf_for_each_denied_permission() {
    let pdf = pdfium();
    let src = sample();
    let cases: [(&str, &str, fn(&SecurityInfo) -> bool, &str); 4] = [
        ("noextract", "--extract=n", |s| !s.allow_copy, "extract for any purpose: not allowed"),
        ("nomodify", "--modify=none", |s| !s.allow_modify, "modify other: not allowed"),
        ("noprint", "--print=none", |s| !s.allow_print, "print high resolution: not allowed"),
        ("noannot", "--annotate=n", |s| !s.allow_annotate, "modify annotations: not allowed"),
    ];
    let mut ran = 0;
    for (bits, aes, label) in [("256", true, "aes256"), ("128", false, "rc4128")] {
        for (name, flag, check, qline) in cases {
            let enc = tmp(&format!("perm_{label}_{name}.pdf"));
            if !encrypt(&src, &enc, "", "chu-so-huu", bits, aes, &[flag]) {
                continue;
            }
            ran += 1;
            let show = encryption_of(&enc).expect("phải mã hoá");
            assert!(show.contains(qline), "fixture {label}/{name} không cấm đúng quyền:\n{show}");
            let s = read_security(Some(pdf), &enc).expect("phải có thông tin bảo mật");
            assert!(check(&s), "{label}/{name}: engine báo sai quyền: {s:?}\nqpdf:\n{show}");
            assert!(!s.has_user_password, "{label}/{name}: không có mật khẩu mở tài liệu");
            let want = if bits == "256" { "AES 256-bit" } else { "RC4 128-bit" };
            assert_eq!(s.method, want, "{label}/{name}: sai phương thức mã hoá");
        }
    }
    assert!(ran > 0, "không chạy được fixture nào");
}

// ------------------------------------------------- 5. đường repair qua qpdf

/// `pdfobj::load` hỏng-thì-sửa-bằng-qpdf KHÔNG được dùng để "rửa" tệp mã hoá
/// thành bản giải mã: qpdf giữ nguyên `/Encrypt` khi ghi lại, tệp tạm phải bị
/// xoá, và kết quả cuối cùng vẫn mang đúng lớp bảo vệ của bản gốc.
#[test]
fn qpdf_repair_fallback_cannot_launder_an_encrypted_file() {
    let enc = tmp("repair_src.pdf");
    if !encrypt(&sample(), &enc, "", "chu-so-huu", "128", false, &[]) {
        eprintln!("bỏ qua: không chạy được qpdf");
        return;
    }
    // Phá startxref → lopdf từ chối, buộc đi nhánh repair.
    let mut bytes = std::fs::read(&enc).unwrap();
    let pos = bytes.windows(9).rposition(|w| w == b"startxref").expect("startxref");
    for b in bytes.iter_mut().skip(pos + 10).take(5) {
        *b = b'9';
    }
    let broken = tmp("repair_broken.pdf");
    std::fs::write(&broken, &bytes).unwrap();
    assert!(lopdf::Document::load(&broken).is_err(), "fixture phải làm lopdf gãy");

    let want = enc_signature(&broken).expect("tệp hỏng vẫn phải còn mã hoá");
    let out = tmp("repair_out.pdf");
    sanitize_document(&broken, &out, &SanitizeOptions::default()).expect("sửa xref rồi làm sạch");
    let got = enc_signature(&out)
        .unwrap_or_else(|| panic!("RÒ RỈ — đường repair qua qpdf cho ra bản KHÔNG mã hoá"));
    assert_eq!(got, want, "lớp bảo vệ đổi sau khi đi qua repair");

    // Không để lại bản tạm nào của tệp này trong thư mục temp.
    let left: Vec<String> = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("ff_lopdf_norm_"))
        .collect();
    assert!(left.is_empty(), "còn tệp tạm sau khi chuẩn hoá: {left:?}");
}
