//! ff-engine — engine xử lý PDF của FoFreeXit.
//!
//! Phase 1: bọc PDFium (qua crate `pdfium-render`, tải động `pdfium.dll`)
//! để mở tài liệu, đếm trang và render trang ra ảnh. Các module edit/io/font/
//! ocr... sẽ thêm dần ở các phase sau (xem docs/03-roadmap.md, 04-architecture.md).

pub mod annot;
pub mod bookmarks;
pub mod annot_ext;
pub mod compare;
pub mod compare_report;
pub mod batch;
pub mod convert;
pub mod create;
pub mod edit;
pub mod editobj;
pub mod export;
pub mod fillsign;
mod cffwrap;
mod fontfix;
mod formsurgery;
mod pagemark_cos;
mod tounicode;
pub(crate) mod fontmatch;
pub mod form;
pub mod links;
mod formap;
pub mod formdata;
pub mod formrecog;
pub mod formx;
pub mod meta;
pub mod ocr;
pub mod organize;
pub mod qpdf;
pub mod redact;
pub mod redact_search;
pub mod sanitize;
pub mod attachments;
pub mod docprops;
pub mod a11y;
pub(crate) mod pdfobj;
pub mod render;
pub mod sign;
pub mod split;
pub mod text;
pub mod watermark;

pub use annot::{
    apply_annotations, count_annotations, list_annotations, AnnotInfo, AnnotKind, AnnotSpec,
};
pub use bookmarks::{auto_bookmarks_from_headings, get_outline, set_outline, Bookmark};
pub use links::{edit_links, list_links, save_outline_and_links, LinkInfo, NewLink};
pub use split::{
    parse_page_ranges, plan_split_by_size, sanitize_file_name, split_by_bookmarks, split_by_ranges, split_by_size,
};
pub use annot_ext::{
    apply_shape_annotations, delete_annotations, list_annotations_detailed, list_annotations_detailed_lopdf, render_page_hiding,
    save_annotations, update_annotations, AnnotDetail, AnnotMeta, AnnotRef, AnnotSaveRequest,
    AnnotUpdate, ReplySpec, ShapeKind, ShapeSpec, StampSpec,
};
pub use compare::{
    compare_documents, diff_regions, Change, ChangeKind, CompareMode, CompareOptions, CompareProgress,
    CompareResult, CompareSummary, PagePair, RawImage, COMPARE_CANCELLED,
};
pub use compare_report::{export_compare_report, ReportInfo, ReportLabels, ReportStats};
pub use edit::{apply_edits, extract_image, flatten_form_xobjects, font_data, list_objects, EditOp, ObjectInfo, ObjectKind, RichSeg};
// ShapeKind/ShapeSpec của editobj (hình vẽ trong nội dung trang) trùng tên với
// annot_ext (chú thích) → re-export với tiền tố Edit.
pub use editobj::{ArrangeMode, PathStyle, ShapeKind as EditShapeKind, ShapeSpec as EditShapeSpec};
pub use meta::{doc_overview, outline, page_dims, strip_metadata, OutlineItem, PageDim};
pub use organize::{
    build_document, delete_pages, extract_pages, identity_plan, merge_files, rotate_pages,
    split_by_page_count, PagePlanEntry, PageSource,
};
pub use qpdf::{
    copy_encryption, decrypt_remove_password, decrypt_to_memory, encrypt_with_password,
    encrypt_with_password_perms, ensure_openable, find_qpdf, optimize_save, repair, Permissions,
    cleanup_repaired_temp, ensure_openable_guarded, OpenableFile,
};
pub use convert::{
    export_docx, export_docx_pages, export_images, export_text, find_soffice, office_to_pdf,
    pdf_to_docx_via_soffice, pdf_to_pptx_via_soffice,
    text_to_docx,
};
pub use form::{
    create_form_fields, export_csv, export_fdf, fill_form_fields, flatten_form, import_fdf,
    list_form_fields, parse_fdf, FieldKind, FieldValue, FormField, NewField,
};
pub use ocr::{
    find_tesseract, ocr_add_text_layer, ocr_document, ocr_images_to_pdf, ocr_page_words, ocr_page_words_ex,
    OcrOptions, OcrReport, OcrWord,
};
pub use create::{
    blank_pdf, combine_files, find_browser, html_to_pdf, image_page_count, images_to_pdf, source_kind,
    standard_page_size, text_to_pdf, CombineOptions, ImagePdfOptions, Orientation, PageSizeMode, TextPdfOptions,
};
pub use export::{
    export_html, export_page_images, export_pptx, export_rtf, export_text_range, export_tiff, export_xlsx,
    resolve_pages, subset_to_temp, HtmlMode, PptxOptions, RasterFormat,
};
pub use redact::{redact_areas, redact_areas_styled, RedactAlign, RedactStyle};
pub use redact_search::{iban_valid, luhn_valid, search_redact, RedactHit, RedactPattern, RedactSearchSpec};
pub use sanitize::{examine_document, sanitize_document, FormAction, SanitizeOptions, SanitizeReport};
pub use attachments::{
    apply_attachment_ops, extract_attachment, is_risky_file_name, list_attachments, Attachment, AttachmentOp,
};
pub use docprops::{
    read_properties, read_security, write_properties, DocProperties, DocPropsUpdate, FontInfo, InitialView,
    SecurityInfo,
};
pub use a11y::{
    check_accessibility, fix_accessibility, list_figures, set_alt_texts, A11yCheck, A11yFixes, CheckStatus, FigureInfo,
};
pub use formdata::{export_form_data, import_form_data, parse_xfdf, read_form_data};
pub use formrecog::{recognize_fields, FieldProposal};
pub use formx::{
    apply_form_changes, create_fields, fill_form, list_widgets, reset_form, ButtonAction, FieldEdit,
    FieldSpec, FillValue, WidgetInfo,
};
pub use sign::{
    build_pfx, generate_self_signed_id, generate_self_signed_pfx, identity_info, list_signature_fields,
    load_identity_file, sign_pdf, sign_pdf_ex, verify_signatures, CertDetails, Identity, IdentityInfo,
    SigAppearance, SigFieldInfo, SignRequest, SignatureCheck,
};
pub use batch::{run_batch, validate_steps, BatchEvent, BatchFileResult, BatchStep, ConvertFormat};
// MarkKind của fillsign trùng tên watermark::MarkKind → tiền tố Fill.
pub use fillsign::{apply_fill_sign, FillItem, MarkKind as FillMarkKind};
pub use render::{bind_pdfium, page_count, page_render_mismatch, render_page_png, PageImage};
pub use text::{extract_text, page_char_boxes, search, CharBox, Rect, SearchHit};
pub use watermark::{
    add_background, add_bates, add_header_footer, add_watermark, preview_page_mark, remove_page_marks,
    scan_page_marks, Anchor, BatesFormat, BatesRange, FontChoice, HeaderFooterSpec, MarkCounts, MarkKind,
    PageMarkJob, PageSubset, StampSource, TextStyle, WatermarkSpec,
};

/// Chuỗi lỗi PDFium dễ đọc. `PdfiumError` của pdfium-render in Display bằng
/// Debug (vd `IoError(Os { code: 3, kind: NotFound, ... })`); lỗi IO thì dùng
/// Display của `std::io::Error` ("The system cannot find the path…").
pub(crate) fn pdfium_msg(e: &pdfium_render::prelude::PdfiumError) -> String {
    match e {
        pdfium_render::prelude::PdfiumError::IoError(io) => io.to_string(),
        other => other.to_string(),
    }
}

/// Chuỗi lỗi hiển thị cho người dùng: thay dạng Debug thô của pdfium-render
/// (`PdfiumLibraryInternalError(⏎ FormatError,⏎)`, `IoError(Os { … })`)
/// bằng câu dễ hiểu, GIỮ từ khoá gốc trong ngoặc (UI dựa vào "PasswordError",
/// "NotFound" để phân loại lỗi), gộp khoảng trắng/xuống dòng.
pub(crate) fn humanize(msg: &str) -> String {
    use std::sync::OnceLock;
    static INTERNAL: OnceLock<regex::Regex> = OnceLock::new();
    static IO: OnceLock<regex::Regex> = OnceLock::new();
    let internal = INTERNAL.get_or_init(|| regex::Regex::new(r"PdfiumLibraryInternalError\(\s*(\w+),?\s*\)").unwrap());
    let io = IO.get_or_init(|| regex::Regex::new(r"(?s)IoError\(\s*Os\s*\{.*?kind:\s*(\w+).*?\}\s*,?\s*\)").unwrap());
    let friendly = |code: &str| -> String {
        let text = match code {
            "PasswordError" => "tệp được bảo vệ bằng mật khẩu hoặc mật khẩu không đúng",
            "FormatError" => "tệp PDF hỏng hoặc không đúng định dạng",
            "FileError" => "không đọc được tệp",
            "SecurityError" => "tệp dùng kiểu mã hoá không được hỗ trợ",
            "PageError" => "trang bị lỗi",
            "NotFound" => "không tìm thấy tệp",
            "PermissionDenied" => "không có quyền truy cập tệp (tệp đang mở ở ứng dụng khác?)",
            _ => "lỗi xử lý PDF",
        };
        format!("{text} ({code})")
    };
    let s = internal.replace_all(msg, |c: &regex::Captures| friendly(&c[1]));
    let s = io.replace_all(&s, |c: &regex::Captures| friendly(&c[1]));
    let s = s.replace("PageIndexOutOfBounds", "số trang không hợp lệ (PageIndexOutOfBounds)");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lỗi cấp engine.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("không tìm thấy thư viện PDFium. Đặt biến môi trường FOFREEXIT_PDFIUM_PATH trỏ tới thư mục chứa pdfium.dll, hoặc chạy `scripts/fetch-pdfium`. Chi tiết: {0}")]
    PdfiumNotFound(String),

    /// Lỗi xử lý tài liệu (PDFium/lopdf/qpdf…). Hiển thị qua [humanize].
    #[error("{}", humanize(.0))]
    Pdfium(String),

    /// Lỗi OCR (Tesseract) — tách khỏi `Pdfium` để thông báo không bị gắn nhầm nhãn.
    #[error("lỗi OCR: {0}")]
    Ocr(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[cfg(test)]
mod humanize_tests {
    #[test]
    fn humanize_pdfium_debug_strings() {
        let e = crate::EngineError::Pdfium("mở a.pdf: PdfiumLibraryInternalError(
    FormatError,
)".into());
        assert_eq!(e.to_string(), "mở a.pdf: tệp PDF hỏng hoặc không đúng định dạng (FormatError)");
        let e = crate::EngineError::Pdfium("PdfiumLibraryInternalError(
    PasswordError,
)".into());
        assert!(e.to_string().contains("PasswordError"));
        let e = crate::EngineError::Pdfium(
            "IoError(
    Os {
        code: 2,
        kind: NotFound,
        message: \"x\",
    },
)".into(),
        );
        assert_eq!(e.to_string(), "không tìm thấy tệp (NotFound)");
    }
}
