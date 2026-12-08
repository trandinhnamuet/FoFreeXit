//! WebView2 đôi khi không hoàn tất khởi tạo: tiến trình còn sống nhưng Tauri
//! chưa gọi setup và không có cửa sổ. Theo dõi từ một luồng độc lập để thử lại.

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    static READY: AtomicBool = AtomicBool::new(false);
    const RETRY_ENV: &str = "FOFREEXIT_STARTUP_RETRY";
    const MAX_RETRIES: u32 = 2;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    pub fn start() {
        let retry = std::env::var(RETRY_ENV).ok().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            if READY.load(Ordering::Acquire) {
                return;
            }
            if retry < MAX_RETRIES {
                if let Ok(exe) = std::env::current_exe() {
                    let mut next = Command::new(exe);
                    next.args(std::env::args_os().skip(1))
                        .env(RETRY_ENV, (retry + 1).to_string())
                        .creation_flags(CREATE_NO_WINDOW);
                    if next.spawn().is_ok() {
                        std::process::exit(0);
                    }
                }
            }
            let message: Vec<u16> = "FoFreeXit không thể khởi tạo cửa sổ. Hãy kiểm tra hoặc cập nhật Microsoft Edge WebView2 Runtime.\0"
                .encode_utf16().collect();
            let title: Vec<u16> = "FoFreeXit — lỗi khởi động\0".encode_utf16().collect();
            unsafe { MessageBoxW(std::ptr::null_mut(), message.as_ptr(), title.as_ptr(), 0x10); }
            std::process::exit(1);
        });
    }

    pub fn ready() {
        READY.store(true, Ordering::Release);
    }
}

#[cfg(windows)]
pub use windows::{ready, start};

#[cfg(not(windows))]
pub fn start() {}
#[cfg(not(windows))]
pub fn ready() {}
