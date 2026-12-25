use std::path::{Path, PathBuf};

pub fn default_export_dir() -> PathBuf {
    if let Some(dirs) = directories::UserDirs::new() {
        if let Some(dl) = dirs.download_dir() {
            if dl.exists() {
                return dl.to_path_buf();
            }
        }
        if let Some(desktop) = dirs.desktop_dir() {
            if desktop.exists() {
                return desktop.to_path_buf();
            }
        }
        return dirs.home_dir().to_path_buf();
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn reveal_in_file_manager(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn();
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let cleaned = path
            .to_string_lossy()
            .replace(['"', '\r', '\n'], "");
        if !cleaned.is_empty() {
            let _ = std::process::Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{cleaned}\""))
                .spawn();
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(parent) = path.parent() {
            let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
        }
    }
}

pub fn pick_save_file(
    title: &str,
    default_dir: Option<&Path>,
    default_name: &str,
) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos::pick_save_file(title, default_dir, default_name)
    }

    #[cfg(target_os = "windows")]
    {
        windows::pick_save_file(title, default_dir, default_name)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        linux::pick_save_file(title, default_dir, default_name)
    }
}

pub fn pick_open_file(title: &str, default_dir: Option<&Path>) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos::pick_open_file(title, default_dir)
    }

    #[cfg(target_os = "windows")]
    {
        windows::pick_open_file(title, default_dir)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        linux::pick_open_file(title, default_dir)
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::path::{Path, PathBuf};

    #[link(name = "AppKit", kind = "framework")]
    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    const NS_MODAL_RESPONSE_OK: isize = 1;

    unsafe fn cls(name: &[u8]) -> *mut c_void {
        objc_getClass(name.as_ptr() as *const c_char)
    }

    unsafe fn sel(name: &[u8]) -> *mut c_void {
        sel_registerName(name.as_ptr() as *const c_char)
    }

    unsafe fn send_ptr(obj: *mut c_void, selector: *mut c_void) -> *mut c_void {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector)
    }

    unsafe fn send_isize(obj: *mut c_void, selector: *mut c_void) -> isize {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> isize =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector)
    }

    unsafe fn send_void_ptr(obj: *mut c_void, selector: *mut c_void, arg: *mut c_void) {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector, arg);
    }

    unsafe fn send_void_bool(obj: *mut c_void, selector: *mut c_void, arg: i8) {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, i8) =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector, arg);
    }

    unsafe fn ns_string(text: &str) -> *mut c_void {
        let Ok(cstr) = CString::new(text) else {
            return std::ptr::null_mut();
        };
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        f(
            cls(b"NSString\0"),
            sel(b"stringWithUTF8String:\0"),
            cstr.as_ptr(),
        )
    }

    unsafe fn ns_url_from_path(path: &Path) -> *mut c_void {
        let Some(s) = path.to_str() else {
            return std::ptr::null_mut();
        };
        let ns_str = ns_string(s);
        if ns_str.is_null() {
            return std::ptr::null_mut();
        }
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        f(cls(b"NSURL\0"), sel(b"fileURLWithPath:\0"), ns_str)
    }

    unsafe fn path_from_ns_url(url: *mut c_void) -> Option<PathBuf> {
        if url.is_null() {
            return None;
        }
        let ns_path = send_ptr(url, sel(b"path\0"));
        if ns_path.is_null() {
            return None;
        }
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *const c_char =
            std::mem::transmute(objc_msgSend as *const ());
        let cstr = f(ns_path, sel(b"UTF8String\0"));
        if cstr.is_null() {
            return None;
        }
        CStr::from_ptr(cstr).to_str().ok().map(PathBuf::from)
    }

    pub fn pick_save_file(
        title: &str,
        default_dir: Option<&Path>,
        default_name: &str,
    ) -> Option<PathBuf> {
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let result = (|| {
                let panel = send_ptr(cls(b"NSSavePanel\0"), sel(b"savePanel\0"));
                if panel.is_null() {
                    return None;
                }
                let ns_title = ns_string(title);
                if !ns_title.is_null() {
                    send_void_ptr(panel, sel(b"setTitle:\0"), ns_title);
                }
                let ns_name = ns_string(default_name);
                if !ns_name.is_null() {
                    send_void_ptr(panel, sel(b"setNameFieldStringValue:\0"), ns_name);
                }
                if let Some(dir) = default_dir.filter(|d| d.exists()) {
                    let dir_url = ns_url_from_path(dir);
                    if !dir_url.is_null() {
                        send_void_ptr(panel, sel(b"setDirectoryURL:\0"), dir_url);
                    }
                }
                send_void_bool(panel, sel(b"setCanCreateDirectories:\0"), 1);

                if send_isize(panel, sel(b"runModal\0")) == NS_MODAL_RESPONSE_OK {
                    let url = send_ptr(panel, sel(b"URL\0"));
                    path_from_ns_url(url)
                } else {
                    None
                }
            })();
            objc_autoreleasePoolPop(pool);
            result
        }
    }

    pub fn pick_open_file(title: &str, default_dir: Option<&Path>) -> Option<PathBuf> {
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let result = (|| {
                let panel = send_ptr(cls(b"NSOpenPanel\0"), sel(b"openPanel\0"));
                if panel.is_null() {
                    return None;
                }
                let ns_title = ns_string(title);
                if !ns_title.is_null() {
                    send_void_ptr(panel, sel(b"setTitle:\0"), ns_title);
                }
                send_void_bool(panel, sel(b"setCanChooseFiles:\0"), 1);
                send_void_bool(panel, sel(b"setCanChooseDirectories:\0"), 0);
                send_void_bool(panel, sel(b"setAllowsMultipleSelection:\0"), 0);
                if let Some(dir) = default_dir.filter(|d| d.exists()) {
                    let dir_url = ns_url_from_path(dir);
                    if !dir_url.is_null() {
                        send_void_ptr(panel, sel(b"setDirectoryURL:\0"), dir_url);
                    }
                }

                if send_isize(panel, sel(b"runModal\0")) == NS_MODAL_RESPONSE_OK {
                    let url = send_ptr(panel, sel(b"URL\0"));
                    path_from_ns_url(url)
                } else {
                    None
                }
            })();
            objc_autoreleasePoolPop(pool);
            result
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    const SAVE_DIALOG_SCRIPT: &str = "\
        Add-Type -AssemblyName System.Windows.Forms; \
        $d = New-Object System.Windows.Forms.SaveFileDialog; \
        $d.Title = $env:RUMO_FD_TITLE; \
        $d.FileName = $env:RUMO_FD_NAME; \
        if (-not [string]::IsNullOrEmpty($env:RUMO_FD_DIR)) { $d.InitialDirectory = $env:RUMO_FD_DIR; } \
        $d.Filter = 'JSON / JSONL / CSV|*.json;*.jsonl;*.ndjson;*.csv|All Files|*.*'; \
        if ($d.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Write-Output $d.FileName }";

    const OPEN_DIALOG_SCRIPT: &str = "\
        Add-Type -AssemblyName System.Windows.Forms; \
        $d = New-Object System.Windows.Forms.OpenFileDialog; \
        $d.Title = $env:RUMO_FD_TITLE; \
        if (-not [string]::IsNullOrEmpty($env:RUMO_FD_DIR)) { $d.InitialDirectory = $env:RUMO_FD_DIR; } \
        $d.Filter = 'JSON / JSONL / CSV|*.json;*.jsonl;*.ndjson;*.csv|All Files|*.*'; \
        if ($d.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Write-Output $d.FileName }";

    pub fn pick_save_file(
        title: &str,
        default_dir: Option<&Path>,
        default_name: &str,
    ) -> Option<PathBuf> {
        let dir = default_dir.and_then(|d| d.to_str()).unwrap_or("");
        let out = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", SAVE_DIALOG_SCRIPT])
            .env("RUMO_FD_TITLE", title)
            .env("RUMO_FD_DIR", dir)
            .env("RUMO_FD_NAME", default_name)
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(PathBuf::from(s))
        }
    }

    pub fn pick_open_file(title: &str, default_dir: Option<&Path>) -> Option<PathBuf> {
        let dir = default_dir.and_then(|d| d.to_str()).unwrap_or("");
        let out = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", OPEN_DIALOG_SCRIPT])
            .env("RUMO_FD_TITLE", title)
            .env("RUMO_FD_DIR", dir)
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(PathBuf::from(s))
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod linux {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    pub fn pick_save_file(
        title: &str,
        default_dir: Option<&Path>,
        default_name: &str,
    ) -> Option<PathBuf> {
        let initial = default_dir
            .map(|d| d.join(default_name))
            .unwrap_or_else(|| PathBuf::from(default_name));
        let zenity = Command::new("zenity")
            .args(["--file-selection", "--save", "--confirm-overwrite", "--title", title, "--filename"])
            .arg(&initial)
            .output();
        let out = match zenity {
            Ok(out) => out,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Command::new("kdialog")
                .args(["--title", title, "--getsavefilename"])
                .arg(&initial)
                .output()
                .ok()?,
            Err(_) => return None,
        };
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() { None } else { Some(PathBuf::from(s)) }
    }

    pub fn pick_open_file(title: &str, default_dir: Option<&Path>) -> Option<PathBuf> {
        let mut cmd = Command::new("zenity");
        cmd.args(["--file-selection", "--title", title]);
        if let Some(dir) = default_dir {
            cmd.arg("--filename").arg(format!("{}/", dir.display()));
        }
        let out = match cmd.output() {
            Ok(out) => out,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut kd = Command::new("kdialog");
                kd.args(["--title", title, "--getopenfilename"]);
                if let Some(dir) = default_dir {
                    kd.arg(dir);
                } else {
                    kd.arg(".");
                }
                kd.output().ok()?
            }
            Err(_) => return None,
        };
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() { None } else { Some(PathBuf::from(s)) }
    }
}
