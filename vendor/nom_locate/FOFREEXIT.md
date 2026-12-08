# nom_locate 5.0.0 (bản vá của FoFreeXit)

Nguồn: https://crates.io/crates/nom_locate/5.0.0 (MIT). Giấy phép gốc: ./LICENSE.

Thay đổi DUY NHẤT: `LocatedSpan::slice_by` (src/lib.rs) không còn đếm ký tự xuống dòng trong
phần bị cắt, nên `location_line()` không còn chính xác sau khi cắt. Lý do: lopdf 0.36 gọi
`take_from(offset)` trên toàn bộ tệp cho từng object và không bao giờ đọc số dòng/cột, nhưng bản
gốc tốn O(offset) cho mỗi lần cắt -> nạp PDF lớn bậc hai theo kích thước tệp.

Kích hoạt bằng `[patch.crates-io]` trong Cargo.toml của workspace gốc và của app/src-tauri.
Chỉ an toàn vì không crate nào khác trong cây phụ thuộc đọc số dòng của nom_locate.
Khi nâng lopdf, kiểm tra lại giả định này (grep location_line / get_column trong lopdf).
