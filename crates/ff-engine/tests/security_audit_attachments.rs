//! Kiểm toán bảo mật — Tệp đính kèm: cảnh báo "tệp có thể chạy mã" không được
//! lách bằng cách thêm dấu chấm/khoảng trắng vào cuối tên.
//!
//! Lỗ hổng từng có: `is_risky_file_name("payload.exe.")` trả `false`, trong
//! khi Windows BỎ dấu chấm/khoảng trắng ở cuối tên khi mở tệp → người dùng mở
//! một tệp chạy được mà không hề thấy cảnh báo.

use ff_engine::is_risky_file_name;

#[test]
fn risky_name_detection_ignores_trailing_dots_and_spaces() {
    for n in [
        "payload.exe",
        "payload.exe.",
        "payload.exe..",
        "payload.exe ",
        "payload.exe. ",
        "payload.EXE.",
        "bao-cao.pdf.exe.",
        "script.ps1 ",
    ] {
        assert!(is_risky_file_name(n), "tên nguy hiểm bị bỏ sót: {n:?}");
    }
}

#[test]
fn harmless_names_stay_harmless() {
    for n in ["bao-cao.pdf", "anh.png", "du-lieu.csv", "khong-co-duoi", "a.", "", "exe"] {
        assert!(!is_risky_file_name(n), "báo động giả: {n:?}");
    }
}
