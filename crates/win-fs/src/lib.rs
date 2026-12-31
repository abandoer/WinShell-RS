//! Filesystem data layer for the Rust File Explorer (P2).
//!
//! Pure Rust + documented Win32 APIs only:
//! - `std::fs::read_dir` + `MetadataExt::file_attributes` for directory enumeration
//! - `GetLogicalDrives` / `GetDriveTypeW` for the navigation pane drive list
//! - `FileTimeToLocalFileTime` / `FileTimeToSystemTime` for Explorer-style timestamps
//!
//! All UI-facing labels are zh-CN to match the Windows 11 (26H2) baseline.

#![cfg(windows)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{
    COLORREF, CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, FILETIME, GlobalFree,
    HANDLE, HGLOBAL, HWND, LPARAM, POINT, SIZE, SYSTEMTIME, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FindClose,
    FindFirstFileW, FindNextFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileInformationByHandle,
    GetLogicalDrives, GetVolumeInformationW, OPEN_EXISTING, SetFileAttributesW, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IDataObject,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, DoDragDrop,
    IDropSource, IDropSource_Impl,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_RBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, BHID_SFUIObject, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, DROPFILES,
    DragQueryFileW, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    GCS_VERBW, HDROP, IContextMenu, IContextMenu2, IContextMenu3, IShellFolder, IShellItem,
    IShellItemArray, IShellItemImageFactory, IShellView, SHBindToParent, SHCNE_UPDATEDIR,
    SHCNF_PATHW, SHChangeNotify, SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists,
    SHDefExtractIconW, SHFILEINFOW, SHFILEOPSTRUCTW, SHFileOperationW, SHGFI_DISPLAYNAME,
    SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES, SHGSI_ICON,
    SHGSI_ICONLOCATION, SHGSI_LARGEICON, SHGetDesktopFolder, SHGetFileInfoW, SHGetStockIconInfo,
    SHMultiFileProperties, SHOP_FILEPATH, SHObjectProperties, SHParseDisplayName, SHQUERYRBINFO,
    SHQueryRecycleBinW, SHSTOCKICONINFO, SIGDN_NORMALDISPLAY, SIID_RECYCLER, SIID_RECYCLERFULL,
    SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY, SVGIO_BACKGROUND, StrCmpLogicalW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallWindowProcW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DeleteMenu,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, EnumWindows, GWLP_USERDATA,
    GWLP_WNDPROC, GetClassNameW, GetCursorPos, GetIconInfo, GetMenuItemCount, GetMenuStringW,
    GetSubMenu, GetWindowLongPtrW, HICON, HMENU, ICONINFO, InsertMenuW, IsWindow, IsWindowVisible,
    LWA_ALPHA, MENUITEMINFOW, MF_BYPOSITION, MF_CHECKED, MF_DISABLED, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MFS_ENABLED, MIIM_ID, MIIM_STATE, MSG, ModifyMenuW, PM_REMOVE,
    PeekMessageW, PostMessageW, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SetForegroundWindow,
    SetLayeredWindowAttributes, SetMenuItemInfoW, SetWindowLongPtrW, ShowWindow, TrackPopupMenuEx,
    TranslateMessage, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_MENUSELECT,
    WM_NULL, WNDPROC, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, HRESULT, Interface, PCSTR, PCWSTR};

/// Invisible top-level owner window for a native popup menu shown on a worker
/// thread. `TrackPopupMenuEx` runs a modal message pump, so its owner must not
/// be a GPUI window (whose window procedure would re-enter GPUI while its App
/// state is borrowed and abort the process).
struct PopupMenuOwner(HWND);

/// Per-menu state attached to a popup owner while a Shell `IContextMenu` is
/// active. Forwarding `WM_INITMENUPOPUP` / owner-draw messages to
/// `IContextMenu3` (or `IContextMenu2`) makes cascading third-party submenus
/// (7-Zip, TortoiseGit, "发送到", "打开方式") populate and paint correctly.
struct ShellMenuHost {
    prev_proc: isize,
    ctx2: Option<IContextMenu2>,
    ctx3: Option<IContextMenu3>,
}

unsafe extern "system" fn shell_menu_owner_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let host_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ShellMenuHost;
    if !host_ptr.is_null()
        && matches!(
            msg,
            WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR | WM_MENUSELECT
        )
    {
        let host = unsafe { &*host_ptr };
        if let Some(ctx3) = &host.ctx3 {
            let mut result = windows::Win32::Foundation::LRESULT(0);
            if unsafe { ctx3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut result)) }.is_ok() {
                return result;
            }
        } else if let Some(ctx2) = &host.ctx2
            && unsafe { ctx2.HandleMenuMsg(msg, wparam, lparam) }.is_ok()
        {
            return windows::Win32::Foundation::LRESULT(0);
        }
    }
    if !host_ptr.is_null() {
        let prev: WNDPROC = unsafe { std::mem::transmute((*host_ptr).prev_proc) };
        return unsafe { CallWindowProcW(prev, hwnd, msg, wparam, lparam) };
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

impl PopupMenuOwner {
    /// Creates the invisible owner window and subclasses it so Shell context
    /// menu messages can be forwarded to `host` for the duration of the menu.
    fn create_for_shell(screen_x: i32, screen_y: i32, host: *mut ShellMenuHost) -> Option<Self> {
        Self::create_inner(screen_x, screen_y, host)
    }

    fn create_inner(screen_x: i32, screen_y: i32, host: *mut ShellMenuHost) -> Option<Self> {
        let class: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
        let title: Vec<u16> = std::iter::once(0).collect();
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                screen_x,
                screen_y,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }
        .ok()?;
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
            if !host.is_null() {
                (*host).prev_proc = SetWindowLongPtrW(
                    hwnd,
                    GWLP_WNDPROC,
                    shell_menu_owner_proc as *const () as isize,
                );
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, host as isize);
            }
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetForegroundWindow(hwnd);
        }
        Some(Self(hwnd))
    }

    fn hwnd(&self) -> HWND {
        self.0
    }
}

impl Drop for PopupMenuOwner {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
// GetDriveTypeW return values (winbase.h; stable since Windows NT).
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;

/// One row in the Explorer details view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsEntry {
    pub name: String,
    /// Unique display label used by the Recycle Bin when several records share
    /// the same original basename (for example `dup (2).txt`). `None` means the
    /// UI should display `name`. Internal path-based operations always use
    /// `path`, never this label.
    pub display_name: Option<String>,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_system: bool,
    /// Logical size for files; 0 for directories (Explorer does not show folder sizes).
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Explorer-style zh-CN type label, e.g. `文件夹`, `应用程序`, `文本文档`.
    pub type_label: String,
    /// Original path for Recycle Bin entries (from the paired `$I` record);
    /// `None` for regular filesystem entries.
    pub origin: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Modified,
    Type,
    Size,
}

/// Explorer-style type label derived from the file extension.
pub fn type_label(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return win_locale::tr("文件夹").to_string();
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let label = match ext.as_str() {
        "exe" | "com" => win_locale::tr("应用程序"),
        "dll" | "ocx" | "drv" => win_locale::tr("应用程序扩展"),
        "sys" => win_locale::tr("系统文件"),
        "msi" => win_locale::tr("Windows Installer 包"),
        "bat" | "cmd" => win_locale::tr("Windows 批处理文件"),
        "ps1" => win_locale::tr("PowerShell 脚本"),
        "lnk" => win_locale::tr("快捷方式"),
        "txt" | "ini" | "log" | "cfg" | "conf" => win_locale::tr("文本文档"),
        "md" => win_locale::tr("MD 文件"),
        "json" => win_locale::tr("JSON 文件"),
        "doc" | "docx" | "rtf" => win_locale::tr("Word 文档"),
        "csv" => win_locale::tr("CSV 文件"),
        "xls" | "xlsx" => win_locale::tr("Excel 工作表"),
        "ppt" | "pptx" => win_locale::tr("PowerPoint 演示文稿"),
        "pdf" => win_locale::tr("PDF 文档"),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" => win_locale::tr("图片"),
        "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" => win_locale::tr("音频"),
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" => win_locale::tr("视频"),
        "zip" | "7z" | "rar" | "tar" | "gz" => win_locale::tr("压缩文件夹"),
        "iso" => win_locale::tr("光盘映像文件"),
        "xml" | "yaml" | "yml" | "toml" => win_locale::tr("配置文件"),
        _ => win_locale::tr("文件"),
    };
    label.to_string()
}

/// Lists a directory. Hidden and system entries are filtered out unless
/// `include_hidden` is true (mirrors Explorer's default "隐藏的项目" off).
pub fn list_directory(path: &Path, include_hidden: bool) -> Result<Vec<FsEntry>, u32> {
    let reader = std::fs::read_dir(path).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)?;
    let mut entries = Vec::new();
    for item in reader.flatten() {
        let name: OsString = item.file_name();
        let name = name.to_string_lossy().to_string();
        let metadata = match item.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue, // vanished or inaccessible entry
        };
        let attributes = metadata.file_attributes();
        let is_hidden = attributes & FILE_ATTRIBUTE_HIDDEN != 0;
        let is_system = attributes & FILE_ATTRIBUTE_SYSTEM != 0;
        if !include_hidden && (is_hidden || is_system) {
            continue;
        }
        let is_dir = metadata.is_dir();
        let item_path = item.path();
        entries.push(FsEntry {
            type_label: type_label(&item_path, is_dir),
            name,
            display_name: None,
            path: item_path,
            is_dir,
            is_hidden,
            is_system,
            size: if is_dir { 0 } else { metadata.len() },
            modified: metadata.modified().ok(),
            origin: None,
        });
    }
    sort_entries(&mut entries, SortKey::Name, true);
    Ok(entries)
}

/// Sorts entries with folders first (Explorer behavior), then by the requested key.
/// Ties break on case-insensitive name so the list never jitters between refreshes.
/// Explorer's localized natural name order (`StrCmpLogicalW`): numeric runs
/// compare by value (`file2` before `file10`), and locale collation applies to
/// non-ASCII names. Falls back to an ASCII case-insensitive compare only if the
/// API is somehow unavailable.
pub fn natural_name_order(left: &str, right: &str) -> std::cmp::Ordering {
    let left_wide: Vec<u16> = left.encode_utf16().chain(std::iter::once(0)).collect();
    let right_wide: Vec<u16> = right.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { StrCmpLogicalW(PCWSTR(left_wide.as_ptr()), PCWSTR(right_wide.as_ptr())) }.cmp(&0)
}

pub fn sort_entries(entries: &mut [FsEntry], key: SortKey, ascending: bool) {
    entries.sort_by(|a, b| {
        let dir_order = b.is_dir.cmp(&a.is_dir); // true (dir) first
        if dir_order != std::cmp::Ordering::Equal {
            return dir_order;
        }
        let primary = match key {
            SortKey::Name => natural_name_order(&a.name, &b.name),
            SortKey::Modified => a.modified.cmp(&b.modified),
            SortKey::Type => a.type_label.cmp(&b.type_label),
            SortKey::Size => a.size.cmp(&b.size),
        };
        let primary = if ascending {
            primary
        } else {
            primary.reverse()
        };
        primary.then_with(|| {
            // Recycle Bin records routinely share the original basename (for
            // example many `symbols.o` files from different projects). Tie-break
            // on the full original path and payload path so reloads and
            // parallel scans always produce exactly the same order.
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.origin.cmp(&b.origin))
                .then_with(|| a.path.cmp(&b.path))
        })
    });
}

/// Splits an absolute path into breadcrumb segments with cumulative paths.
/// `C:\Users\me\Docs` -> `[("C:", "C:\\"), ("Users", "C:\\Users"), ("me", ...), ("Docs", ...)]`.
pub fn breadcrumb(path: &Path) -> Vec<(String, PathBuf)> {
    let mut segments = Vec::new();
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Prefix(prefix) => {
                current.push(prefix.as_os_str());
                // `C:` alone is drive-relative; normalize the root to `C:\`.
                if let std::path::Prefix::Disk(_) = prefix.kind() {
                    current.push("\\");
                }
                segments.push((
                    prefix.as_os_str().to_string_lossy().to_string(),
                    current.clone(),
                ));
            }
            std::path::Component::RootDir => {
                if segments.is_empty() {
                    current.push("\\");
                    segments.push(("\\".to_string(), current.clone()));
                } else {
                    current.push("\\");
                }
            }
            std::path::Component::Normal(part) => {
                current.push(part);
                segments.push((part.to_string_lossy().to_string(), current.clone()));
            }
            _ => {}
        }
    }
    segments
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub letter: char,
    pub path: PathBuf,
    /// Localized drive type label (`本地磁盘`, `可移动磁盘`, `CD 驱动器`, ...).
    pub kind: &'static str,
    /// Exact Shell display name shown by Windows Explorer (`Windows (C:)`,
    /// `Data (D:)`, `娱乐 (E:)`, or `本地磁盘 (C:)` when unlabeled).
    pub display_name: String,
    /// Total capacity in bytes (0 when the volume is not ready).
    pub total_bytes: u64,
    /// Free space available to the current user in bytes.
    pub free_bytes: u64,
}

fn drive_display_name(wide_root: &[u16], letter: char, kind: &str) -> String {
    let mut info = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide_root.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_DISPLAYNAME,
        )
    };
    if ok != 0 {
        let len = info
            .szDisplayName
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(0);
        if len > 0 {
            return String::from_utf16_lossy(&info.szDisplayName[..len]);
        }
    }
    let mut volume = [0u16; 261];
    let ok = unsafe {
        GetVolumeInformationW(
            PCWSTR(wide_root.as_ptr()),
            Some(&mut volume),
            None,
            None,
            None,
            None,
        )
    }
    .is_ok();
    if ok {
        let len = volume.iter().position(|&unit| unit == 0).unwrap_or(0);
        if len > 0 {
            return format!("{} ({}:)", String::from_utf16_lossy(&volume[..len]), letter);
        }
    }
    format!("{} ({}:)", kind, letter)
}

fn drive_capacity(wide_root: &[u16]) -> (u64, u64) {
    let mut total = 0u64;
    let mut free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide_root.as_ptr()),
            None,
            Some(&mut total),
            Some(&mut free),
        )
    }
    .is_ok();
    if ok { (total, free) } else { (0, 0) }
}

/// Fixed, removable and CD-ROM drives currently present (no network/floppy noise).
pub fn logical_drives() -> Vec<DriveInfo> {
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = (b'A' + index as u8) as char;
        let root = format!("{}:\\", letter);
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let drive_type = unsafe { GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) };
        let kind = if drive_type == DRIVE_FIXED {
            win_locale::tr("本地磁盘")
        } else if drive_type == DRIVE_REMOVABLE {
            win_locale::tr("可移动磁盘")
        } else if drive_type == DRIVE_CDROM {
            win_locale::tr("CD 驱动器")
        } else {
            continue;
        };
        let display_name = drive_display_name(&wide, letter, kind);
        let (total_bytes, free_bytes) = drive_capacity(&wide);
        drives.push(DriveInfo {
            letter,
            path: PathBuf::from(root),
            kind,
            display_name,
            total_bytes,
            free_bytes,
        });
    }
    drives.sort_by_key(|d| d.letter);
    drives
}

/// Navigation pane "quick access" folders under the current user profile.
pub fn quick_access() -> Vec<(&'static str, PathBuf)> {
    let Some(profile) = std::env::var_os("USERPROFILE") else {
        return Vec::new();
    };
    let profile = PathBuf::from(profile);
    [
        (win_locale::tr("桌面"), "Desktop"),
        (win_locale::tr("下载"), "Downloads"),
        (win_locale::tr("文档"), "Documents"),
        (win_locale::tr("图片"), "Pictures"),
        (win_locale::tr("音乐"), "Music"),
        (win_locale::tr("视频"), "Videos"),
    ]
    .into_iter()
    .map(|(label, folder)| (label, profile.join(folder)))
    .filter(|(_, path)| path.is_dir())
    .collect()
}

/// Default starting folder for the Explorer window: the user's home directory.
pub fn default_folder() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| PathBuf::from(r"C:\"))
}

/// Mapped network drives currently visible (DRIVE_REMOTE), shown under "网络".
pub fn network_locations() -> Vec<DriveInfo> {
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = (b'A' + index as u8) as char;
        let root = format!("{}:\\", letter);
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let drive_type = unsafe { GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) };
        if drive_type != DRIVE_REMOTE {
            continue;
        }
        let label = win_locale::tr_format!("共享 ({}:)", letter);
        let wide_label: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
        let mut buffer = [0u16; 512];
        let mut length = buffer.len() as u32;
        let ok = unsafe {
            windows::Win32::NetworkManagement::WNet::WNetGetConnectionW(
                PCWSTR(wide_label.as_ptr()),
                Some(windows::core::PWSTR(buffer.as_mut_ptr())),
                &mut length,
            )
        }
        .is_ok();
        let kind = if ok {
            let len = buffer.iter().position(|&c| c == 0).unwrap_or(0);
            win_locale::tr_format!("网络位置 ({})", String::from_utf16_lossy(&buffer[..len]))
        } else {
            win_locale::tr("网络驱动器").to_string()
        };
        let kind: &'static str = Box::leak(kind.into_boxed_str());
        let display_name = format!("{} ({}:)", kind, letter);
        let (total_bytes, free_bytes) = drive_capacity(&wide);
        drives.push(DriveInfo {
            letter,
            path: PathBuf::from(root),
            kind,
            display_name,
            total_bytes,
            free_bytes,
        });
    }
    drives
}

/// Libraries known folder roots (Documents / Pictures / Music / Videos).
pub fn libraries() -> Vec<(&'static str, PathBuf)> {
    let Some(profile) = std::env::var_os("USERPROFILE") else {
        return Vec::new();
    };
    let profile = PathBuf::from(profile);
    [
        (win_locale::tr("文档"), "Documents"),
        (win_locale::tr("图片"), "Pictures"),
        (win_locale::tr("音乐"), "Music"),
        (win_locale::tr("视频"), "Videos"),
    ]
    .into_iter()
    .map(|(label, folder)| (label, profile.join(folder)))
    .filter(|(_, path)| path.is_dir())
    .collect()
}

/// Local OneDrive sync root if configured (env vars or default profile folder).
pub fn onedrive_folder() -> Option<PathBuf> {
    for key in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(value) = std::env::var_os(key) {
            let path = PathBuf::from(value);
            if path.is_dir() {
                return Some(path);
            }
        }
    }
    let default = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|profile| profile.join("OneDrive"));
    default.filter(|path| path.is_dir())
}

/// Location of the persisted quick-access pin list. `WIN_SHELL_QUICK_PINS`
/// overrides the default `%LOCALAPPDATA%\win-shell-rs\quick-access.txt`.
pub fn quick_pins_store_path() -> PathBuf {
    if let Some(custom) = std::env::var_os("WIN_SHELL_QUICK_PINS") {
        return PathBuf::from(custom);
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("win-shell-rs")
        .join("quick-access.txt")
}

/// Loads pinned folder paths (one absolute path per line, blank lines ignored).
pub fn load_quick_pins_from(path: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut pins: Vec<PathBuf> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let path = PathBuf::from(line);
        if !pins.contains(&path) {
            pins.push(path);
        }
    }
    pins
}

pub fn save_quick_pins_to(path: &Path, pins: &[PathBuf]) -> Result<(), u32> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)?;
    }
    let mut text = String::new();
    for pin in pins {
        text.push_str(&pin.to_string_lossy());
        text.push_str("\r\n");
    }
    std::fs::write(path, text).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)
}

pub fn load_quick_pins() -> Vec<PathBuf> {
    load_quick_pins_from(&quick_pins_store_path())
}

pub fn save_quick_pins(pins: &[PathBuf]) -> Result<(), u32> {
    save_quick_pins_to(&quick_pins_store_path(), pins)
}

fn view_prefs_store_path() -> PathBuf {
    if let Some(custom) = std::env::var_os("WIN_SHELL_VIEW_PREFS") {
        return PathBuf::from(custom);
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("win-shell-rs")
        .join("view-prefs.txt")
}

/// Loads persisted `(view mode key, zoom index)`; falls back to details/100%.
pub fn load_view_prefs_from(path: &Path) -> (String, i32) {
    let (mode, zoom, _, _) = load_view_prefs_ext_from(path);
    (mode, zoom)
}

/// Loads persisted view preferences including the two background View-menu
/// toggles (`自动排列图标` / `将图标与网格对齐`). Old preference files without
/// those keys default to enabled like Explorer.
pub fn load_view_prefs_ext_from(path: &Path) -> (String, i32, bool, bool) {
    let mut mode = "details".to_string();
    let mut zoom = 2i32;
    let mut auto_arrange = true;
    let mut align_to_grid = true;
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("mode=") {
                let value = value.trim();
                if matches!(value, "icons" | "list" | "details" | "tiles" | "content") {
                    mode = value.to_string();
                }
            } else if let Some(value) = line.strip_prefix("zoom=")
                && let Ok(index) = value.trim().parse::<i32>()
            {
                zoom = index.clamp(0, 5);
            } else if let Some(value) = line.strip_prefix("auto_arrange=") {
                auto_arrange = value.trim() != "0";
            } else if let Some(value) = line.strip_prefix("align_to_grid=") {
                align_to_grid = value.trim() != "0";
            }
        }
    }
    (mode, zoom, auto_arrange, align_to_grid)
}

pub fn save_view_prefs_to(path: &Path, mode: &str, zoom: i32) -> Result<(), u32> {
    save_view_prefs_ext_to(path, mode, zoom, true, true)
}

pub fn save_view_prefs_ext_to(
    path: &Path,
    mode: &str,
    zoom: i32,
    auto_arrange: bool,
    align_to_grid: bool,
) -> Result<(), u32> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)?;
    }
    let text = format!(
        "mode={mode}\r\nzoom={}\r\nauto_arrange={}\r\nalign_to_grid={}\r\n",
        zoom.clamp(0, 5),
        if auto_arrange { 1 } else { 0 },
        if align_to_grid { 1 } else { 0 },
    );
    std::fs::write(path, text).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)
}

pub fn load_view_prefs() -> (String, i32) {
    load_view_prefs_from(&view_prefs_store_path())
}

pub fn save_view_prefs(mode: &str, zoom: i32) -> Result<(), u32> {
    save_view_prefs_to(&view_prefs_store_path(), mode, zoom)
}

pub fn load_view_prefs_ext() -> (String, i32, bool, bool) {
    load_view_prefs_ext_from(&view_prefs_store_path())
}

pub fn save_view_prefs_ext(
    mode: &str,
    zoom: i32,
    auto_arrange: bool,
    align_to_grid: bool,
) -> Result<(), u32> {
    save_view_prefs_ext_to(
        &view_prefs_store_path(),
        mode,
        zoom,
        auto_arrange,
        align_to_grid,
    )
}

/// Breadth-first background search of `root` and its subdirectories, matching
/// case-insensitive substrings of the entry name. Cancellation is checked per item.
pub fn search_recursive(
    root: &Path,
    query: &str,
    include_hidden: bool,
    max_results: usize,
    cancel: &AtomicBool,
) -> Vec<FsEntry> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() || max_results == 0 || cancel.load(Ordering::SeqCst) {
        return Vec::new();
    }
    let mut results = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back(root.to_path_buf());
    'outer: while let Some(dir) = queue.pop_front() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Ok(reader) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in reader.flatten() {
            if cancel.load(Ordering::SeqCst) {
                break 'outer;
            }
            let Ok(metadata) = item.metadata() else {
                continue;
            };
            let attributes = metadata.file_attributes();
            let is_hidden = attributes & FILE_ATTRIBUTE_HIDDEN != 0;
            let is_system = attributes & FILE_ATTRIBUTE_SYSTEM != 0;
            if !include_hidden && (is_hidden || is_system) {
                continue;
            }
            let item_path = item.path();
            let name = item.file_name().to_string_lossy().to_string();
            let is_dir = metadata.is_dir();
            if name.to_lowercase().contains(&needle) {
                results.push(FsEntry {
                    type_label: type_label(&item_path, is_dir),
                    name,
                    display_name: None,
                    path: item_path.clone(),
                    is_dir,
                    is_hidden,
                    is_system,
                    size: if is_dir { 0 } else { metadata.len() },
                    modified: metadata.modified().ok(),
                    origin: None,
                });
                if results.len() >= max_results {
                    break 'outer;
                }
            }
            if is_dir && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                queue.push_back(item_path);
            }
        }
    }
    sort_entries(&mut results, SortKey::Name, true);
    results
}

/// Level-parallel breadth-first search (same results as [`search_recursive`]).
/// Directories at each tree level are distributed across up to 8 worker
/// threads; cancellation is checked per entry. Returns `(entries, scanned)`.
pub fn search_recursive_parallel(
    root: &Path,
    query: &str,
    include_hidden: bool,
    max_results: usize,
    cancel: &AtomicBool,
) -> (Vec<FsEntry>, usize) {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() || max_results == 0 || cancel.load(Ordering::SeqCst) {
        return (Vec::new(), 0);
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 8);
    let mut level = vec![root.to_path_buf()];
    let mut results: Vec<FsEntry> = Vec::new();
    let mut scanned = 0usize;
    while !level.is_empty() && results.len() < max_results && !cancel.load(Ordering::SeqCst) {
        let next_index = AtomicUsize::new(0);
        let worker_count = workers.min(level.len().max(1));
        let level_ref = &level;
        let partials: Vec<(Vec<FsEntry>, Vec<PathBuf>, usize)> = std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(worker_count);
            for _ in 0..worker_count {
                let next_index = &next_index;
                let needle = &needle;
                handles.push(scope.spawn(move || {
                    let mut hits = Vec::new();
                    let mut dirs = Vec::new();
                    let mut count = 0usize;
                    loop {
                        if cancel.load(Ordering::SeqCst) {
                            break;
                        }
                        let index = next_index.fetch_add(1, Ordering::SeqCst);
                        let Some(dir) = level_ref.get(index) else {
                            break;
                        };
                        let Ok(reader) = std::fs::read_dir(dir) else {
                            continue;
                        };
                        for item in reader.flatten() {
                            if cancel.load(Ordering::SeqCst) {
                                break;
                            }
                            let Ok(metadata) = item.metadata() else {
                                continue;
                            };
                            count += 1;
                            let attributes = metadata.file_attributes();
                            let is_hidden = attributes & FILE_ATTRIBUTE_HIDDEN != 0;
                            let is_system = attributes & FILE_ATTRIBUTE_SYSTEM != 0;
                            if !include_hidden && (is_hidden || is_system) {
                                continue;
                            }
                            let item_path = item.path();
                            let name = item.file_name().to_string_lossy().to_string();
                            let is_dir = metadata.is_dir();
                            if hits.len() < max_results && name.to_lowercase().contains(needle) {
                                hits.push(FsEntry {
                                    type_label: type_label(&item_path, is_dir),
                                    name,
                                    display_name: None,
                                    path: item_path.clone(),
                                    is_dir,
                                    is_hidden,
                                    is_system,
                                    size: if is_dir { 0 } else { metadata.len() },
                                    modified: metadata.modified().ok(),
                                    origin: None,
                                });
                            }
                            if is_dir && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                                dirs.push(item_path);
                            }
                        }
                    }
                    (hits, dirs, count)
                }));
            }
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap_or_default())
                .collect()
        });
        level.clear();
        for (hits, dirs, count) in partials {
            scanned += count;
            results.extend(hits);
            level.extend(dirs);
        }
    }
    sort_entries(&mut results, SortKey::Name, true);
    results.truncate(max_results);
    (results, scanned)
}

fn env_root_list(var: &str) -> Option<Vec<PathBuf>> {
    let value = std::env::var_os(var)?;
    let roots: Vec<PathBuf> = value
        .to_string_lossy()
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .collect();
    (!roots.is_empty()).then_some(roots)
}

fn fs_entry_from_metadata(path: PathBuf, metadata: &std::fs::Metadata, is_dir: bool) -> FsEntry {
    let attributes = metadata.file_attributes();
    FsEntry {
        name: path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default(),
        type_label: type_label(&path, is_dir),
        display_name: None,
        path,
        is_dir,
        is_hidden: attributes & FILE_ATTRIBUTE_HIDDEN != 0,
        is_system: attributes & FILE_ATTRIBUTE_SYSTEM != 0,
        size: if is_dir { 0 } else { metadata.len() },
        modified: metadata.modified().ok(),
        origin: None,
    }
}

/// Recent files shown on the Explorer Home view. Scans the quick-access
/// folders (or `WIN_SHELL_RECENT_ROOTS` when set for tests) up to depth 2,
/// skipping hidden/system entries and reparse points, newest first.
pub fn recent_files_with_roots(roots: &[PathBuf], limit: usize) -> Vec<FsEntry> {
    if limit == 0 {
        return Vec::new();
    }
    const MAX_SCAN: usize = 6000;
    const MAX_DEPTH: u32 = 2;
    let mut found = Vec::new();
    let mut queue: VecDeque<(PathBuf, u32)> = roots
        .iter()
        .filter(|root| root.is_dir())
        .map(|root| (root.clone(), 0))
        .collect();
    let mut scanned = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(reader) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in reader.flatten() {
            if scanned >= MAX_SCAN {
                break;
            }
            scanned += 1;
            let Ok(metadata) = item.metadata() else {
                continue;
            };
            let attributes = metadata.file_attributes();
            if attributes & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0 {
                continue;
            }
            let item_path = item.path();
            let is_dir = metadata.is_dir();
            if is_dir {
                if depth < MAX_DEPTH && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                    queue.push_back((item_path, depth + 1));
                }
            } else {
                found.push(fs_entry_from_metadata(item_path, &metadata, false));
            }
        }
    }
    found.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.name.cmp(&b.name))
    });
    found.truncate(limit);
    found
}

pub fn recent_files(limit: usize) -> Vec<FsEntry> {
    let roots = env_root_list("WIN_SHELL_RECENT_ROOTS")
        .unwrap_or_else(|| quick_access().into_iter().map(|(_, path)| path).collect());
    recent_files_with_roots(&roots, limit)
}

fn is_gallery_image(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "jfif" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "heic" | "avif"
    )
}

/// Gallery view entries: images below the Pictures folder (or
/// `WIN_SHELL_GALLERY_ROOTS` when set for tests) up to depth 4, newest first.
pub fn gallery_entries_with_roots(roots: &[PathBuf], limit: usize) -> Vec<FsEntry> {
    if limit == 0 {
        return Vec::new();
    }
    const MAX_SCAN: usize = 8000;
    const MAX_DEPTH: u32 = 4;
    let mut found = Vec::new();
    let mut queue: VecDeque<(PathBuf, u32)> = roots
        .iter()
        .filter(|root| root.is_dir())
        .map(|root| (root.clone(), 0))
        .collect();
    let mut scanned = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(reader) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in reader.flatten() {
            if scanned >= MAX_SCAN {
                break;
            }
            scanned += 1;
            let Ok(metadata) = item.metadata() else {
                continue;
            };
            let attributes = metadata.file_attributes();
            if attributes & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0 {
                continue;
            }
            let item_path = item.path();
            if metadata.is_dir() {
                if depth < MAX_DEPTH && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                    queue.push_back((item_path, depth + 1));
                }
            } else if is_gallery_image(&item_path) {
                found.push(fs_entry_from_metadata(item_path, &metadata, false));
            }
        }
    }
    found.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.name.cmp(&b.name))
    });
    found.truncate(limit);
    found
}

pub fn gallery_entries(limit: usize) -> Vec<FsEntry> {
    let roots = env_root_list("WIN_SHELL_GALLERY_ROOTS").unwrap_or_else(|| {
        let mut roots = Vec::new();
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let pictures = PathBuf::from(profile).join("Pictures");
            if pictures.is_dir() {
                roots.push(pictures);
            }
        }
        if let Some(onedrive) = onedrive_folder() {
            let pictures = onedrive.join("Pictures");
            if pictures.is_dir() && !roots.contains(&pictures) {
                roots.push(pictures);
            }
        }
        roots
    });
    gallery_entries_with_roots(&roots, limit)
}

fn parse_recycle_info(bytes: &[u8]) -> Option<(u64, Option<SystemTime>, String)> {
    if bytes.len() < 24 {
        return None;
    }
    let version = u64::from_le_bytes(bytes[0..8].try_into().ok()?);
    let size = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let ticks = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
    let modified = ticks
        .checked_sub(116_444_736_000_000_000u64)
        .map(|delta| UNIX_EPOCH + std::time::Duration::from_nanos(delta.saturating_mul(100)));
    if version >= 2 && bytes.len() >= 28 {
        let chars = u32::from_le_bytes(bytes[24..28].try_into().ok()?) as usize;
        let needed = 28usize.saturating_add(chars.saturating_mul(2));
        if chars > 0 && bytes.len() >= needed {
            let mut units = Vec::with_capacity(chars);
            for index in 0..chars {
                let offset = 28 + index * 2;
                units.push(u16::from_le_bytes([bytes[offset], bytes[offset + 1]]));
            }
            while units.last() == Some(&0) {
                units.pop();
            }
            let original = String::from_utf16_lossy(&units);
            return Some((size, modified, original));
        }
    }
    Some((size, modified, String::new()))
}

fn filetime_ticks_to_system_time(ticks: u64) -> Option<SystemTime> {
    ticks
        .checked_sub(116_444_736_000_000_000u64)
        .map(|delta| UNIX_EPOCH + std::time::Duration::from_nanos(delta.saturating_mul(100)))
}

fn system_time_to_filetime_ticks(time: Option<SystemTime>) -> u64 {
    let Some(time) = time else {
        return 0;
    };
    let Ok(duration) = time.duration_since(UNIX_EPOCH) else {
        return 0;
    };
    (duration.as_secs() as u128 * 10_000_000
        + (duration.subsec_nanos() as u128 / 100)
        + 116_444_736_000_000_000u128) as u64
}

fn strip_recycle_prefix<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    // Compare raw ASCII bytes first: slicing a UTF-8 string by `prefix.len()`
    // panics when the file name starts with a non-ASCII character (for example
    // the Chinese desktop folder `新建文件夹`). A byte-wise ASCII compare is
    // always safe and a successful match guarantees a UTF-8 boundary after it.
    let bytes = name.as_bytes();
    let prefix_bytes = prefix.as_bytes();
    if bytes.len() >= prefix_bytes.len()
        && bytes[..prefix_bytes.len()].eq_ignore_ascii_case(prefix_bytes)
    {
        name.get(prefix_bytes.len()..)
    } else {
        None
    }
}

/// Live progress counters for Recycle Bin operations. Kept lock-free so the
/// UI can poll during multi-second bulk loads/deletes without blocking.
#[derive(Debug, Default)]
pub struct RecycleProgress {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    pub failed: AtomicUsize,
    pub first_error: AtomicU32,
    pub finished: AtomicBool,
}

impl RecycleProgress {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin(&self, total: usize) {
        self.total.store(total, Ordering::Release);
        self.done.store(0, Ordering::Release);
        self.failed.store(0, Ordering::Release);
        self.first_error.store(0, Ordering::Release);
        self.finished.store(false, Ordering::Release);
    }

    fn record_failure(&self, code: u32) {
        self.failed.fetch_add(1, Ordering::Relaxed);
        let _ =
            self.first_error
                .compare_exchange(0, code.max(1), Ordering::Relaxed, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug)]
struct RecycleScanItem {
    dir_idx: u16,
    info_key: String,
    info_path: PathBuf,
    payload_path: PathBuf,
    payload_name: String,
    info_size: u64,
    info_write: u64,
}

#[derive(Clone, Debug)]
struct RecycleCacheRecord {
    info_size: u64,
    info_write: u64,
    payload_is_dir: bool,
    size: u64,
    modified_ticks: u64,
    original: String,
}

struct RecycleCache {
    /// One map per `recycle_bin_dirs()` entry, keyed by the `$I` file name
    /// only (the directory is stored once in the cache header). Keeping just
    /// the short `$I` name shrinks the cache from ~43MB to ~11MB for 80k
    /// records and avoids rebuilding the long `$Recycle.Bin\<SID>\$I...` path
    /// for every hit.
    maps: Vec<HashMap<String, RecycleCacheRecord>>,
    /// True when the cache came from the old `WSCRBIN4` layout and should be
    /// rewritten in the compact `WSCRBIN5` layout after this load.
    legacy: bool,
}

impl RecycleCache {
    fn empty(dir_count: usize) -> Self {
        Self {
            maps: (0..dir_count).map(|_| HashMap::new()).collect(),
            legacy: false,
        }
    }

    fn total(&self) -> usize {
        self.maps.iter().map(HashMap::len).sum()
    }
}

const RECYCLE_CACHE_MAGIC: &[u8; 8] = b"WSCRBIN5";
const RECYCLE_CACHE_LEGACY_MAGIC: &[u8; 8] = b"WSCRBIN4";
const RECYCLE_CACHE_MAX_RECORDS: usize = 2_000_000;
const RECYCLE_CACHE_MAX_DIRS: usize = 64;

/// Enumerates one directory wildcard with `FindFirstFileW`. The returned
/// `WIN32_FIND_DATAW` carries size/attributes/last-write in the same pass, so
/// validating 79k+ `$I` records costs one directory scan instead of 79k
/// per-file `stat`/`open` operations.
fn scan_dir_entries(dir: &Path, pattern: &str) -> Vec<(String, u32, u64, u64)> {
    let search = dir.join(pattern);
    let wide: Vec<u16> = search
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut data = WIN32_FIND_DATAW::default();
    let Ok(handle) = (unsafe { FindFirstFileW(PCWSTR(wide.as_ptr()), &mut data) }) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    loop {
        let len = data
            .cFileName
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(data.cFileName.len());
        let name = String::from_utf16_lossy(&data.cFileName[..len]);
        let size = ((data.nFileSizeHigh as u64) << 32) | data.nFileSizeLow as u64;
        let write_ticks = ((data.ftLastWriteTime.dwHighDateTime as u64) << 32)
            | data.ftLastWriteTime.dwLowDateTime as u64;
        entries.push((name, data.dwFileAttributes, size, write_ticks));
        if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
            break;
        }
    }
    let _ = unsafe { FindClose(handle) };
    entries
}

fn dir_has_recycle_files(dir: &Path) -> bool {
    for pattern in ["$I*", "$R*"] {
        let search = dir.join(pattern);
        let wide: Vec<u16> = search
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut data = WIN32_FIND_DATAW::default();
        if let Ok(handle) = unsafe { FindFirstFileW(PCWSTR(wide.as_ptr()), &mut data) } {
            let _ = unsafe { FindClose(handle) };
            return true;
        }
    }
    false
}

/// True when `dir` contains at least one Shell-visible Recycle Bin item:
/// a parseable `$I*` metadata record paired with its `$R*` payload. Orphan
/// `$I*` records (for example leftovers from Explorer's own "empty" command)
/// and orphan `$R*` payloads are not Shell items and must not keep the bin/icon
/// "full".
fn dir_has_recycle_items(dir: &Path) -> bool {
    for (name, attrs, _, _) in scan_dir_entries(dir, "$I*") {
        if attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
            continue;
        }
        let Some(suffix) = strip_recycle_prefix(&name, "$I") else {
            continue;
        };
        let payload = dir.join(format!("$R{suffix}"));
        if std::fs::metadata(&payload).is_err() {
            continue;
        }
        if std::fs::read(dir.join(&name))
            .ok()
            .and_then(|bytes| parse_recycle_info(&bytes))
            .is_some()
        {
            return true;
        }
    }
    false
}

/// Resolves the SID-level directories that actually contain `$I*`/`$R*`
/// records. `WIN_SHELL_RECYCLE_ROOT` supports both a flat fixture root and a
/// structured fixture root with SID child folders.
fn recycle_bin_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in recycle_bin_roots() {
        if dir_has_recycle_files(&root) {
            dirs.push(root.clone());
        }
        let Ok(children) = std::fs::read_dir(&root) else {
            continue;
        };
        for child in children.flatten() {
            // Use the directory entry's own file type instead of
            // `Path::is_dir()` (which issues one metadata syscall per child).
            // On a flat fixture with tens of thousands of `$I`/`$R` files in
            // the root this saved ~1.6s per refresh in debug builds.
            let is_dir = child.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
            let path = child.path();
            if path != root && is_dir && !dirs.contains(&path) && dir_has_recycle_files(&path) {
                dirs.push(path);
            }
        }
    }
    dirs
}

/// Scans `$I*` metadata records only. Scanning `$R*` with `FindNextFileW`
/// forces the filesystem to populate size/timestamps for ~80k payload files
/// and directories (measured ~5.5-6.5s when the bin is large), while `$I*` is
/// resident metadata and scans in ~0.2s. Payload existence/is_dir is resolved
/// only for uncached records; cached records keep the verified `is_dir` bit.
/// Pair names are deterministic (`$I<id>` <-> `$R<id>`), so no `$R` directory
/// walk is needed to locate payloads.
fn collect_recycle_scan_items(dir_idx: u16, dir: &Path, out: &mut Vec<RecycleScanItem>) {
    let infos = scan_dir_entries(dir, "$I*");
    for (name, attrs, size, write_ticks) in infos {
        if attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
            continue;
        }
        let Some(suffix) = strip_recycle_prefix(&name, "$I") else {
            continue;
        };
        let payload_name = format!("$R{suffix}");
        let info_path = dir.join(&name);
        let payload_path = dir.join(&payload_name);
        out.push(RecycleScanItem {
            dir_idx,
            info_key: name,
            info_path,
            payload_path,
            payload_name,
            info_size: size,
            info_write: write_ticks,
        });
    }
}

fn recycle_cache_path() -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os("WIN_SHELL_RECYCLE_CACHE") {
        if raw.is_empty() {
            return None;
        }
        return Some(PathBuf::from(raw));
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| base.join("win-shell-rs").join("recycle-cache.bin"))
}

fn write_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn write_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn write_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn write_str(out: &mut Vec<u8>, text: &str) {
    let bytes = text.as_bytes();
    write_u32(out, bytes.len() as u32);
    out.extend_from_slice(bytes);
}

fn read_u16(data: &[u8], pos: &mut usize) -> Option<u16> {
    let end = pos.checked_add(2)?;
    let bytes = data.get(*pos..end)?;
    *pos = end;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn read_u32(data: &[u8], pos: &mut usize) -> Option<u32> {
    let end = pos.checked_add(4)?;
    let bytes = data.get(*pos..end)?;
    *pos = end;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn read_u64(data: &[u8], pos: &mut usize) -> Option<u64> {
    let end = pos.checked_add(8)?;
    let bytes = data.get(*pos..end)?;
    *pos = end;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

fn read_str<'a>(data: &'a [u8], pos: &mut usize) -> Option<&'a str> {
    let len = read_u32(data, pos)? as usize;
    let end = pos.checked_add(len)?;
    let bytes = data.get(*pos..end)?;
    *pos = end;
    std::str::from_utf8(bytes).ok()
}

fn read_os_wide(data: &[u8], pos: &mut usize) -> Option<OsString> {
    let units = read_u32(data, pos)? as usize;
    let bytes_len = units.checked_mul(2)?;
    let end = pos.checked_add(bytes_len)?;
    let raw = data.get(*pos..end)?;
    *pos = end;
    let (pairs, _) = raw.as_chunks::<2>();
    let mut units_vec = Vec::with_capacity(pairs.len());
    for pair in pairs {
        units_vec.push(u16::from_le_bytes(*pair));
    }
    Some(OsString::from_wide(&units_vec))
}

fn read_recycle_cache_v5(data: &[u8], dirs: &[PathBuf]) -> Option<RecycleCache> {
    let mut pos = 8usize;
    let stored_dir_count = read_u32(data, &mut pos)? as usize;
    if stored_dir_count > RECYCLE_CACHE_MAX_DIRS {
        return None;
    }
    let mut stored_dirs: Vec<Option<usize>> = Vec::with_capacity(stored_dir_count);
    for _ in 0..stored_dir_count {
        let stored = read_str(data, &mut pos)?;
        let mapped = dirs.iter().position(|dir| {
            let candidate = dir.to_string_lossy();
            candidate.eq_ignore_ascii_case(stored)
        });
        stored_dirs.push(mapped);
    }
    let count = read_u32(data, &mut pos)? as usize;
    if count > RECYCLE_CACHE_MAX_RECORDS {
        return None;
    }
    let mut cache = RecycleCache::empty(dirs.len());
    let per_dir = count / stored_dirs.len().max(1);
    for map in cache.maps.iter_mut() {
        map.reserve(per_dir.min(count));
    }
    for _ in 0..count {
        let dir_slot = read_u16(data, &mut pos)? as usize;
        let info_key = read_str(data, &mut pos)?;
        let info_size = read_u64(data, &mut pos)?;
        let info_write = read_u64(data, &mut pos)?;
        let is_dir_byte = data.get(pos).copied()?;
        pos += 1;
        let size = read_u64(data, &mut pos)?;
        let modified_ticks = read_u64(data, &mut pos)?;
        let original = read_str(data, &mut pos)?;
        let Some(Some(dir_idx)) = stored_dirs.get(dir_slot) else {
            continue;
        };
        let record = RecycleCacheRecord {
            info_size,
            info_write,
            payload_is_dir: is_dir_byte != 0,
            size,
            modified_ticks,
            original: original.to_string(),
        };
        cache.maps[*dir_idx].insert(info_key.to_string(), record);
    }
    Some(cache)
}

fn read_recycle_cache_legacy_v4(data: &[u8], dirs: &[PathBuf]) -> Option<RecycleCache> {
    let mut pos = 8usize;
    let count = read_u32(data, &mut pos)? as usize;
    if count > RECYCLE_CACHE_MAX_RECORDS {
        return None;
    }
    let mut cache = RecycleCache::empty(dirs.len());
    cache.legacy = true;
    for _ in 0..count {
        let info_os = read_os_wide(data, &mut pos)?;
        let info_size = read_u64(data, &mut pos)?;
        let info_write = read_u64(data, &mut pos)?;
        let is_dir_byte = data.get(pos).copied()?;
        pos += 1;
        let size = read_u64(data, &mut pos)?;
        let modified_ticks = read_u64(data, &mut pos)?;
        let original_os = read_os_wide(data, &mut pos)?;
        let info_path = PathBuf::from(info_os);
        let Some(dir_idx) = info_path
            .parent()
            .and_then(|parent| dirs.iter().position(|dir| dir == parent))
        else {
            continue;
        };
        let Some(info_key) = info_path.file_name() else {
            continue;
        };
        cache.maps[dir_idx].insert(
            info_key.to_string_lossy().to_string(),
            RecycleCacheRecord {
                info_size,
                info_write,
                payload_is_dir: is_dir_byte != 0,
                size,
                modified_ticks,
                original: original_os.to_string_lossy().to_string(),
            },
        );
    }
    Some(cache)
}

fn load_recycle_cache(dirs: &[PathBuf]) -> RecycleCache {
    let Some(path) = recycle_cache_path() else {
        return RecycleCache::empty(dirs.len());
    };
    let Ok(data) = std::fs::read(&path) else {
        return RecycleCache::empty(dirs.len());
    };
    if data.len() < 12 {
        return RecycleCache::empty(dirs.len());
    }
    let parsed = if &data[..8] == RECYCLE_CACHE_MAGIC {
        read_recycle_cache_v5(&data, dirs)
    } else if &data[..8] == RECYCLE_CACHE_LEGACY_MAGIC {
        read_recycle_cache_legacy_v4(&data, dirs)
    } else {
        None
    };
    parsed.unwrap_or_else(|| RecycleCache::empty(dirs.len()))
}

fn save_recycle_cache(dirs: &[PathBuf], maps: &[HashMap<String, RecycleCacheRecord>]) {
    let Some(path) = recycle_cache_path() else {
        return;
    };
    let stored: Vec<usize> = (0..maps.len())
        .filter(|index| !maps[*index].is_empty())
        .collect();
    let total: usize = stored.iter().map(|index| maps[*index].len()).sum();
    let stored_bytes: usize = stored
        .iter()
        .map(|index| dirs[*index].to_string_lossy().len() + 4)
        .sum();
    let mut out = Vec::with_capacity(20 + stored_bytes + total.saturating_mul(112));
    out.extend_from_slice(RECYCLE_CACHE_MAGIC);
    write_u32(&mut out, stored.len() as u32);
    for &dir_idx in &stored {
        let dir = dirs[dir_idx].to_string_lossy();
        write_str(&mut out, &dir);
    }
    write_u32(&mut out, total as u32);
    for (slot, &dir_idx) in stored.iter().enumerate() {
        let slot = slot as u16;
        for (info_key, record) in &maps[dir_idx] {
            write_u16(&mut out, slot);
            write_str(&mut out, info_key);
            write_u64(&mut out, record.info_size);
            write_u64(&mut out, record.info_write);
            out.push(u8::from(record.payload_is_dir));
            write_u64(&mut out, record.size);
            write_u64(&mut out, record.modified_ticks);
            write_str(&mut out, &record.original);
        }
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "recycle-cache.bin".to_string());
    let temp = path.with_file_name(format!("{}.{}.tmp", file_name, std::process::id()));
    if std::fs::write(&temp, &out).is_ok() {
        // `std::fs::rename` maps to MoveFileExW(REPLACE_EXISTING) on Windows,
        // so readers never observe a missing cache file. Fall back to
        // remove+rename only if the atomic replace is rejected.
        if std::fs::rename(&temp, &path).is_err() {
            let _ = std::fs::remove_file(&path);
            if std::fs::rename(&temp, &path).is_err() {
                let _ = std::fs::remove_file(&temp);
            }
        }
    } else {
        let _ = std::fs::remove_file(&temp);
    }
}

fn entry_from_recycle_parts(
    item: &RecycleScanItem,
    is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
    original: &str,
) -> FsEntry {
    let display = if original.is_empty() {
        item.payload_name.clone()
    } else {
        Path::new(original)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| original.to_string())
    };
    FsEntry {
        type_label: type_label(&item.payload_path, is_dir),
        name: display,
        display_name: None,
        path: item.payload_path.clone(),
        is_dir,
        is_hidden: false,
        is_system: false,
        size: if is_dir { 0 } else { size },
        modified,
        origin: (!original.is_empty()).then(|| PathBuf::from(original)),
    }
}

fn entry_from_cache(item: &RecycleScanItem, record: &RecycleCacheRecord) -> FsEntry {
    entry_from_recycle_parts(
        item,
        record.payload_is_dir,
        record.size,
        filetime_ticks_to_system_time(record.modified_ticks),
        &record.original,
    )
}

fn suffixed_display_name(name: &str, is_dir: bool, index: usize) -> String {
    let suffix = format!(" ({index})");
    if is_dir {
        return format!("{name}{suffix}");
    }
    let path = Path::new(name);
    match (path.file_stem(), path.extension()) {
        (Some(stem), Some(ext)) if !stem.is_empty() && !ext.is_empty() => {
            let stem = stem.to_string_lossy();
            let ext = ext.to_string_lossy();
            format!("{stem}{suffix}.{ext}")
        }
        _ => format!("{name}{suffix}"),
    }
}

/// Assigns a unique, Explorer-friendly display label to Recycle Bin entries
/// that share the same original basename (`dup.txt`, `dup (2).txt`,
/// `dup (3).txt`, ...). The first occurrence keeps the plain name; later ones
/// skip any suffix that would collide with a real entry. `FsEntry::name` and
/// `FsEntry::path` stay untouched so filtering, restore, delete and payload
/// lookups keep working against the original record. Call this again after
/// changing the sort order so numbering follows the visible row order.
fn casefold_hash(name: &str) -> u64 {
    // FNV-1a over the case-folded code points. Using a 64-bit digest avoids
    // allocating ~80k lowercase Strings on every Recycle Bin load/sort; a
    // collision only ever adds an extra suffix (never a duplicate alias).
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    if name.is_ascii() {
        for byte in name.bytes() {
            hash ^= byte.to_ascii_lowercase() as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    } else {
        for ch in name.chars() {
            for folded in ch.to_lowercase() {
                hash ^= folded as u64;
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    hash
}

/// Assigns a unique, Explorer-friendly display label to Recycle Bin entries
/// that share the same original basename (`dup.txt`, `dup (2).txt`,
/// `dup (3).txt`, ...). The first occurrence keeps the plain name; later ones
/// skip any suffix that would collide with a real entry. `FsEntry::name` and
/// `FsEntry::path` stay untouched so filtering, restore, delete and payload
/// lookups keep working against the original record. Call this again after
/// changing the sort order so numbering follows the visible row order.
pub fn assign_recycle_unique_names(entries: &mut [FsEntry]) {
    for entry in entries.iter_mut() {
        entry.display_name = None;
    }
    if entries.len() < 2 {
        return;
    }
    let mut used: HashSet<u64> = HashSet::with_capacity(entries.len().saturating_mul(2));
    let mut occurrences: HashMap<u64, usize> = HashMap::with_capacity(entries.len());
    let mut keys: Vec<u64> = Vec::with_capacity(entries.len());
    let mut has_duplicate = false;
    for entry in entries.iter() {
        let key = casefold_hash(&entry.name);
        keys.push(key);
        used.insert(key);
        let count = occurrences.entry(key).or_insert(0);
        *count += 1;
        if *count > 1 {
            has_duplicate = true;
        }
    }
    if !has_duplicate {
        return;
    }
    // The counting pass above already advanced duplicate counters; reset and
    // walk in visible order assigning suffixes.
    occurrences.clear();
    for (entry, key) in entries.iter_mut().zip(keys) {
        let next_index = {
            let count = occurrences.entry(key).or_insert(0);
            *count += 1;
            *count
        };
        if next_index <= 1 {
            continue;
        }
        let base = entry.name.clone();
        let is_dir = entry.is_dir;
        let mut index = next_index;
        loop {
            let candidate = suffixed_display_name(&base, is_dir, index);
            if used.insert(casefold_hash(&candidate)) {
                entry.display_name = Some(candidate);
                occurrences.insert(key, index);
                break;
            }
            index += 1;
        }
    }
}

fn recycle_thread_count(total: usize) -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(4, 16)
        .min(total.max(1))
}

/// Lists parsed `$I` metadata records from all local `$Recycle.Bin\<SID>` folders.
/// `WIN_SHELL_RECYCLE_ROOT` overrides the drive roots for isolated GUI tests.
/// `WIN_SHELL_RECYCLE_CACHE` overrides the persistent metadata cache path.
///
/// A directory scan via `FindFirstFileW` supplies size/mtime for every `$I`
/// record without opening it. Unchanged records are served from a compact
/// binary cache (keyed by `$I` path + size + mtime); only new/changed records
/// are read in parallel, which cuts repeat opens from ~19s to well under 1s on
/// a 79k-entry bin. Orphan `$I` records without `$R` payloads are skipped.
pub fn list_recycle_bin_with_progress(progress: &RecycleProgress) -> Vec<FsEntry> {
    let profile = std::env::var_os("WIN_SHELL_RECYCLE_PROFILE").is_some();
    let t_start = std::time::Instant::now();
    progress.begin(0);
    let dirs = recycle_bin_dirs();
    let mut candidates: Vec<RecycleScanItem> = Vec::new();
    for (dir_idx, dir) in dirs.iter().enumerate() {
        if dir_idx > u16::MAX as usize {
            break;
        }
        collect_recycle_scan_items(dir_idx as u16, dir, &mut candidates);
    }
    let t_scan = t_start.elapsed();
    let cache = load_recycle_cache(&dirs);
    let loaded_total = cache.total();
    let t_cache = t_start.elapsed();
    if profile {
        eprintln!(
            "[recycle] candidates={} scan={:?} cache={:?} loaded={} legacy={}",
            candidates.len(),
            t_scan,
            t_cache - t_scan,
            loaded_total,
            cache.legacy
        );
    }
    // Cold cache: one sequential `$R*` scan (attributes only) is much faster
    // than ~80k random per-payload metadata lookups interleaved with `$I`
    // reads. Warm/rebuilt caches only resolve metadata for newly seen items.
    let cold_payloads: Option<HashMap<PathBuf, bool>> =
        if loaded_total == 0 && candidates.len() > 1000 {
            let mut map = HashMap::with_capacity(candidates.len());
            for dir in &dirs {
                for (name, attrs, _, _) in scan_dir_entries(dir, "$R*") {
                    let Some(suffix) = strip_recycle_prefix(&name, "$R") else {
                        continue;
                    };
                    map.insert(
                        dir.join(format!("$I{suffix}")),
                        attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
                    );
                }
            }
            Some(map)
        } else {
            None
        };
    progress.total.store(candidates.len(), Ordering::Release);

    let threads = recycle_thread_count(candidates.len());
    let next = AtomicUsize::new(0);
    let present = AtomicUsize::new(0);
    type RecycleScanChunk = (Vec<FsEntry>, Vec<(usize, RecycleCacheRecord)>);
    let chunks: Vec<RecycleScanChunk> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            handles.push(scope.spawn(|| {
                let mut local_entries: Vec<FsEntry> = Vec::new();
                let mut local_updates: Vec<(usize, RecycleCacheRecord)> = Vec::new();
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = candidates.get(index) else {
                        break;
                    };
                    let map = &cache.maps[item.dir_idx as usize];
                    if let Some(record) = map.get(&item.info_key) {
                        present.fetch_add(1, Ordering::Relaxed);
                        if record.info_size == item.info_size
                            && record.info_write == item.info_write
                        {
                            local_entries.push(entry_from_cache(item, record));
                            progress.done.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                    }
                    // Uncached/stale records resolve payload existence and
                    // is_dir here. Orphan `$I` records without a payload
                    // are skipped so they never become phantom rows.
                    let payload_is_dir = if let Some(map) = cold_payloads.as_ref() {
                        match map.get(&item.info_path) {
                            Some(&is_dir) => is_dir,
                            None => {
                                progress.done.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                        }
                    } else {
                        let Ok(payload_meta) = std::fs::metadata(&item.payload_path) else {
                            progress.done.fetch_add(1, Ordering::Relaxed);
                            continue;
                        };
                        payload_meta.is_dir()
                    };
                    let result = std::fs::read(&item.info_path).ok().and_then(|bytes| {
                        let (size, modified, original) = parse_recycle_info(&bytes)?;
                        let record = RecycleCacheRecord {
                            info_size: item.info_size,
                            info_write: item.info_write,
                            payload_is_dir,
                            size,
                            modified_ticks: system_time_to_filetime_ticks(modified),
                            original,
                        };
                        let entry = entry_from_recycle_parts(
                            item,
                            payload_is_dir,
                            size,
                            modified,
                            &record.original,
                        );
                        Some((record, entry))
                    });
                    if let Some((record, entry)) = result {
                        local_updates.push((index, record));
                        local_entries.push(entry);
                    }
                    progress.done.fetch_add(1, Ordering::Relaxed);
                }
                (local_entries, local_updates)
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    let mut entries: Vec<FsEntry> = Vec::with_capacity(candidates.len());
    let mut updates: Vec<(usize, RecycleCacheRecord)> = Vec::new();
    for (local_entries, local_updates) in chunks {
        entries.extend(local_entries);
        updates.extend(local_updates);
    }

    let t_build = t_start.elapsed();
    let sort_start = std::time::Instant::now();
    sort_entries(&mut entries, SortKey::Modified, false);
    let sort_elapsed = sort_start.elapsed();
    let alias_start = std::time::Instant::now();
    assign_recycle_unique_names(&mut entries);
    let alias_elapsed = alias_start.elapsed();
    let t_sort = t_start.elapsed();

    let present_count = present.load(Ordering::Relaxed);
    let updates_count = updates.len();
    let removed = loaded_total.saturating_sub(present_count);
    let delta = updates_count + removed;
    // Rewriting the cache is only worth it when the cold cache is created, an
    // old-format cache is upgraded, or enough records changed to amortize the
    // write. A real Recycle Bin can gain a record between two opens; without
    // this guard every open rewrote the entire multi-megabyte cache.
    let should_save = cache.legacy
        || (loaded_total == 0 && !candidates.is_empty())
        || (delta > 0 && (delta >= 64 || delta * 16 >= loaded_total.max(1)));
    let mut saved = false;
    if should_save {
        updates.sort_unstable_by_key(|(index, _)| *index);
        let mut fresh: Vec<HashMap<String, RecycleCacheRecord>> =
            (0..dirs.len()).map(|_| HashMap::new()).collect();
        for dir_idx in 0..fresh.len() {
            fresh[dir_idx].reserve(cache.maps[dir_idx].len().min(updates.len().max(1)));
        }
        let mut old_maps = cache.maps;
        let mut update_iter = updates.into_iter().peekable();
        for (index, item) in candidates.iter().enumerate() {
            let dir_idx = item.dir_idx as usize;
            if let Some(&(next_index, _)) = update_iter.peek()
                && next_index == index
            {
                if let Some((_, record)) = update_iter.next() {
                    fresh[dir_idx].insert(item.info_key.clone(), record);
                }
                continue;
            }
            if let Some((key, record)) = old_maps[dir_idx].remove_entry(item.info_key.as_str()) {
                fresh[dir_idx].insert(key, record);
            }
        }
        save_recycle_cache(&dirs, &fresh);
        saved = true;
    }
    let t_save = t_start.elapsed();
    if profile {
        eprintln!(
            "[recycle] build={:?} sort={:?} (order={:?} alias={:?}) updates={} removed={} delta={} saved={} save={:?} total={:?}",
            t_build - t_cache,
            t_sort - t_build,
            sort_elapsed,
            alias_elapsed,
            updates_count,
            removed,
            delta,
            saved,
            t_save - t_sort,
            t_save
        );
    }
    progress
        .done
        .store(progress.total.load(Ordering::Relaxed), Ordering::Release);
    progress.finished.store(true, Ordering::Release);
    entries
}

pub fn list_recycle_bin() -> Vec<FsEntry> {
    let progress = RecycleProgress::new();
    list_recycle_bin_with_progress(&progress)
}

fn recycle_bin_roots() -> Vec<PathBuf> {
    if let Some(root) = std::env::var_os("WIN_SHELL_RECYCLE_ROOT") {
        let root = PathBuf::from(root);
        if root.is_dir() {
            return vec![root];
        }
    }
    let mask = unsafe { GetLogicalDrives() };
    let mut roots = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let root = PathBuf::from(format!("{}:\\$Recycle.Bin", (b'A' + index as u8) as char));
        if root.is_dir() {
            roots.push(root);
        }
    }
    roots
}

fn recycle_info_path_for(payload: &Path) -> Option<PathBuf> {
    let name = payload.file_name()?.to_string_lossy();
    let rest = strip_recycle_prefix(&name, "$R")?;
    Some(payload.with_file_name(format!("$I{rest}")))
}

/// True for a Recycle Bin payload (`$R…`) that still has its paired `$I…`
/// metadata record. Drag/drop handlers use this to avoid moving an already
/// recycled entry into the Recycle Bin a second time.
pub fn is_recycle_payload(path: &Path) -> bool {
    recycle_info_path_for(path).is_some_and(|info| info.exists())
}

fn io_code(err: std::io::Error) -> u32 {
    err.raw_os_error().unwrap_or(1) as u32
}

#[allow(clippy::permissions_set_readonly_false)] // Windows-only crate: clearing FILE_ATTRIBUTE_READONLY is intended.
fn clear_readonly(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.permissions().readonly()
    {
        let mut permissions = meta.permissions();
        permissions.set_readonly(false);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

fn is_not_found(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::NotFound
}

fn path_starts_with_ci(path: &Path, base: &Path) -> bool {
    let mut path_parts = path.components();
    for base_part in base.components() {
        let Some(path_part) = path_parts.next() else {
            return false;
        };
        if path_part.as_os_str().to_string_lossy().to_lowercase()
            != base_part.as_os_str().to_string_lossy().to_lowercase()
        {
            return false;
        }
    }
    true
}

/// True when `candidate` resolves to `src_dir` itself or somewhere beneath it.
/// Only real directories (not symlinks/junctions) can contain a copy of
/// themselves; if the paths cannot be normalized we fail closed and refuse the
/// operation rather than risk recursive self-copy or self-move.
fn path_is_within_source_dir(src_dir: &Path, candidate: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(src_dir) else {
        return false;
    };
    if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0) {
        return false;
    }
    let normalized = |path: &Path| {
        std::fs::canonicalize(path).ok().or_else(|| {
            std::path::absolute(path)
                .ok()
                .and_then(|abs| std::fs::canonicalize(&abs).ok().or(Some(abs)))
        })
    };
    let (Some(src_norm), Some(candidate_norm)) = (normalized(src_dir), normalized(candidate))
    else {
        return true;
    };
    path_starts_with_ci(&candidate_norm, &src_norm)
}

const ERR_NOT_SUPPORTED_REPARSE: u32 = 50; // ERROR_NOT_SUPPORTED

fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn path_exists_no_follow(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Removes a file or directory tree without ever recursing into reparse
/// points (junctions/symlinks). Junctions deleted into the Recycle Bin can
/// point back at an ancestor of themselves; the old recursive
/// `make_writable_recursive` followed them and could loop or clear attributes
/// on unrelated targets. The traversal is iterative, clears read-only flags
/// as it goes and skips reparse points as leaf links.
fn remove_path_tree(path: &Path) -> Result<(), u32> {
    let meta = std::fs::symlink_metadata(path).map_err(io_code)?;
    let attrs = meta.file_attributes();
    let is_reparse = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    if is_reparse {
        // Junctions/symlinks: delete the link itself only, never its target.
        if meta.permissions().readonly() {
            clear_readonly(path);
        }
        let result = if is_dir {
            std::fs::remove_dir(path)
        } else {
            std::fs::remove_file(path)
        };
        return result.map_err(io_code);
    }
    if !is_dir {
        if meta.permissions().readonly() {
            clear_readonly(path);
        }
        return std::fs::remove_file(path).map_err(io_code);
    }
    let mut stack: Vec<(PathBuf, bool)> = vec![(path.to_path_buf(), false)];
    while let Some((current, visited)) = stack.pop() {
        let meta = match std::fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(err) if is_not_found(&err) => continue,
            Err(err) => return Err(io_code(err)),
        };
        let attrs = meta.file_attributes();
        let is_reparse = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        if visited {
            if meta.permissions().readonly() {
                clear_readonly(&current);
            }
            if let Err(err) = std::fs::remove_dir(&current)
                && !is_not_found(&err)
            {
                return Err(io_code(err));
            }
            continue;
        }
        if is_reparse {
            if meta.permissions().readonly() {
                clear_readonly(&current);
            }
            let result = if is_dir {
                std::fs::remove_dir(&current)
            } else {
                std::fs::remove_file(&current)
            };
            if let Err(err) = result
                && !is_not_found(&err)
            {
                return Err(io_code(err));
            }
        } else if is_dir {
            if meta.permissions().readonly() {
                clear_readonly(&current);
            }
            match std::fs::read_dir(&current) {
                Ok(entries) => {
                    stack.push((current.clone(), true));
                    for entry in entries {
                        match entry {
                            Ok(entry) => stack.push((entry.path(), false)),
                            Err(err) if is_not_found(&err) => {}
                            Err(err) => return Err(io_code(err)),
                        }
                    }
                }
                Err(err) if is_not_found(&err) => continue,
                Err(err) => return Err(io_code(err)),
            }
        } else {
            if meta.permissions().readonly() {
                clear_readonly(&current);
            }
            if let Err(err) = std::fs::remove_file(&current)
                && !is_not_found(&err)
            {
                return Err(io_code(err));
            }
        }
    }
    Ok(())
}

fn copy_path_recursive(src: &Path, dst: &Path) -> Result<(), u32> {
    let meta = std::fs::symlink_metadata(src).map_err(io_code)?;
    if is_reparse_point(&meta) {
        return Err(ERR_NOT_SUPPORTED_REPARSE);
    }
    if meta.is_dir() {
        std::fs::create_dir_all(dst).map_err(io_code)?;
        let entries = std::fs::read_dir(src).map_err(io_code)?;
        for entry in entries {
            let entry = entry.map_err(io_code)?;
            copy_path_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(io_code)?;
        }
        let cancel = AtomicBool::new(false);
        let mut bytes_done = 0u64;
        copy_file_with_progress(src, dst, &mut bytes_done, &cancel, &mut |_, _| {})?;
    }
    Ok(())
}

fn move_item_to(src: &Path, dst: &Path) -> Result<(), u32> {
    match std::fs::rename(src, dst) {
        Ok(()) => return Ok(()),
        Err(err) if err.raw_os_error() == Some(17) => {}
        Err(err) => return Err(err.raw_os_error().unwrap_or(1) as u32),
    }
    if path_exists_no_follow(dst) {
        return Err(183);
    }
    if let Err(code) = copy_path_recursive(src, dst) {
        let _ = remove_path_tree(dst);
        return Err(code);
    }
    remove_path_tree(src)?;
    Ok(())
}

/// Restores a Recycle Bin payload (`$R*`) back to the original path recorded
/// in its paired `$I` metadata file. Fails with 183 if the original path exists.
pub fn restore_recycle_entry(payload: &Path) -> Result<PathBuf, u32> {
    let info = recycle_info_path_for(payload).ok_or(87u32)?;
    if !path_exists_no_follow(payload) {
        return Err(2);
    }
    let bytes = std::fs::read(&info).map_err(io_code)?;
    let (_, _, original) = parse_recycle_info(&bytes).ok_or(87u32)?;
    if original.trim().is_empty() {
        return Err(87);
    }
    let dest = PathBuf::from(original);
    if !dest.is_absolute() {
        return Err(87);
    }
    if path_exists_no_follow(&dest) {
        return Err(183);
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(io_code)?;
    }
    move_item_to(payload, &dest)?;
    let _ = std::fs::remove_file(&info);
    Ok(dest)
}

/// Permanently deletes a Recycle Bin payload and its paired `$I` record.
pub fn delete_recycle_entry_permanently(payload: &Path) -> Result<(), u32> {
    let info = recycle_info_path_for(payload);
    match remove_path_tree(payload) {
        Ok(()) => {}
        Err(code) if code == ERROR_FILE_NOT_FOUND.0 || code == ERROR_PATH_NOT_FOUND.0 => {}
        Err(code) => return Err(code),
    }
    if let Some(info) = info {
        match std::fs::remove_file(&info) {
            Ok(()) => {}
            Err(err) if is_not_found(&err) => {}
            Err(err) => {
                // Read-only `$I` files are rare; only pay the extra metadata
                // lookup when a plain delete fails.
                let readonly = std::fs::symlink_metadata(&info)
                    .map(|meta| meta.permissions().readonly())
                    .unwrap_or(false);
                if !readonly {
                    return Err(io_code(err));
                }
                clear_readonly(&info);
                std::fs::remove_file(&info).map_err(io_code)?;
            }
        }
    }
    Ok(())
}

/// Permanently deletes a batch of Recycle Bin entries in parallel, reporting
/// lock-free progress. Errors do not stop the batch; the first error code is
/// returned after all items have been attempted.
pub fn delete_recycle_entries_permanently(
    payloads: &[PathBuf],
    progress: &RecycleProgress,
) -> Result<(), u32> {
    progress.begin(payloads.len());
    if payloads.is_empty() {
        progress.finished.store(true, Ordering::Release);
        return Ok(());
    }
    let next = AtomicUsize::new(0);
    let threads = recycle_thread_count(payloads.len());
    let first_error = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            handles.push(scope.spawn(|| {
                let mut local_first = 0u32;
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = payloads.get(index) else {
                        break;
                    };
                    if let Err(code) = delete_recycle_entry_permanently(path) {
                        progress.record_failure(code);
                        if local_first == 0 {
                            local_first = code;
                        }
                    }
                    progress.done.fetch_add(1, Ordering::Relaxed);
                }
                local_first
            }));
        }
        handles
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .find(|code| *code != 0)
            .unwrap_or(0)
    });
    progress.finished.store(true, Ordering::Release);
    if first_error == 0 {
        Ok(())
    } else {
        Err(first_error)
    }
}

/// Restores a batch of Recycle Bin entries in order while reporting progress.
pub fn restore_recycle_entries_with_progress(
    payloads: &[PathBuf],
    progress: &RecycleProgress,
) -> Result<(), u32> {
    progress.begin(payloads.len());
    let mut first_error = 0u32;
    for path in payloads {
        if let Err(code) = restore_recycle_entry(path) {
            progress.record_failure(code);
            if first_error == 0 {
                first_error = code;
            }
        }
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    progress.finished.store(true, Ordering::Release);
    if first_error == 0 {
        Ok(())
    } else {
        Err(first_error)
    }
}

fn collect_empty_tasks() -> Vec<PathBuf> {
    let mut tasks = Vec::new();
    for dir in recycle_bin_dirs() {
        let mut suffixes: HashMap<String, (Option<PathBuf>, Option<String>)> = HashMap::new();
        for (name, _attrs, _, _) in scan_dir_entries(&dir, "$R*") {
            let Some(suffix) = strip_recycle_prefix(&name, "$R") else {
                continue;
            };
            suffixes
                .entry(suffix.to_ascii_lowercase())
                .or_insert((None, None))
                .0 = Some(dir.join(&name));
        }
        for (name, attrs, _, _) in scan_dir_entries(&dir, "$I*") {
            if attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                continue;
            }
            let Some(suffix) = strip_recycle_prefix(&name, "$I") else {
                continue;
            };
            let key = suffix.to_ascii_lowercase();
            suffixes.entry(key).or_insert((None, None)).1 = Some(name);
        }
        for (_suffix, (payload, info_name)) in suffixes {
            if let Some(payload) = payload {
                tasks.push(payload);
            } else if let Some(info_name) = info_name {
                // Orphan `$I` record: pass the synthesized `$R` path so
                // delete_recycle_entry_permanently removes the metadata file.
                let suffix = strip_recycle_prefix(&info_name, "$I").unwrap_or("");
                tasks.push(dir.join(format!("$R{suffix}")));
            }
        }
    }
    tasks
}

fn delete_recycle_task_with_retries(path: &Path) -> Result<(), u32> {
    let mut last_error = 0u32;
    for attempt in 0..3 {
        match delete_recycle_entry_permanently(path) {
            Ok(()) => return Ok(()),
            Err(code) => {
                last_error = code;
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(if attempt == 0 {
                        25
                    } else {
                        75
                    }));
                }
            }
        }
    }
    Err(last_error)
}

/// Asks Explorer to refresh its Recycle Bin namespace views after direct
/// `$I`/`$R` filesystem deletion. Without this an already-open Explorer window
/// (or the newly restarted shell after WinShell is uninstalled) can keep showing
/// stale Recycle Bin entries/icon state until the folder is reopened manually.
fn notify_recycle_bin_changed(dirs: &[PathBuf]) {
    for dir in dirs {
        let wide: Vec<u16> = dir
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            SHChangeNotify(
                SHCNE_UPDATEDIR,
                SHCNF_PATHW,
                Some(wide.as_ptr() as *const core::ffi::c_void),
                None,
            );
        }
    }
}

/// Empties every discovered Recycle Bin directory directly from the `$I`/`$R`
/// filesystem records, in parallel, with progress. Unlike `SHEmptyRecycleBinW`
/// this does not depend on a shell UI/message pump, works from a background
/// thread, and also removes orphan `$I`/`$R` records that Explorer's parsed
/// view cannot see. Only `$I*`/`$R*` names inside discovered recycle-bin roots
/// are touched; `desktop.ini` and unrelated files are never deleted.
///
/// The result is verified against a fresh filesystem scan before returning
/// `Ok(())`; transient locks are retried and any surviving record produces an
/// error instead of a false "emptied" success message.
pub fn empty_recycle_bin_with_progress(progress: &RecycleProgress) -> Result<(), u32> {
    progress.begin(0);
    let dirs = recycle_bin_dirs();
    let tasks = collect_empty_tasks();
    progress.begin(tasks.len());
    if tasks.is_empty() {
        let leftover = !recycle_bin_dirs().is_empty();
        progress.finished.store(true, Ordering::Release);
        return if leftover { Err(32) } else { Ok(()) };
    }
    let next = AtomicUsize::new(0);
    let threads = recycle_thread_count(tasks.len());
    let mut first_error = 0u32;
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            handles.push(scope.spawn(|| {
                let mut local_first = 0u32;
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = tasks.get(index) else {
                        break;
                    };
                    if let Err(code) = delete_recycle_task_with_retries(path)
                        && local_first == 0
                    {
                        local_first = code;
                    }
                    progress.done.fetch_add(1, Ordering::Relaxed);
                }
                local_first
            }));
        }
        for handle in handles {
            match handle.join() {
                Ok(0) => {}
                Ok(code) => {
                    if first_error == 0 {
                        first_error = code;
                    }
                }
                Err(_) => {
                    // A panicked worker must never turn into a silent success.
                    if first_error == 0 {
                        first_error = 31;
                    }
                }
            }
        }
    });

    // Retry/verify pass: covers transient locks that clear shortly after the
    // first pass, and entries deleted by other apps while this pass was finishing.
    let mut remaining = collect_empty_tasks();
    for _ in 0..2 {
        if remaining.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
        for path in &remaining {
            if let Err(code) = delete_recycle_task_with_retries(path)
                && first_error == 0
            {
                first_error = code;
            }
        }
        remaining = collect_empty_tasks();
    }

    notify_recycle_bin_changed(&dirs);
    if remaining.is_empty() && recycle_bin_dirs().is_empty() {
        progress.failed.store(0, Ordering::Release);
        progress.finished.store(true, Ordering::Release);
        return Ok(());
    }
    let leftover = remaining.len().max(1);
    progress.failed.store(leftover, Ordering::Release);
    let error = if first_error != 0 { first_error } else { 32 };
    progress.first_error.store(error.max(1), Ordering::Release);
    progress.finished.store(true, Ordering::Release);
    Err(error)
}

/// Empties the Recycle Bin without shell confirmation UI (the app shows its
/// own Windows-style modal first). Under `WIN_SHELL_RECYCLE_ROOT` only the
/// isolated fixture entries are removed.
pub fn empty_recycle_bin() -> Result<(), u32> {
    let progress = RecycleProgress::new();
    empty_recycle_bin_with_progress(&progress)
}

/// Formats a timestamp as local `YYYY/MM/DD HH:MM` (Explorer zh-CN details view).
pub fn format_timestamp(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return "—".to_string();
    };
    let Ok(duration) = time.duration_since(UNIX_EPOCH) else {
        return "—".to_string();
    };
    // FILETIME: 100ns ticks since 1601-01-01; Unix epoch offset = 11644473600 seconds.
    let ticks = duration.as_secs() as u128 * 10_000_000
        + (duration.subsec_nanos() as u128 / 100)
        + 116_444_736_000_000_000u128;
    let ft = FILETIME {
        dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME::default();
    let mut system_time = SYSTEMTIME::default();
    let ok = unsafe {
        windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime(&ft, &mut local).is_ok()
            && FileTimeToSystemTime(&local, &mut system_time).is_ok()
    };
    if !ok {
        return "—".to_string();
    }
    format!(
        "{:04}/{:02}/{:02} {:02}:{:02}",
        system_time.wYear,
        system_time.wMonth,
        system_time.wDay,
        system_time.wHour,
        system_time.wMinute
    )
}

/// Human-readable byte size in Explorer style (`1.23 MB`, `12.0 KB`, `512 字节`).
pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.2} GB", value / GB)
    } else if value >= MB {
        format!("{:.2} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        win_locale::tr_format!("{} 字节", bytes)
    }
}

/// Validates a single file/folder name the way Explorer does (no path separators,
/// reserved characters, trailing dots/spaces, or DOS device names).
pub fn validate_entry_name(name: &str) -> Result<(), u32> {
    const INVALID_CHARS: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    if name.trim().is_empty() || name == "." || name == ".." {
        return Err(123); // ERROR_INVALID_NAME
    }
    if name.chars().any(|c| c < ' ' || INVALID_CHARS.contains(&c)) {
        return Err(123);
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err(123);
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved {
        return Err(123);
    }
    Ok(())
}

/// Creates a new folder inside `parent`. Returns the created folder path.
/// Fails with Win32 error 123 for invalid names and 183 if the target already exists.
pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf, u32> {
    validate_entry_name(name)?;
    let target = parent.join(name);
    if target.exists() {
        return Err(183); // ERROR_ALREADY_EXISTS
    }
    std::fs::create_dir(&target).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)?;
    Ok(target)
}

/// Creates a new empty text document with a Windows-style unique name
/// (`新建文本文档.txt`, `新建文本文档 (2).txt`, ...) inside `parent`.
pub fn create_text_document(parent: &Path) -> Result<PathBuf, u32> {
    let mut name = win_locale::tr("新建文本文档.txt").to_string();
    let mut suffix = 2u32;
    loop {
        let target = parent.join(&name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(_) => return Ok(target),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && suffix <= 999 => {
                name = win_locale::tr_format!("新建文本文档 ({}).txt", suffix);
                suffix += 1;
            }
            Err(err) => return Err(err.raw_os_error().unwrap_or(1) as u32),
        }
    }
}

/// Creates an empty ZIP archive named like Explorer's "压缩(zipped)文件夹".
/// The 22-byte end-of-central-directory record is a valid empty archive.
pub fn create_zip_folder(parent: &Path) -> Result<PathBuf, u32> {
    const EMPTY_ZIP: [u8; 22] = [
        b'P', b'K', 5, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut name = win_locale::tr("新建压缩(zipped)文件夹.zip").to_string();
    let mut suffix = 2u32;
    loop {
        let target = parent.join(&name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut file) => {
                use std::io::Write;
                if let Err(err) = file.write_all(&EMPTY_ZIP) {
                    drop(file);
                    let _ = std::fs::remove_file(&target);
                    return Err(err.raw_os_error().unwrap_or(1) as u32);
                }
                return Ok(target);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && suffix <= 999 => {
                name = win_locale::tr_format!("新建压缩(zipped)文件夹 ({}).zip", suffix);
                suffix += 1;
            }
            Err(err) => return Err(err.raw_os_error().unwrap_or(1) as u32),
        }
    }
}

/// Creates a new BMP image (32x32 white 24-bit) with Explorer-style unique
/// naming (`新建位图图像.bmp`, `新建位图图像 (2).bmp`, ...).
pub fn create_bitmap_image(parent: &Path) -> Result<PathBuf, u32> {
    const W: u32 = 32;
    const H: u32 = 32;
    const PIXEL_BYTES: usize = (W * 3 * H) as usize;
    let mut bytes = Vec::with_capacity(54 + PIXEL_BYTES);
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&((54 + PIXEL_BYTES) as u32).to_le_bytes());
    bytes.extend_from_slice(&[0u8; 4]);
    bytes.extend_from_slice(&54u32.to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&(W as i32).to_le_bytes());
    bytes.extend_from_slice(&(H as i32).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&(PIXEL_BYTES as u32).to_le_bytes());
    bytes.extend_from_slice(&2835i32.to_le_bytes());
    bytes.extend_from_slice(&2835i32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.resize(54 + PIXEL_BYTES, 0xFF);
    let mut name = win_locale::tr("新建位图图像.bmp").to_string();
    let mut suffix = 2u32;
    loop {
        let target = parent.join(&name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut file) => {
                use std::io::Write;
                if let Err(err) = file.write_all(&bytes) {
                    drop(file);
                    let _ = std::fs::remove_file(&target);
                    return Err(err.raw_os_error().unwrap_or(1) as u32);
                }
                return Ok(target);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && suffix <= 999 => {
                name = win_locale::tr_format!("新建位图图像 ({}).bmp", suffix);
                suffix += 1;
            }
            Err(err) => return Err(err.raw_os_error().unwrap_or(1) as u32),
        }
    }
}

/// Creates a `.lnk` shortcut in `parent` pointing at `target`, using
/// `<target name> - 快捷方式.lnk` (or `新建快捷方式.lnk` when `preferred`
/// is None) with numeric suffixes on collision.
pub fn create_shortcut(
    parent: &Path,
    target: &Path,
    preferred: Option<&str>,
) -> Result<PathBuf, u32> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IPersistFile,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{Interface, PCWSTR};

    let absolute_target = if target.is_absolute() {
        target.to_path_buf()
    } else {
        std::path::absolute(target).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)?
    };
    let base = preferred
        .map(|name| name.to_string())
        .unwrap_or_else(|| win_locale::tr("新建快捷方式").to_string());
    let init_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = (|| -> windows::core::Result<PathBuf> {
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
        let target_wide: Vec<u16> = absolute_target
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe { link.SetPath(PCWSTR(target_wide.as_ptr()))? };
        if let Some(dir) = absolute_target.parent() {
            let dir_wide: Vec<u16> = dir
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let _ = unsafe { link.SetWorkingDirectory(PCWSTR(dir_wide.as_ptr())) };
        }
        let persist: IPersistFile = link.cast()?;
        let mut attempt = 1u32;
        let mut file_name = format!("{base}.lnk");
        loop {
            let candidate = parent.join(&file_name);
            if !candidate.exists() {
                let wide: Vec<u16> = candidate
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                unsafe { persist.Save(PCWSTR(wide.as_ptr()), true)? };
                return Ok(candidate);
            }
            attempt += 1;
            if attempt > 999 {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::ERROR_ALREADY_EXISTS.to_hresult(),
                ));
            }
            file_name = format!("{base} ({attempt}).lnk");
        }
    })();
    if init_hr.is_ok() {
        unsafe {
            CoUninitialize();
        }
    }
    result.map_err(|err| err.code().0 as u32)
}

/// Opens `path` without following a final reparse point and returns the
/// volume serial / file index identity used to distinguish a case-only alias
/// of the source entry from a real destination conflict.
fn entry_file_identity(path: &Path) -> Option<(u32, u32, u32)> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let handle = unsafe {
        CreateFileW(
            windows::core::PCWSTR(wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) }.is_ok();
    let _ = unsafe { CloseHandle(handle) };
    ok.then_some((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn same_file_entry(first: &Path, second: &Path) -> bool {
    match (entry_file_identity(first), entry_file_identity(second)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// True only for a case-only spelling change of the same directory entry.
/// Checking the names as well as the file identity prevents a distinct hard
/// link to the same file (or another alias) from bypassing the destination
/// conflict check while still allowing case-only renames on case-insensitive
/// volumes.
fn is_case_only_name_change(path: &Path, new_name: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|old| old.to_lowercase() == new_name.to_lowercase())
}

/// Renames a file or folder in place (same parent directory). Returns the new path.
/// Refuses invalid names (123) and existing destination names (183) instead of overwriting.
/// On case-insensitive volumes a case-only rename resolves the destination to
/// the source entry itself and is therefore allowed to proceed.
pub fn rename_entry(path: &Path, new_name: &str) -> Result<PathBuf, u32> {
    validate_entry_name(new_name)?;
    let Some(parent) = path.parent() else {
        return Err(3);
    };
    let target = parent.join(new_name);
    if path == target {
        return Ok(target);
    }
    if path_exists_no_follow(&target)
        && !(is_case_only_name_change(path, new_name) && same_file_entry(path, &target))
    {
        return Err(183);
    }
    std::fs::rename(path, &target).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)?;
    Ok(target)
}

/// Error code returned by long-running file operations when the user requests cancellation.
pub const ERR_CANCELLED: u32 = 1223; // ERROR_CANCELLED

/// Returns destination paths that already exist in `dest_dir` for the given sources.
pub fn existing_conflicts(sources: &[PathBuf], dest_dir: &Path) -> Vec<PathBuf> {
    let mut conflicts = Vec::new();
    for src in sources {
        if let Some(name) = src.file_name() {
            let target = dest_dir.join(name);
            if src == &target || path_exists_no_follow(&target) {
                conflicts.push(target);
            }
        }
    }
    conflicts
}

/// Measures the total byte size and number of files contained in `sources`
/// (directories are walked recursively; unreadable entries are skipped).
pub fn measure_paths(sources: &[PathBuf]) -> (u64, u64) {
    fn walk(path: &Path, bytes: &mut u64, files: &mut u64) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.is_dir() && !is_reparse_point(&meta) {
            if let Ok(entries) = std::fs::read_dir(path) {
                for entry in entries.flatten() {
                    walk(&entry.path(), bytes, files);
                }
            }
        } else {
            *files += 1;
            *bytes = bytes.saturating_add(meta.len());
        }
    }
    let mut bytes = 0u64;
    let mut files = 0u64;
    for src in sources {
        walk(src, &mut bytes, &mut files);
    }
    (bytes, files)
}

fn copy_file_with_progress(
    src: &Path,
    dst: &Path,
    bytes_done: &mut u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, &str),
) -> Result<(), u32> {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut reader = std::fs::File::open(src).map_err(io_code)?;
    let mut writer = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(io_code)?;
    let mut buf = vec![0u8; 256 * 1024];
    let result = (|| -> Result<(), u32> {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ERR_CANCELLED);
            }
            let read = reader.read(&mut buf).map_err(io_code)?;
            if read == 0 {
                break;
            }
            writer.write_all(&buf[..read]).map_err(io_code)?;
            *bytes_done = bytes_done.saturating_add(read as u64);
            progress(*bytes_done, &name);
        }
        writer.flush().map_err(io_code)
    })();
    if let Err(code) = result {
        drop(writer);
        let _ = std::fs::remove_file(dst);
        return Err(code);
    }
    copy_file_times_and_attributes(src, dst, &writer);
    Ok(())
}

/// Copies last-write/access times and Explorer-visible file attributes
/// (read-only, hidden, system, archive) from the source file. Directory
/// timestamps are not copied (Windows needs backup-semantics handles for those).
fn copy_file_times_and_attributes(src: &Path, dst: &Path, dst_file: &std::fs::File) {
    let Ok(meta) = std::fs::metadata(src) else {
        return;
    };
    let mut times = std::fs::FileTimes::new();
    if let Ok(modified) = meta.modified() {
        times = times.set_modified(modified);
    }
    if let Ok(accessed) = meta.accessed() {
        times = times.set_accessed(accessed);
    }
    let _ = dst_file.set_times(times);
    const ATTR_MASK: u32 = 0x1 | 0x2 | 0x4 | 0x20; // READONLY | HIDDEN | SYSTEM | ARCHIVE
    let attrs = meta.file_attributes() & ATTR_MASK;
    if attrs != 0 {
        let wide: Vec<u16> = dst
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs));
        }
    }
}

fn discard_temp_file(path: &Path) {
    clear_readonly(path);
    let _ = std::fs::remove_file(path);
}

static TEMP_COPY_SEQ: AtomicU64 = AtomicU64::new(1);

fn sibling_temp_path(dst: &Path) -> Result<PathBuf, u32> {
    let parent = dst.parent().ok_or(3u32)?;
    let seq = TEMP_COPY_SEQ.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(format!(".winshell-tmp-{}-{seq}", std::process::id())))
}

/// Copies one file through a sibling temp file and renames it over `dst`, so
/// cancellation or a write failure never truncates a pre-existing destination.
fn copy_file_atomic(
    src: &Path,
    dst: &Path,
    overwrite: bool,
    bytes_done: &mut u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, &str),
) -> Result<(), u32> {
    if !overwrite && path_exists_no_follow(dst) {
        return Err(183);
    }
    let tmp = sibling_temp_path(dst)?;
    if let Err(code) = copy_file_with_progress(src, &tmp, bytes_done, cancel, progress) {
        discard_temp_file(&tmp);
        return Err(code);
    }
    if cancel.load(Ordering::Relaxed) {
        discard_temp_file(&tmp);
        return Err(ERR_CANCELLED);
    }
    if !overwrite && path_exists_no_follow(dst) {
        discard_temp_file(&tmp);
        return Err(183);
    }
    if let Err(first) = std::fs::rename(&tmp, dst) {
        if !(overwrite && std::fs::symlink_metadata(dst).is_ok_and(|m| m.permissions().readonly()))
        {
            discard_temp_file(&tmp);
            return Err(first.raw_os_error().unwrap_or(1) as u32);
        }
        // Overwriting a read-only destination: clear the flag and retry once.
        clear_readonly(dst);
        if let Err(err) = std::fs::rename(&tmp, dst) {
            discard_temp_file(&tmp);
            return Err(err.raw_os_error().unwrap_or(1) as u32);
        }
    }
    Ok(())
}

fn copy_dir_recursive_progress(
    src: &Path,
    dst: &Path,
    overwrite: bool,
    bytes_done: &mut u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, &str),
) -> Result<(), u32> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ERR_CANCELLED);
    }
    let src_meta = std::fs::symlink_metadata(src).map_err(io_code)?;
    if is_reparse_point(&src_meta) || !src_meta.is_dir() {
        return Err(ERR_NOT_SUPPORTED_REPARSE);
    }
    match std::fs::symlink_metadata(dst) {
        Ok(meta) => {
            if is_reparse_point(&meta) {
                return Err(ERR_NOT_SUPPORTED_REPARSE);
            }
            if !meta.is_dir() || !overwrite {
                return Err(183);
            }
        }
        Err(err) if is_not_found(&err) => {
            std::fs::create_dir(dst).map_err(io_code)?;
        }
        Err(err) => return Err(io_code(err)),
    }
    let entries = std::fs::read_dir(src).map_err(io_code)?;
    for entry in entries {
        let entry = entry.map_err(io_code)?;
        let child_src = entry.path();
        let child_dst = dst.join(entry.file_name());
        let meta = std::fs::symlink_metadata(&child_src).map_err(io_code)?;
        if is_reparse_point(&meta) {
            return Err(ERR_NOT_SUPPORTED_REPARSE);
        }
        if meta.is_dir() {
            copy_dir_recursive_progress(
                &child_src, &child_dst, overwrite, bytes_done, cancel, progress,
            )?;
        } else {
            match std::fs::symlink_metadata(&child_dst) {
                Ok(dst_meta) => {
                    if is_reparse_point(&dst_meta) {
                        return Err(ERR_NOT_SUPPORTED_REPARSE);
                    }
                    if dst_meta.is_dir() || !overwrite {
                        return Err(183);
                    }
                }
                Err(err) if is_not_found(&err) => {}
                Err(err) => return Err(io_code(err)),
            }
            copy_file_atomic(
                &child_src, &child_dst, overwrite, bytes_done, cancel, progress,
            )?;
        }
    }
    Ok(())
}

/// Builds the next free sibling name for a same-folder copy, matching Windows
/// Explorer's "name - 副本.ext", "name - 副本 (2).ext" pattern.
fn unique_copy_target(src: &Path) -> Result<PathBuf, u32> {
    let parent = src.parent().ok_or(123u32)?;
    let stem = src
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or(123u32)?;
    let ext = src.extension().and_then(|ext| ext.to_str());
    for index in 1..=9999u32 {
        let base = if index == 1 {
            win_locale::tr_format!("{} - 副本", stem)
        } else {
            win_locale::tr_format!("{} - 副本 ({})", stem, index)
        };
        let name = match ext {
            Some(ext) if !ext.is_empty() => format!("{}.{}", base, ext),
            _ => base,
        };
        let candidate = parent.join(name);
        if !path_exists_no_follow(&candidate) {
            return Ok(candidate);
        }
    }
    Err(80)
}

/// Copies a file or directory into `dest_dir` with byte progress and cancellation.
/// When `overwrite` is false an existing destination yields error 183; when true,
/// files are replaced atomically and same-named directories are merged recursively.
/// Reparse points (junctions/symlinks) are refused with error 50, never followed.
pub fn copy_entry_with_progress(
    src: &Path,
    dest_dir: &Path,
    overwrite: bool,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, &str),
) -> Result<PathBuf, u32> {
    let Some(name) = src.file_name() else {
        return Err(123);
    };
    let src_meta = std::fs::symlink_metadata(src).map_err(io_code)?;
    if is_reparse_point(&src_meta) {
        return Err(ERR_NOT_SUPPORTED_REPARSE);
    }
    if !dest_dir.is_dir() {
        return Err(3);
    }
    let same_dir = src
        .parent()
        .and_then(|parent| std::fs::canonicalize(parent).ok())
        .zip(std::fs::canonicalize(dest_dir).ok())
        .is_some_and(|(a, b)| a == b);
    // Explorer's paste-in-same-folder semantics: instead of overwriting or
    // raising a conflict, create "name - 副本.ext", "name - 副本 (2).ext", ...
    let target = if same_dir || src == dest_dir.join(name) {
        unique_copy_target(src)?
    } else {
        dest_dir.join(name)
    };
    if path_is_within_source_dir(src, dest_dir) {
        return Err(87);
    }
    let src_is_dir = src_meta.is_dir();
    let target_meta = match std::fs::symlink_metadata(&target) {
        Ok(meta) => Some(meta),
        Err(err) if is_not_found(&err) => None,
        Err(err) => return Err(io_code(err)),
    };
    let target_existed = target_meta.is_some();
    if let Some(meta) = &target_meta {
        if is_reparse_point(meta) {
            return Err(ERR_NOT_SUPPORTED_REPARSE);
        }
        if !overwrite || src_is_dir != meta.is_dir() {
            return Err(183);
        }
    }
    let mut bytes_done = 0u64;
    let result = if src_is_dir {
        copy_dir_recursive_progress(src, &target, overwrite, &mut bytes_done, cancel, progress)
    } else {
        copy_file_atomic(src, &target, overwrite, &mut bytes_done, cancel, progress)
    };
    if let Err(code) = result {
        if src_is_dir && !target_existed {
            let _ = remove_path_tree(&target);
        }
        return Err(code);
    }
    Ok(target)
}

/// Copies a file or directory to an exact destination path (fails with 183 if
/// the destination already exists). Used by redo to recreate a copy under its
/// original " - 副本" name.
pub fn copy_entry_to(src: &Path, target: &Path) -> Result<(), u32> {
    let src_meta = std::fs::symlink_metadata(src).map_err(io_code)?;
    if is_reparse_point(&src_meta) {
        return Err(ERR_NOT_SUPPORTED_REPARSE);
    }
    if path_exists_no_follow(target) {
        return Err(183);
    }
    if let Some(parent) = target.parent() {
        if !parent.is_dir() {
            return Err(3);
        }
        if path_is_within_source_dir(src, parent) {
            return Err(87);
        }
    }
    if let Err(code) = copy_path_recursive(src, target) {
        let _ = remove_path_tree(target);
        return Err(code);
    }
    Ok(())
}

/// Copies a file or directory (recursively) into `dest_dir`, keeping its name.
/// Returns the new path. Fails with 183 if a same-named item already exists,
/// 87 when copying a directory into itself/its descendant, or the Win32 error.
pub fn copy_entry(src: &Path, dest_dir: &Path) -> Result<PathBuf, u32> {
    let cancel = AtomicBool::new(false);
    copy_entry_with_progress(src, dest_dir, false, &cancel, &mut |_, _| {})
}

/// Moves a file or directory into `dest_dir` with byte progress and cancellation.
/// Same-volume non-overwriting moves use a single rename; overwriting moves and
/// cross-volume moves copy with progress (replacing/merging when requested) and
/// then remove the source.
pub fn move_entry_with_progress(
    src: &Path,
    dest_dir: &Path,
    overwrite: bool,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, &str),
) -> Result<PathBuf, u32> {
    let Some(name) = src.file_name() else {
        return Err(123);
    };
    let src_meta = std::fs::symlink_metadata(src).map_err(io_code)?;
    if is_reparse_point(&src_meta) {
        return Err(ERR_NOT_SUPPORTED_REPARSE);
    }
    if !dest_dir.is_dir() {
        return Err(3);
    }
    let target = dest_dir.join(name);
    if src == target {
        return Ok(target);
    }
    if path_is_within_source_dir(src, dest_dir) {
        return Err(87);
    }
    let target_meta = match std::fs::symlink_metadata(&target) {
        Ok(meta) => Some(meta),
        Err(err) if is_not_found(&err) => None,
        Err(err) => return Err(io_code(err)),
    };
    let target_exists = target_meta.is_some();
    let src_is_dir = src_meta.is_dir();
    if let Some(meta) = &target_meta {
        if is_reparse_point(meta) {
            return Err(ERR_NOT_SUPPORTED_REPARSE);
        }
        if !overwrite || src_is_dir != meta.is_dir() {
            return Err(183);
        }
    }
    if !target_exists {
        match std::fs::rename(src, &target) {
            Ok(()) => {
                let total = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
                progress(total, &name.to_string_lossy());
                return Ok(target);
            }
            Err(err) if err.raw_os_error() == Some(17) => {
                // ERROR_NOT_SAME_DEVICE: fall through to copy + delete.
            }
            Err(err) => return Err(err.raw_os_error().unwrap_or(1) as u32),
        }
    }
    // Overwrite or cross-volume path: copy with progress, then delete the source.
    // Cancellation is honoured inside the copy; once the copy finished, deleting
    // the source completes the move instead of leaving two copies behind.
    let copied = copy_entry_with_progress(src, dest_dir, overwrite, cancel, progress)?;
    remove_path_tree(src)?;
    Ok(copied)
}

/// Moves a file or directory into `dest_dir`, keeping its name. Same-volume moves
/// use a single rename; cross-volume moves fall back to copy + delete.
pub fn move_entry(src: &Path, dest_dir: &Path) -> Result<PathBuf, u32> {
    let cancel = AtomicBool::new(false);
    move_entry_with_progress(src, dest_dir, false, &cancel, &mut |_, _| {})
}

/// Moves a file or folder to the Recycle Bin (`SHFileOperationW` with `FOF_ALLOWUNDO`),
/// so the operation can be undone from the Windows Recycle Bin like Explorer's Delete.
pub fn delete_to_recycle_bin(path: &Path) -> Result<(), u32> {
    let path_str = path.to_string_lossy();
    if path_str.trim().is_empty() {
        return Err(87);
    }
    if !path_exists_no_follow(path) {
        return Err(2); // ERROR_FILE_NOT_FOUND
    }
    if let Some(root) = std::env::var_os("WIN_SHELL_RECYCLE_ROOT") {
        return fixture_recycle_delete(path, Path::new(&root));
    }
    // SHFileOperationW requires a double-null-terminated list of paths.
    let mut from: Vec<u16> = path_str.encode_utf16().collect();
    from.push(0);
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_NOERRORUI.0) as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        return Err(code as u32);
    }
    if !op.fAnyOperationsAborted.as_bool() {
        Ok(())
    } else {
        Err(1223) // ERROR_CANCELLED
    }
}

/// Isolated Recycle Bin implementation used when `WIN_SHELL_RECYCLE_ROOT` is
/// set (tests/dev): moves the item into that folder and writes a real v2 `$I`
/// metadata record so restore/list/empty exercise the same parser paths
/// without touching the user's real Recycle Bin.
fn fixture_recycle_delete(path: &Path, root: &Path) -> Result<(), u32> {
    std::fs::create_dir_all(root).map_err(io_code)?;
    static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
    let mut id = String::new();
    for _ in 0..64 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed) as u64;
        let candidate = format!("{:X}{:04X}", nanos, seq & 0xFFFF);
        if !root.join(format!("$R{}", candidate)).exists()
            && !root.join(format!("$I{}", candidate)).exists()
        {
            id = candidate;
            break;
        }
    }
    if id.is_empty() {
        return Err(80);
    }
    let payload = root.join(format!("$R{}", id));
    let info = root.join(format!("$I{}", id));
    let size = if path.is_dir() {
        0u64
    } else {
        std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
    };
    move_item_to(path, &payload)?;
    let original = path.to_string_lossy().to_string();
    let mut units: Vec<u16> = original.encode_utf16().collect();
    units.push(0);
    let ticks = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| 116_444_736_000_000_000u64.saturating_add(d.as_nanos() as u64 / 100))
        .unwrap_or(116_444_736_000_000_000);
    let mut bytes = Vec::with_capacity(28 + units.len() * 2);
    bytes.extend_from_slice(&2u64.to_le_bytes());
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&ticks.to_le_bytes());
    bytes.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for unit in units {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    if let Err(err) = std::fs::write(&info, &bytes) {
        let code = io_code(err);
        let _ = move_item_to(&payload, path);
        return Err(code);
    }
    Ok(())
}

/// Permanently deletes a file or directory tree (Shift+Delete behaviour),
/// clearing read-only attributes iteratively first and never following
/// reparse points. Returns a Win32 error code.
pub fn delete_path_permanently(path: &Path) -> Result<(), u32> {
    remove_path_tree(path)
}

// ---------------------------------------------------------------------------
// System clipboard interop (CF_HDROP / "Preferred DropEffect")
// ---------------------------------------------------------------------------

fn wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Builds the `DROPFILES` + UTF-16 double-null-terminated path list payload
/// used for the `CF_HDROP` clipboard format. Pure function so it can be tested
/// without touching the system clipboard.
fn build_dropfiles_bytes(paths: &[PathBuf]) -> Result<Vec<u8>, u32> {
    if paths.is_empty() {
        return Err(87);
    }
    let mut wide: Vec<u16> = Vec::new();
    for path in paths {
        let text = path.to_string_lossy();
        if text.trim().is_empty() {
            return Err(87);
        }
        wide.extend(text.encode_utf16());
        wide.push(0);
    }
    wide.push(0); // final double-null terminator

    let header_size = size_of::<DROPFILES>();
    let header = DROPFILES {
        pFiles: header_size as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: false.into(),
        fWide: true.into(),
    };
    let mut bytes = vec![0u8; header_size + wide.len() * 2];
    unsafe {
        std::ptr::write(bytes.as_mut_ptr() as *mut DROPFILES, header);
        std::ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            bytes.as_mut_ptr().add(header_size),
            wide.len() * 2,
        );
    }
    Ok(bytes)
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self, u32> {
        for _ in 0..5 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(5) // ERROR_ACCESS_DENIED: clipboard held by another process
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn clip_error(err: windows::core::Error) -> u32 {
    // HRESULT_FROM_WIN32 codes have 0x8007 in the high word; keep the Win32 code.
    let code = err.code().0 as u32;
    if code & 0xFFFF_0000 == 0x8007_0000 {
        code & 0xFFFF
    } else {
        code
    }
}

/// Writes one or more paths to the system clipboard as `CF_HDROP` so Explorer
/// and other shell apps can paste them. `cut = true` also sets
/// `Preferred DropEffect = DROPEFFECT_MOVE`.
pub fn write_file_clipboard(paths: &[PathBuf], cut: bool) -> Result<(), u32> {
    let bytes = build_dropfiles_bytes(paths)?;
    let _guard = ClipboardGuard::open()?;
    unsafe { EmptyClipboard() }.map_err(clip_error)?;

    let global = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(clip_error)?;
    let ptr = unsafe { GlobalLock(global) };
    if ptr.is_null() {
        unsafe {
            let _ = GlobalFree(Some(global));
        }
        return Err(8); // ERROR_NOT_ENOUGH_MEMORY
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(global);
    }
    if let Err(err) = unsafe { SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(global.0))) } {
        unsafe {
            let _ = GlobalFree(Some(global));
        }
        return Err(clip_error(err));
    }

    // Preferred DropEffect (optional; failure does not invalidate the file list).
    let format_name = wide_null("Preferred DropEffect");
    let format = unsafe { RegisterClipboardFormatW(PCWSTR(format_name.as_ptr())) };
    if format != 0
        && let Ok(effect_global) = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>()) }
    {
        let effect_ptr = unsafe { GlobalLock(effect_global) };
        if !effect_ptr.is_null() {
            let effect = if cut {
                DROPEFFECT_MOVE.0
            } else {
                DROPEFFECT_COPY.0
            };
            unsafe {
                *(effect_ptr as *mut u32) = effect;
                let _ = GlobalUnlock(effect_global);
            }
            if unsafe { SetClipboardData(format, Some(HANDLE(effect_global.0))) }.is_err() {
                unsafe {
                    let _ = GlobalFree(Some(effect_global));
                }
            }
        } else {
            unsafe {
                let _ = GlobalFree(Some(effect_global));
            }
        }
    }
    Ok(())
}

/// Reads paths from the system clipboard `CF_HDROP` format.
/// Returns `Ok(None)` when the clipboard does not hold files. The bool is
/// `true` when `Preferred DropEffect` indicates a cut/move.
pub fn read_file_clipboard() -> Result<Option<(Vec<PathBuf>, bool)>, u32> {
    if unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32) }.is_err() {
        return Ok(None);
    }
    let _guard = ClipboardGuard::open()?;
    let handle = match unsafe { GetClipboardData(CF_HDROP.0 as u32) } {
        Ok(handle) if !handle.is_invalid() => handle,
        _ => return Ok(None),
    };
    let hdrop = HDROP(handle.0);
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
    if count == 0 {
        return Ok(None);
    }
    let mut paths = Vec::new();
    for index in 0..count {
        let length = unsafe { DragQueryFileW(hdrop, index, None) } as usize;
        if length == 0 {
            continue;
        }
        let mut buffer = vec![0u16; length + 1];
        let written = unsafe { DragQueryFileW(hdrop, index, Some(&mut buffer)) } as usize;
        if written > 0 {
            paths.push(PathBuf::from(String::from_utf16_lossy(&buffer[..written])));
        }
    }
    if paths.is_empty() {
        return Ok(None);
    }

    let mut cut = false;
    let format_name = wide_null("Preferred DropEffect");
    let format = unsafe { RegisterClipboardFormatW(PCWSTR(format_name.as_ptr())) };
    if format != 0
        && let Ok(effect_handle) = unsafe { GetClipboardData(format) }
        && !effect_handle.is_invalid()
    {
        let effect_ptr = unsafe { GlobalLock(HGLOBAL(effect_handle.0)) };
        if !effect_ptr.is_null() {
            let effect = unsafe { *(effect_ptr as *const u32) };
            unsafe {
                let _ = GlobalUnlock(HGLOBAL(effect_handle.0));
            }
            cut = effect == DROPEFFECT_MOVE.0;
        }
    }
    Ok(Some((paths, cut)))
}

/// Returns true when the system clipboard currently contains a `CF_HDROP` file list.
pub fn clipboard_has_files() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32) }.is_ok()
}

/// Empties the clipboard (used after a cut/move paste, like Explorer).
pub fn clear_file_clipboard() -> Result<(), u32> {
    let _guard = ClipboardGuard::open()?;
    unsafe { EmptyClipboard() }.map_err(clip_error)
}

/// Format a Win32 error code into a short zh-CN hint for UI messages.
pub fn describe_error(code: u32) -> String {
    match code {
        2 | 3 => win_locale::tr("找不到指定的文件或文件夹").to_string(),
        5 => win_locale::tr("拒绝访问（权限不足或文件正在使用）").to_string(),
        32 => win_locale::tr("文件正被另一个程序使用").to_string(),
        80 | 183 => win_locale::tr("同名项目已存在").to_string(),
        123 => win_locale::tr("名称无效（包含非法字符或为保留名称）").to_string(),
        145 => win_locale::tr("目录不是空的").to_string(),
        other => win_locale::tr_format!("Win32 错误 {}", other),
    }
}

/// `CMINVOKECOMMANDINFOEX::fMask` value selecting the Unicode fields.
const CMIC_MASK_UNICODE: u32 = 0x0000_4000;

/// Invokes one command ID returned by `QueryContextMenu` on a Shell
/// `IContextMenu`, passing the invoking folder through the Unicode directory
/// field so "新建"/terminal/third-party verbs target the browsed folder.
unsafe fn shell_command_canonical_verb(ctx: &IContextMenu, offset: u32) -> Option<Vec<u16>> {
    let mut buffer = [0u16; 256];
    unsafe {
        let result = ctx.GetCommandString(
            offset as usize,
            GCS_VERBW,
            None,
            windows::core::PSTR(buffer.as_mut_ptr() as *mut u8),
            buffer.len() as u32,
        );
        if result.is_ok() {
            let len = buffer
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(buffer.len());
            if len > 0 {
                let mut verb: Vec<u16> = buffer[..len].to_vec();
                verb.push(0);
                return Some(verb);
            }
        }
    }
    None
}

fn invoke_shell_context_command(
    ctx: &IContextMenu,
    hwnd: HWND,
    cmd: u32,
    working_dir: Option<&Path>,
) -> Result<(), u32> {
    if cmd == 0 {
        return Ok(());
    }
    unsafe {
        let dir_wide: Option<Vec<u16>> = working_dir.map(|dir| {
            dir.as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        });
        let offset = cmd.saturating_sub(1);
        // Prefer the canonical verb string when the handler exposes one. Some
        // `IContextMenu` implementations (notably the default item-array menu
        // behind "属性") resolve verbs by name and mis-target the desktop
        // folder when handed only a numeric offset.
        let canonical = shell_command_canonical_verb(ctx, offset);
        let verb_w = canonical
            .as_ref()
            .map_or(offset as usize as *const u16, |verb| verb.as_ptr());
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: CMIC_MASK_UNICODE,
            hwnd,
            lpVerb: PCSTR(offset as usize as *const u8),
            lpVerbW: PCWSTR(verb_w),
            lpDirectoryW: PCWSTR(
                dir_wide
                    .as_ref()
                    .map_or(std::ptr::null(), |wide| wide.as_ptr()),
            ),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // Context-menu "打开方式" / "选择其他应用" launches the system
        // OpenWith.exe dialog directly from the Shell menu, bypassing
        // win_sysinfo::open_path. Watch that launch too so its off-screen
        // parking position is centered on the monitor hosting the menu.
        let open_with_before = win_sysinfo::open_with::snapshot_for_launch();
        win_sysinfo::open_with::watch_new_open_with(open_with_before, Some(hwnd.0 as isize));
        ctx.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO)
            .map_err(|err| err.code().0 as u32)
    }
}

/// Builds the Shell `IContextMenu` for one or more items using an item array
/// bound through `BHID_SFUIObject`. COM must already be initialized for the
/// calling thread.
fn build_shell_items_context_menu(paths: &[PathBuf]) -> Result<IContextMenu, u32> {
    if paths.is_empty() {
        return Err(87);
    }
    unsafe {
        let mut pidls: Vec<*mut ITEMIDLIST> = Vec::with_capacity(paths.len());
        let built = (|| -> Result<IContextMenu, u32> {
            for path in paths {
                let wide: Vec<u16> = path
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                let parsed = SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None);
                if let Err(err) = parsed {
                    return Err(err.code().0 as u32);
                }
                pidls.push(pidl);
            }
            let pidl_refs: Vec<*const ITEMIDLIST> = pidls
                .iter()
                .map(|pidl| *pidl as *const ITEMIDLIST)
                .collect();
            let array: IShellItemArray =
                SHCreateShellItemArrayFromIDLists(&pidl_refs).map_err(|err| err.code().0 as u32)?;
            array
                .BindToHandler(None, &BHID_SFUIObject)
                .map_err(|err| err.code().0 as u32)
        })();
        for pidl in pidls {
            CoTaskMemFree(Some(pidl as *const _));
        }
        built
    }
}

/// Icon style chosen from an Explorer background menu's "查看" submenu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellViewStyle {
    ExtraLarge,
    Large,
    Medium,
    Small,
    List,
    Details,
    Tiles,
}

/// Sort field chosen from an Explorer background menu's "排序方式" submenu.
/// `ShellBackgroundAction::Sort` may also carry only the ascending/descending
/// choice (`key == None`), leaving the current field untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ShellSortKey {
    #[default]
    Name,
    Size,
    Type,
    Modified,
}

/// Host-applicable commands from the Explorer view background menu. Shell
/// view menus are built for a private `IShellView`, so view/sort/refresh and
/// desktop `ms-settings:` entries (display settings / personalize) must be
/// applied by WinShell itself instead of invoking them on that temporary view
/// or through Shell protocol activation. Every other command (New, Paste,
/// terminal, third-party extensions, properties, ...) is invoked through
/// `IContextMenu`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellBackgroundAction {
    Refresh,
    Paste,
    UndoDelete,
    View(ShellViewStyle),
    AutoArrange,
    AlignToGrid,
    DisplaySettings,
    Personalize,
    Properties,
    CustomizeFolder,
    ShareWith,
    Sort {
        key: Option<ShellSortKey>,
        ascending: Option<bool>,
    },
}

/// Host-handled commands from the native item (`IContextMenu`) menu. Item
/// delete is rerouted to the owning app so it uses the same recycle-bin path
/// and undo history as the in-app Delete key (the raw Shell verb writes to the
/// real Recycle Bin behind the host's back and never enters its undo stack).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellItemAction {
    Delete,
    Properties,
}

/// Current view/sort state used to keep the native Explorer background menu's
/// radio checks in sync with WinShell's own desktop/file-manager state (the
/// temporary `IShellView` behind the menu has its own default state, so the
/// Shell's initial checkmarks and disabled flags cannot be trusted).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ShellBackgroundMenuState {
    pub view: Option<ShellViewStyle>,
    pub sort_key: ShellSortKey,
    pub sort_ascending: bool,
    /// Whether the View submenu's "自动排列图标" / "将图标与网格对齐" items are
    /// currently checked for the owning host.
    pub auto_arrange: bool,
    pub align_to_grid: bool,
    /// True when the owning host has an undoable action on its history stack
    /// (the private `IShellView` used to build this menu has no access to the
    /// host's undo stack).
    pub can_undo_delete: bool,
    /// Short host-side undo verb label (e.g. "删除" / "新建" / "重命名") used
    /// for the background "撤消 ..." item so its text follows the host stack.
    pub undo_label: Option<&'static str>,
}

/// Keeps the `IShellView` alive while its background `IContextMenu` is
/// presented and invoked.
struct ShellContextMenuBuild {
    ctx: IContextMenu,
    keepalive: Option<IShellView>,
    /// First selected item for an item menu. The native "打开方式" verb
    /// launches OpenWith.exe, which on Windows 11 26H2 can show only the
    /// "仅一次 / 始终" buttons with an empty application list under WinShell;
    /// intercept it and open WinShell's own chooser instead.
    open_with_path: Option<PathBuf>,
}

enum ShellMenuOutcome {
    Background(ShellBackgroundAction),
    Item(ShellItemAction),
}

/// Host-handled command IDs injected into the rebuilt background View/Sort
/// menus. Kept above the Shell/extension command range so they can never
/// collide with built-in verbs (e.g. folder "自定义文件夹" uses raw ID 3) or
/// third-party context-menu handlers.
const BG_CMD_REFRESH: u32 = 0x7D01;
const BG_CMD_PASTE: u32 = 0x7D02;
const BG_CMD_VIEW_EXTRA_LARGE: u32 = 0x7D11;
const BG_CMD_VIEW_LARGE: u32 = 0x7D12;
const BG_CMD_VIEW_MEDIUM: u32 = 0x7D13;
const BG_CMD_VIEW_SMALL: u32 = 0x7D14;
const BG_CMD_VIEW_LIST: u32 = 0x7D15;
const BG_CMD_VIEW_DETAILS: u32 = 0x7D16;
const BG_CMD_VIEW_TILES: u32 = 0x7D17;
const BG_CMD_AUTO_ARRANGE: u32 = 0x7D18;
const BG_CMD_ALIGN_TO_GRID: u32 = 0x7D19;
const BG_CMD_SORT_NAME: u32 = 0x7D21;
const BG_CMD_SORT_SECOND: u32 = 0x7D22;
const BG_CMD_SORT_TYPE: u32 = 0x7D23;
const BG_CMD_SORT_FOURTH: u32 = 0x7D24;
const BG_CMD_SORT_ASCENDING: u32 = 0x7D31;
const BG_CMD_SORT_DESCENDING: u32 = 0x7D32;
const BG_CMD_DISPLAY_SETTINGS: u32 = 0x7D41;
const BG_CMD_PERSONALIZE: u32 = 0x7D42;
const BG_CMD_UNDO_DELETE: u32 = 0x7D43;
const BG_CMD_PROPERTIES: u32 = 0x7D44;
const BG_CMD_CUSTOMIZE_FOLDER: u32 = 0x7D45;
const BG_CMD_SHARE_WITH: u32 = 0x7D46;
/// Host-handled command ID injected into a native item context menu for
/// Delete. Kept in the same private range, away from Shell verb IDs.
const ITEM_CMD_DELETE: u32 = 0x7D51;
/// Host-handled command ID for the item menu's Properties verb. The default
/// item-array `IContextMenu` mis-resolves the numeric Properties offset to the
/// desktop ("此项目的属性未知"), so the host opens the property sheet itself.
const ITEM_CMD_PROPERTIES: u32 = 0x7D52;
/// Host-handled command ID for the item menu's "打开方式" / "选择其他应用"
/// verb. The system OpenWith.exe chooser can render only its footer buttons
/// with no applications while WinShell replaces Explorer, so the host opens
/// its built-in chooser instead.
const ITEM_CMD_OPEN_WITH: u32 = 0x7D53;

/// Maps the stable host command IDs from the rebuilt view background menu to
/// a host-side action. `desktop` distinguishes the desktop's sort field order
/// (名称/大小/项目类型/修改日期) from folder views'
/// (名称/修改日期/类型/大小).
fn background_menu_action(cmd: u32, desktop: bool) -> Option<ShellBackgroundAction> {
    use ShellBackgroundAction as Action;
    match cmd {
        BG_CMD_REFRESH => Some(Action::Refresh),
        BG_CMD_PASTE => Some(Action::Paste),
        BG_CMD_VIEW_EXTRA_LARGE => Some(Action::View(ShellViewStyle::ExtraLarge)),
        BG_CMD_VIEW_LARGE => Some(Action::View(ShellViewStyle::Large)),
        BG_CMD_VIEW_MEDIUM => Some(Action::View(ShellViewStyle::Medium)),
        BG_CMD_VIEW_SMALL => Some(Action::View(ShellViewStyle::Small)),
        BG_CMD_VIEW_LIST => Some(Action::View(ShellViewStyle::List)),
        BG_CMD_VIEW_DETAILS => Some(Action::View(ShellViewStyle::Details)),
        BG_CMD_VIEW_TILES => Some(Action::View(ShellViewStyle::Tiles)),
        BG_CMD_AUTO_ARRANGE => Some(Action::AutoArrange),
        BG_CMD_ALIGN_TO_GRID => Some(Action::AlignToGrid),
        BG_CMD_SORT_NAME => Some(Action::Sort {
            key: Some(ShellSortKey::Name),
            ascending: None,
        }),
        BG_CMD_SORT_SECOND => Some(Action::Sort {
            key: Some(if desktop {
                ShellSortKey::Size
            } else {
                ShellSortKey::Modified
            }),
            ascending: None,
        }),
        BG_CMD_SORT_TYPE => Some(Action::Sort {
            key: Some(ShellSortKey::Type),
            ascending: None,
        }),
        BG_CMD_SORT_FOURTH => Some(Action::Sort {
            key: Some(if desktop {
                ShellSortKey::Modified
            } else {
                ShellSortKey::Size
            }),
            ascending: None,
        }),
        BG_CMD_SORT_ASCENDING => Some(Action::Sort {
            key: None,
            ascending: Some(true),
        }),
        BG_CMD_SORT_DESCENDING => Some(Action::Sort {
            key: None,
            ascending: Some(false),
        }),
        BG_CMD_DISPLAY_SETTINGS => Some(Action::DisplaySettings),
        BG_CMD_PERSONALIZE => Some(Action::Personalize),
        BG_CMD_UNDO_DELETE => Some(Action::UndoDelete),
        BG_CMD_PROPERTIES => Some(Action::Properties),
        BG_CMD_CUSTOMIZE_FOLDER => Some(Action::CustomizeFolder),
        BG_CMD_SHARE_WITH => Some(Action::ShareWith),
        _ => None,
    }
}

/// Maps the localized desktop background labels for the two `ms-settings:`
/// entries to WinShell host command IDs. Their raw Shell verbs call
/// `ShellExecuteEx("ms-settings:...")`, which blocks for ~45 s and then fails
/// with "no associated app" while WinShell replaces Explorer.
fn desktop_background_host_command(label: &str) -> Option<u32> {
    let normalized = normalized_menu_label(label);
    let stem = normalized
        .split(['(', '（'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('.');
    match stem {
        "显示设置" | "顯示設定" | "displaysettings" => Some(BG_CMD_DISPLAY_SETTINGS),
        "个性化" | "個人化" | "personalize" | "personalise" => Some(BG_CMD_PERSONALIZE),
        _ => None,
    }
}

fn wide_menu_text(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn append_labeled_item(
    menu: HMENU,
    flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
    id: u32,
    label: &str,
) {
    let wide = wide_menu_text(label);
    let _ = unsafe { AppendMenuW(menu, flags, id as usize, PCWSTR(wide.as_ptr())) };
}

unsafe fn menu_label(menu: HMENU, index: i32) -> String {
    let mut buffer = [0u16; 256];
    let length = unsafe { GetMenuStringW(menu, index as u32, Some(&mut buffer), MF_BYPOSITION) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

fn normalized_menu_label(label: &str) -> String {
    label
        .chars()
        .filter(|ch| *ch != '&' && !ch.is_whitespace())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

/// Matches Explorer's background undo item, whose verb varies with the last
/// action ("撤消 删除", "撤消 新建", "撤消 重命名", "撤消 移动", "撤消 复制",
/// "Undo Move", ...), possibly with mnemonic and a "\tCtrl+Z" suffix.
fn is_undo_delete_label(label: &str) -> bool {
    let normalized = normalized_menu_label(label);
    normalized.starts_with("撤消")
        || normalized.starts_with("撤销")
        || normalized.starts_with("撤回")
        || normalized.starts_with("undo")
}

/// Rewrites the background menu's undo command into a host command. The raw
/// item comes from a temporary private `IShellView`; invoking it only touches
/// that view's own undo manager, so it appeared enabled but did nothing when
/// clicked. Returns true when an existing item was rewritten.
unsafe fn rewrite_undo_delete_item(
    menu: HMENU,
    index: i32,
    can_undo_delete: bool,
    undo_label: Option<&'static str>,
) -> bool {
    unsafe {
        let label = menu_label(menu, index);
        if !is_undo_delete_label(&label) {
            return false;
        }
        let text = if let Some(verb) = undo_label {
            win_locale::tr_format!("撤消 {verb}(&U)\tCtrl+Z")
        } else if can_undo_delete {
            win_locale::tr("撤消(&U)\tCtrl+Z").to_string()
        } else {
            // Keep the raw verb wording when nothing can be undone, just
            // disable it so it cannot act as a dead clickable entry.
            label.clone()
        };
        let wide = wide_menu_text(&text);
        let flags = if can_undo_delete {
            MF_BYPOSITION | MF_STRING
        } else {
            MF_BYPOSITION | MF_STRING | MF_GRAYED | MF_DISABLED
        };
        let _ = ModifyMenuW(
            menu,
            index as u32,
            flags,
            BG_CMD_UNDO_DELETE as usize,
            PCWSTR(wide.as_ptr()),
        );
        true
    }
}

/// Matches the localized top-level Delete verb in a native item menu while
/// avoiding unrelated verbs such as "删除并清空回收站" or third-party secure
/// erase commands ("粉碎文件"). Handles zh-CN "删除(&D)", zh-TW "刪除(&D)" and
/// English "Delete" plus a multi-selection suffix such as "删除 3 个项目" /
/// "Delete 3 items".
fn is_delete_item_label(label: &str) -> bool {
    let normalized = normalized_menu_label(label);
    let head = normalized.split(['\t', '…']).next().unwrap_or_default();
    let stem = head
        .split(['(', '（'])
        .next()
        .unwrap_or(head)
        .trim_end_matches('.');
    if matches!(stem, "删除" | "刪除" | "delete" | "deleted") {
        return true;
    }
    let zh_prefix = stem.starts_with("删除") || stem.starts_with("刪除");
    let zh_multi = zh_prefix
        && (stem.ends_with("个项目")
            || stem.ends_with("個項目")
            || stem.ends_with("项")
            || stem.ends_with("項"))
        && stem.chars().any(|ch| ch.is_ascii_digit());
    let en_multi = stem.starts_with("delete")
        && (stem.ends_with("items") || stem.ends_with("item"))
        && stem.chars().any(|ch| ch.is_ascii_digit());
    zh_multi || en_multi
}

fn menu_label_stem(label: &str) -> String {
    let normalized = normalized_menu_label(label);
    let head = normalized.split('\t').next().unwrap_or_default();
    head.split(['(', '（'])
        .next()
        .unwrap_or(head)
        .trim_end_matches('.')
        .to_string()
}

fn is_properties_item_label(label: &str) -> bool {
    matches!(
        menu_label_stem(label).as_str(),
        "属性" | "屬性" | "properties"
    )
}

fn is_open_with_item_label(label: &str) -> bool {
    matches!(
        menu_label_stem(label).as_str(),
        "打开方式" | "開啟方式" | "openwith"
    )
}

fn is_choose_another_app_label(label: &str) -> bool {
    let normalized = normalized_menu_label(label);
    let head = normalized
        .split(['\t', '…'])
        .next()
        .unwrap_or_default()
        .split(['(', '（'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('.');
    matches!(
        head,
        "选择其他应用" | "選擇其他應用" | "chooseanotherapp" | "moreapps" | "lookforanotherapp"
    )
}

unsafe fn rewrite_menu_item_id(menu: HMENU, index: i32, host_id: u32) -> bool {
    let info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_ID,
        wID: host_id,
        ..Default::default()
    };
    unsafe { SetMenuItemInfoW(menu, index as u32, true, &info) }.is_ok()
}

/// Rewrites the native item menu's host-handled verbs:
/// - Delete must use the owning file manager's recycle-bin pipeline and undo
///   history, so it is only rewritten when `intercept_delete` is true.
/// - Properties must be opened by the host because the raw `IContextMenu`
///   numeric verb targets the desktop folder instead of the item.
/// - Open With / Choose another app must use WinShell's built-in chooser,
///   because system OpenWith.exe can render an empty app list with only the
///   "仅一次 / 始终" footer while WinShell replaces Explorer.
///
/// Returns true when at least one item was rewritten.
unsafe fn rewrite_item_menu_commands(menu: HMENU, intercept_delete: bool) -> bool {
    let mut rewrote = false;
    unsafe {
        let count = GetMenuItemCount(Some(menu));
        for index in 0..count {
            let label = menu_label(menu, index);
            let submenu = GetSubMenu(menu, index);
            if !submenu.0.is_null() {
                if is_open_with_item_label(&label) {
                    let sub_count = GetMenuItemCount(Some(submenu));
                    for sub_index in 0..sub_count {
                        if !GetSubMenu(submenu, sub_index).0.is_null() {
                            continue;
                        }
                        let sub_label = menu_label(submenu, sub_index);
                        if is_choose_another_app_label(&sub_label)
                            && rewrite_menu_item_id(submenu, sub_index, ITEM_CMD_OPEN_WITH)
                        {
                            rewrote = true;
                        }
                    }
                }
                continue;
            }
            let host_id = if is_open_with_item_label(&label) {
                ITEM_CMD_OPEN_WITH
            } else if !intercept_delete {
                continue;
            } else if is_delete_item_label(&label) {
                ITEM_CMD_DELETE
            } else if is_properties_item_label(&label) {
                ITEM_CMD_PROPERTIES
            } else {
                continue;
            };
            if rewrite_menu_item_id(menu, index, host_id) {
                rewrote = true;
            }
        }
    }
    rewrote
}

/// Builds our own fully functional View/Sort cascades using stable command
/// IDs. Explorer assigns different raw IDs depending on the folder provider
/// (desktop 31..25 vs folder 32..26 vs Recycle Bin 35..29), and its private
/// IShellView leaves several of them disabled/mis-checked; rebuilding the two
/// submenus keeps every WinShell action enabled and radio state accurate.
unsafe fn build_view_submenu(
    desktop: bool,
    show_extra_large: bool,
    state: ShellBackgroundMenuState,
) -> Option<HMENU> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let current = state.view;
        let add = |id: u32, style: ShellViewStyle, label: &str| {
            let flags = if current == Some(style) {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            append_labeled_item(menu, flags, id, label);
        };
        if show_extra_large {
            add(
                BG_CMD_VIEW_EXTRA_LARGE,
                ShellViewStyle::ExtraLarge,
                win_locale::tr("超大图标(&X)"),
            );
        }
        add(
            BG_CMD_VIEW_LARGE,
            ShellViewStyle::Large,
            win_locale::tr("大图标(&R)"),
        );
        add(
            BG_CMD_VIEW_MEDIUM,
            ShellViewStyle::Medium,
            win_locale::tr("中等图标(&M)"),
        );
        add(
            BG_CMD_VIEW_SMALL,
            ShellViewStyle::Small,
            win_locale::tr("小图标(&N)"),
        );
        if !desktop {
            add(
                BG_CMD_VIEW_LIST,
                ShellViewStyle::List,
                win_locale::tr("列表(&L)"),
            );
            add(
                BG_CMD_VIEW_DETAILS,
                ShellViewStyle::Details,
                win_locale::tr("详细信息(&D)"),
            );
            add(
                BG_CMD_VIEW_TILES,
                ShellViewStyle::Tiles,
                win_locale::tr("平铺(&S)"),
            );
        }
        append_labeled_item(menu, MF_SEPARATOR, 0, "");
        append_labeled_item(
            menu,
            if state.auto_arrange {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            },
            BG_CMD_AUTO_ARRANGE,
            win_locale::tr("自动排列图标(&A)"),
        );
        append_labeled_item(
            menu,
            if state.align_to_grid {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            },
            BG_CMD_ALIGN_TO_GRID,
            win_locale::tr("将图标与网格对齐(&I)"),
        );
        Some(menu)
    }
}

unsafe fn build_sort_submenu(desktop: bool, state: ShellBackgroundMenuState) -> Option<HMENU> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let entries: [(u32, ShellSortKey, &str); 4] = if desktop {
            [
                (
                    BG_CMD_SORT_NAME,
                    ShellSortKey::Name,
                    win_locale::tr("名称(&N)"),
                ),
                (
                    BG_CMD_SORT_SECOND,
                    ShellSortKey::Size,
                    win_locale::tr("大小"),
                ),
                (
                    BG_CMD_SORT_TYPE,
                    ShellSortKey::Type,
                    win_locale::tr("项目类型"),
                ),
                (
                    BG_CMD_SORT_FOURTH,
                    ShellSortKey::Modified,
                    win_locale::tr("修改日期"),
                ),
            ]
        } else {
            [
                (
                    BG_CMD_SORT_NAME,
                    ShellSortKey::Name,
                    win_locale::tr("名称(&N)"),
                ),
                (
                    BG_CMD_SORT_SECOND,
                    ShellSortKey::Modified,
                    win_locale::tr("修改日期"),
                ),
                (BG_CMD_SORT_TYPE, ShellSortKey::Type, win_locale::tr("类型")),
                (
                    BG_CMD_SORT_FOURTH,
                    ShellSortKey::Size,
                    win_locale::tr("大小"),
                ),
            ]
        };
        for (id, key, label) in entries {
            let flags = if state.sort_key == key {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            append_labeled_item(menu, flags, id, label);
        }
        append_labeled_item(menu, MF_SEPARATOR, 0, "");
        append_labeled_item(
            menu,
            MF_STRING
                | if state.sort_ascending {
                    MF_CHECKED
                } else {
                    MF_STRING
                },
            BG_CMD_SORT_ASCENDING,
            win_locale::tr("递增(&A)"),
        );
        append_labeled_item(
            menu,
            MF_STRING
                | if !state.sort_ascending {
                    MF_CHECKED
                } else {
                    MF_STRING
                },
            BG_CMD_SORT_DESCENDING,
            win_locale::tr("递减(&D)"),
        );
        Some(menu)
    }
}

/// Rewrites the raw Explorer view menu into a WinShell-applicable one:
/// replaces View/Sort with stable fully-enabled submenus, removes unsupported
/// grouping, and replaces Refresh/Paste with host-handled commands whose
/// enabled state follows the clipboard.
unsafe fn prepare_background_menu(menu: HMENU, desktop: bool, state: ShellBackgroundMenuState) {
    unsafe {
        let view_label = wide_menu_text(win_locale::tr("查看(&V)"));
        let sort_label = wide_menu_text(win_locale::tr("排序方式(&O)"));

        // Detect whether Explorer's raw View submenu offers "超大图标":
        // Windows 10 desktop omits it while Win11 26H2/folder views include
        // it. Only present commands that the underlying OS exposes.
        let mut show_extra_large = !desktop;
        let mut raw_view: Option<HMENU> = None;
        for i in 0..GetMenuItemCount(Some(menu)) {
            let label = normalized_menu_label(&menu_label(menu, i));
            if label.contains("查看") || label == "view" {
                let sub = GetSubMenu(menu, i);
                if !sub.0.is_null() {
                    raw_view = Some(sub);
                }
            }
        }
        if let Some(raw_view) = raw_view {
            let mut saw_known_view = false;
            let mut saw_extra_large = false;
            for i in 0..GetMenuItemCount(Some(raw_view)) {
                let label = normalized_menu_label(&menu_label(raw_view, i));
                if label.contains("大图标")
                    || label.contains("largeicon")
                    || label.contains("mediumicon")
                {
                    saw_known_view = true;
                }
                if label.contains("超大") || label.contains("extralarge") {
                    saw_extra_large = true;
                }
            }
            if saw_known_view {
                show_extra_large = saw_extra_large;
            }
        }

        // Remove the provider's own 查看 / 排序方式 / 分组依据 wherever they
        // appear (the folder background provider may omit them or put them
        // elsewhere), then insert our stable, fully-enabled versions first.
        let mut index = 0i32;
        while index < GetMenuItemCount(Some(menu)) {
            let label = normalized_menu_label(&menu_label(menu, index));
            let sub = GetSubMenu(menu, index);
            let is_view = !sub.0.is_null() && (label.contains("查看") || label == "view");
            let is_sort = !sub.0.is_null()
                && (label.contains("排序方式") || label == "sortby" || label == "sort by");
            let is_group = !sub.0.is_null() && (label.contains("分组") || label.contains("group"));
            if is_view || is_sort || is_group {
                let _ = DeleteMenu(menu, index as u32, MF_BYPOSITION);
                continue;
            }
            index += 1;
        }
        if let Some(view) = build_view_submenu(desktop, show_extra_large, state) {
            let _ = InsertMenuW(
                menu,
                0,
                MF_BYPOSITION | MF_POPUP,
                view.0 as usize,
                PCWSTR(view_label.as_ptr()),
            );
        }
        if let Some(sort) = build_sort_submenu(desktop, state) {
            let _ = InsertMenuW(
                menu,
                1,
                MF_BYPOSITION | MF_POPUP,
                sort.0 as usize,
                PCWSTR(sort_label.as_ptr()),
            );
        }

        let refresh_label = wide_menu_text(win_locale::tr("刷新(&E)"));
        let paste_label = wide_menu_text(win_locale::tr("粘贴(&P)"));
        let mut index = 0i32;
        while index < GetMenuItemCount(Some(menu)) {
            let label = normalized_menu_label(&menu_label(menu, index));
            let sub = GetSubMenu(menu, index);
            let is_group = !sub.0.is_null() && (label.contains("分组") || label.contains("group"));
            let is_refresh = sub.0.is_null() && (label.contains("刷新") || label == "refresh");
            let is_paste = sub.0.is_null() && (label.contains("粘贴") || label == "paste");
            if is_group {
                let _ = DeleteMenu(menu, index as u32, MF_BYPOSITION);
                continue;
            }
            if is_refresh {
                let _ = DeleteMenu(menu, index as u32, MF_BYPOSITION);
                let _ = InsertMenuW(
                    menu,
                    index as u32,
                    MF_BYPOSITION | MF_STRING,
                    BG_CMD_REFRESH as usize,
                    PCWSTR(refresh_label.as_ptr()),
                );
            } else if is_paste {
                let _ = DeleteMenu(menu, index as u32, MF_BYPOSITION);
                let flags = if clipboard_has_files() {
                    MF_BYPOSITION | MF_STRING
                } else {
                    MF_BYPOSITION | MF_STRING | MF_GRAYED
                };
                let _ = InsertMenuW(
                    menu,
                    index as u32,
                    flags,
                    BG_CMD_PASTE as usize,
                    PCWSTR(paste_label.as_ptr()),
                );
            }
            index += 1;
        }

        // The unhosted private view's Properties / Customize / Share verbs
        // point at the desktop site (Properties reports "此项目的属性未知"
        // titled 桌面 and Customize does nothing). Reroute them to host
        // actions that open the real folder's property sheet / sharing page.
        if !desktop {
            let share_sub_label = wide_menu_text(win_locale::tr("共享给特定用户(&S)..."));
            for index in 0..GetMenuItemCount(Some(menu)) {
                let label = normalized_menu_label(&menu_label(menu, index));
                let sub = GetSubMenu(menu, index);
                if !sub.0.is_null() {
                    let is_share = label.contains("授予访问权限")
                        || label.contains("授與存取權")
                        || label.contains("giveaccess")
                        || label.contains("grantaccess")
                        || label.contains("sharewith")
                        || label.contains("共享给");
                    if is_share {
                        for _ in 0..GetMenuItemCount(Some(sub)) {
                            let _ = DeleteMenu(sub, 0, MF_BYPOSITION);
                        }
                        let _ = AppendMenuW(
                            sub,
                            MF_STRING | windows::Win32::UI::WindowsAndMessaging::MF_ENABLED,
                            BG_CMD_SHARE_WITH as usize,
                            PCWSTR(share_sub_label.as_ptr()),
                        );
                    }
                    continue;
                }
                let host_id = if label.starts_with("属性")
                    || label.starts_with("屬性")
                    || label == "properties"
                {
                    Some(BG_CMD_PROPERTIES)
                } else if label.starts_with("自定义文件夹")
                    || label.starts_with("自訂資料夾")
                    || label.starts_with("customizethisfolder")
                    || label == "customize"
                {
                    Some(BG_CMD_CUSTOMIZE_FOLDER)
                } else {
                    None
                };
                if let Some(host_id) = host_id {
                    let info = MENUITEMINFOW {
                        cbSize: size_of::<MENUITEMINFOW>() as u32,
                        fMask: MIIM_ID | MIIM_STATE,
                        wID: host_id,
                        fState: MFS_ENABLED,
                        ..Default::default()
                    };
                    let _ = SetMenuItemInfoW(menu, index as u32, true, &info);
                }
            }
        }

        // Reroute the private IShellView's undo-delete item to the host's own
        // undo stack. Explorer's raw item is enabled even though that private
        // view has no history, making it a clickable no-op.
        let mut saw_undo_delete = false;
        for index in 0..GetMenuItemCount(Some(menu)) {
            if !GetSubMenu(menu, index).0.is_null() {
                continue;
            }
            if rewrite_undo_delete_item(menu, index, state.can_undo_delete, state.undo_label) {
                saw_undo_delete = true;
            }
        }
        if !saw_undo_delete && state.can_undo_delete {
            let text = match state.undo_label {
                Some(verb) => win_locale::tr_format!("撤消 {verb}(&U)\tCtrl+Z"),
                None => win_locale::tr("撤消(&U)\tCtrl+Z").to_string(),
            };
            let undo_label = wide_menu_text(&text);
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                BG_CMD_UNDO_DELETE as usize,
                PCWSTR(undo_label.as_ptr()),
            );
        }

        // Desktop background only: reroute the localized Display settings /
        // Personalize entries to WinShell host commands so they open WinShell
        // Settings immediately instead of timing out in ShellExecuteEx.
        if desktop {
            for index in 0..GetMenuItemCount(Some(menu)) {
                if !GetSubMenu(menu, index).0.is_null() {
                    continue;
                }
                let Some(host_id) = desktop_background_host_command(&menu_label(menu, index))
                else {
                    continue;
                };
                let info = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_ID,
                    wID: host_id,
                    ..Default::default()
                };
                let _ = SetMenuItemInfoW(menu, index as u32, true, &info);
            }
        }
    }
}

/// Tracks a native popup menu on `owner`, reopening it at the new cursor
/// position when `TrackPopupMenuEx` returns 0 because the user right-clicked
/// outside the open menu. Windows consumes that outside right-click to
/// dismiss the modal menu, which otherwise feels like every second rapid
/// right-click is lost. Returns the selected command id, or 0 when dismissed
/// by any other means (left click, Esc, focus loss).
pub(crate) fn track_popup_menu_following_right_click(
    menu: HMENU,
    flags: u32,
    screen_x: i32,
    screen_y: i32,
    owner: HWND,
) -> i32 {
    let mut anchor_x = screen_x;
    let mut anchor_y = screen_y;
    let mut reopens = 0u8;
    loop {
        let _ = unsafe { SetForegroundWindow(owner) };
        let command = unsafe { TrackPopupMenuEx(menu, flags, anchor_x, anchor_y, owner, None).0 };
        if command != 0 || reopens >= 8 {
            return command;
        }
        let right_down = || (unsafe { GetAsyncKeyState(VK_RBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        // A dismissing right-button press is still held when the modal menu
        // loop exits. Wait for release so the reopened menu does not get
        // dismissed by the same press.
        if !right_down() {
            return 0;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1000);
        while right_down() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if right_down() {
            return 0;
        }
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            return 0;
        }
        if point.x == anchor_x && point.y == anchor_y {
            return 0;
        }
        anchor_x = point.x;
        anchor_y = point.y;
        reopens += 1;
    }
}

/// Presents a prepared Shell `IContextMenu` on the hidden owner window and
/// invokes the selected command. For background menus, view/sort/refresh
/// commands are returned to the host instead of being invoked on the private
/// Explorer view. The owner window must already be subclassed with `host` in
/// `GWLP_USERDATA`.
#[allow(clippy::too_many_arguments)]
fn present_shell_context_menu(
    build: ShellContextMenuBuild,
    hwnd: HWND,
    host: &mut ShellMenuHost,
    popup_x: i32,
    popup_y: i32,
    working_dir: Option<&Path>,
    background: Option<(bool, ShellBackgroundMenuState)>,
    intercept_item_delete: bool,
) -> Result<Option<ShellMenuOutcome>, u32> {
    let ShellContextMenuBuild {
        ctx,
        keepalive: _keepalive,
        open_with_path,
    } = build;
    unsafe {
        host.ctx3 = ctx.cast::<IContextMenu3>().ok();
        host.ctx2 = if host.ctx3.is_none() {
            ctx.cast::<IContextMenu2>().ok()
        } else {
            None
        };
        let menu = CreatePopupMenu().map_err(|err| err.code().0 as u32)?;
        let outcome = (|| -> Result<Option<ShellMenuOutcome>, u32> {
            // Explorer's view background menu returns a non-zero HRESULT
            // (E_ABORT/0x8000006C or similar) even though it filled the popup
            // with the complete view command set; only an empty menu means
            // the Shell could not build it.
            let _ = ctx.QueryContextMenu(menu, 0, 1, 0x7fff, 0);
            if GetMenuItemCount(Some(menu)) <= 0 {
                return Err(87);
            }
            if let Some((desktop, state)) = background {
                prepare_background_menu(menu, desktop, state);
            } else {
                let _ = rewrite_item_menu_commands(menu, intercept_item_delete);
            }
            let cmd =
                track_popup_menu_following_right_click(menu, 0x0102, popup_x, popup_y, hwnd) as u32;
            if cmd > 0 {
                if let Some((desktop, _)) = background
                    && let Some(action) = background_menu_action(cmd, desktop)
                {
                    return Ok(Some(ShellMenuOutcome::Background(action)));
                }
                if cmd == ITEM_CMD_OPEN_WITH {
                    if let Some(path) = open_with_path.as_deref() {
                        let _ = win_sysinfo::open_with::launch_app_chooser(path);
                    }
                    return Ok(None);
                }
                if cmd == ITEM_CMD_DELETE {
                    return Ok(Some(ShellMenuOutcome::Item(ShellItemAction::Delete)));
                }
                if cmd == ITEM_CMD_PROPERTIES {
                    return Ok(Some(ShellMenuOutcome::Item(ShellItemAction::Properties)));
                }
                invoke_shell_context_command(&ctx, hwnd, cmd, working_dir)?;
            }
            Ok(None)
        })();
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        outcome
    }
}

/// Runs a Shell context menu on a background-thread COM apartment with a
/// hidden popup owner. `build_ctx` receives the owner HWND (required by
/// `IShellFolder::GetUIObjectOf` / `CreateViewObject`) and returns the
/// `IContextMenu` bound to the target items or folder background.
fn run_shell_context_menu<F>(
    screen_x: i32,
    screen_y: i32,
    working_dir: Option<&Path>,
    background: Option<(bool, ShellBackgroundMenuState)>,
    intercept_item_delete: bool,
    build_ctx: F,
) -> Result<Option<ShellMenuOutcome>, u32>
where
    F: FnOnce(HWND) -> Result<ShellContextMenuBuild, u32>,
{
    unsafe {
        let co_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Result<Option<ShellMenuOutcome>, u32> {
            let (popup_x, popup_y) = if screen_x == 0 && screen_y == 0 {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                (pt.x, pt.y)
            } else {
                (screen_x, screen_y)
            };
            let mut host = ShellMenuHost {
                prev_proc: 0,
                ctx2: None,
                ctx3: None,
            };
            let owner_window =
                PopupMenuOwner::create_for_shell(popup_x, popup_y, &mut host as *mut _)
                    .ok_or(1400u32)?;
            let hwnd = owner_window.hwnd();
            let inner = (|| -> Result<Option<ShellMenuOutcome>, u32> {
                let build = build_ctx(hwnd)?;
                present_shell_context_menu(
                    build,
                    hwnd,
                    &mut host,
                    popup_x,
                    popup_y,
                    working_dir,
                    background,
                    intercept_item_delete,
                )
            })();
            // `present_shell_context_menu` clears this on its own path; also
            // clear it when `build_ctx` fails before the menu is presented.
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            inner
        })();
        if co_init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

fn shell_menu_working_dir(paths: &[PathBuf]) -> Option<PathBuf> {
    let first = paths.first()?;
    if !first.is_absolute() {
        return None;
    }
    match first.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => Some(parent.to_path_buf()),
        _ if first.is_dir() => Some(first.clone()),
        _ => None,
    }
}

/// Shows the native Windows Shell context menu (all registered `IContextMenu`
/// shell extensions, including "打开方式", "发送到", "属性", 7-Zip/TortoiseGit/etc.)
/// for the selected paths at the given screen coordinates, and invokes the chosen
/// command. Returns Ok(()) when the menu was shown, even if the user dismissed it.
///
/// Blocks until the menu closes (modal `TrackPopupMenuEx` loop), so callers on
/// a GUI thread must run it on a worker thread. The menu is hosted by a hidden
/// owner window created on the calling thread, never by the GPUI window.
pub fn show_shell_context_menu(paths: &[PathBuf], screen_x: i32, screen_y: i32) -> Result<(), u32> {
    if paths.is_empty() {
        return Err(87);
    }
    let working_dir = shell_menu_working_dir(paths);
    run_shell_context_menu(
        screen_x,
        screen_y,
        working_dir.as_deref(),
        None,
        false,
        |_hwnd| {
            build_shell_items_context_menu(paths).map(|ctx| ShellContextMenuBuild {
                ctx,
                keepalive: None,
                open_with_path: paths.first().cloned(),
            })
        },
    )
    .map(|_| ())
}

/// Native full item context menu for a file manager that wants Delete to be
/// rerouted to its own delete/undo pipeline. Every other verb (open, edit,
/// copy as path, sharing, send-to, compression/extensions, properties, ...)
/// still invokes the real registered Shell command. Pass `intercept_delete`
/// false to keep the raw Shell Delete verb.
pub fn run_shell_items_context_menu(
    paths: &[PathBuf],
    screen_x: i32,
    screen_y: i32,
    intercept_delete: bool,
) -> Result<Option<ShellItemAction>, u32> {
    if paths.is_empty() {
        return Err(87);
    }
    let working_dir = shell_menu_working_dir(paths);
    let outcome = run_shell_context_menu(
        screen_x,
        screen_y,
        working_dir.as_deref(),
        None,
        intercept_delete,
        |_hwnd| {
            build_shell_items_context_menu(paths).map(|ctx| ShellContextMenuBuild {
                ctx,
                keepalive: None,
                open_with_path: paths.first().cloned(),
            })
        },
    )?;
    Ok(match outcome {
        Some(ShellMenuOutcome::Item(action)) => Some(action),
        _ => None,
    })
}

/// Builds Explorer's complete folder view background menu by asking the
/// folder's `IShellView` for its background item (`SVGIO_BACKGROUND`). This
/// includes 查看/排序方式/分组依据/刷新/粘贴 plus registered third-party
/// background verbs (terminal, Git, NVIDIA, 新建, 属性, ...). Falls back to the
/// folder-background `IContextMenu` when the view object cannot be created.
unsafe fn build_view_background_context_menu(
    folder: &IShellFolder,
    hwnd: HWND,
) -> Result<ShellContextMenuBuild, u32> {
    unsafe {
        // The view background menu supplies the complete Explorer verb set
        // (Refresh / Customize / third-party background verbs / New / ...).
        // Its Properties / Customize / Share commands are tied to an unhosted
        // desktop site, so `prepare_background_menu` reroutes those to host
        // commands that target the actual browsed folder.
        if let Ok(view) = folder.CreateViewObject::<IShellView>(hwnd)
            && let Ok(ctx) = view.GetItemObject::<IContextMenu>(SVGIO_BACKGROUND)
        {
            return Ok(ShellContextMenuBuild {
                ctx,
                keepalive: Some(view),
                open_with_path: None,
            });
        }
        let ctx: IContextMenu = folder
            .CreateViewObject(hwnd)
            .map_err(|err| err.code().0 as u32)?;
        Ok(ShellContextMenuBuild {
            ctx,
            keepalive: None,
            open_with_path: None,
        })
    }
}

/// Opens the standard Windows Properties sheet for a folder on a dedicated
/// STA thread. `page` optionally selects a property sheet page by canonical
/// name ("Customize", "Sharing"); pass `None` for the default page.
fn open_folder_property_page(folder: &Path, page: Option<&str>) -> Result<(), u32> {
    if !folder.exists() {
        return Err(2);
    }
    let path = folder.to_path_buf();
    let page = page.map(|value| value.to_string());
    std::thread::Builder::new()
        .name("winshell-folder-props".to_string())
        .spawn(move || unsafe {
            let co_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let page_wide: Option<Vec<u16>> = page
                .as_ref()
                .map(|value| value.encode_utf16().chain(std::iter::once(0)).collect());
            let page_ptr = page_wide
                .as_ref()
                .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr()));
            let _ = SHObjectProperties(None, SHOP_FILEPATH, PCWSTR(wide.as_ptr()), page_ptr);
            if co_init.is_ok() {
                CoUninitialize();
            }
        })
        .map(|_| ())
        .map_err(|_| 8u32)
}

/// Opens the real folder's Properties dialog (General tab).
pub fn open_folder_properties(folder: &Path) -> Result<(), u32> {
    open_folder_property_page(folder, None)
}

/// Opens the real folder's Properties dialog on the Customize page.
pub fn open_folder_customize(folder: &Path) -> Result<(), u32> {
    open_folder_property_page(folder, Some(win_locale::tr("自定义")))
}

/// Opens the real folder's Properties dialog on the Sharing page.
pub fn open_folder_sharing(folder: &Path) -> Result<(), u32> {
    open_folder_property_page(folder, Some(win_locale::tr("共享")))
}

/// Shows the native Explorer folder-background menu for `folder` and returns
/// view/sort/refresh commands for the caller to apply. Blocks until dismissed.
pub fn run_folder_background_context_menu_with_state(
    folder: &Path,
    screen_x: i32,
    screen_y: i32,
    state: ShellBackgroundMenuState,
) -> Result<Option<ShellBackgroundAction>, u32> {
    if folder.as_os_str().is_empty() {
        return Err(87);
    }
    let working_dir = folder.is_dir().then(|| folder.to_path_buf());
    let outcome = run_shell_context_menu(
        screen_x,
        screen_y,
        working_dir.as_deref(),
        Some((false, state)),
        false,
        |hwnd| unsafe {
            let wide: Vec<u16> = folder
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let mut folder_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            let parsed = SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut folder_pidl, 0, None);
            if let Err(err) = parsed {
                return Err(err.code().0 as u32);
            }
            let built = (|| -> Result<ShellContextMenuBuild, u32> {
                let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
                let parent: IShellFolder =
                    SHBindToParent(folder_pidl as *const _, Some(&mut child))
                        .map_err(|err| err.code().0 as u32)?;
                if child.is_null() {
                    return Err(87);
                }
                let folder_object: IShellFolder = parent
                    .BindToObject(child as *const _, None)
                    .map_err(|err| err.code().0 as u32)?;
                build_view_background_context_menu(&folder_object, hwnd)
            })();
            CoTaskMemFree(Some(folder_pidl as *const _));
            built
        },
    )?;
    Ok(match outcome {
        Some(ShellMenuOutcome::Background(action)) => Some(action),
        _ => None,
    })
}

/// Same as `run_folder_background_context_menu_with_state` with the default
/// medium-icon/name-ascending state, for callers that do not track view state.
pub fn run_folder_background_context_menu(
    folder: &Path,
    screen_x: i32,
    screen_y: i32,
) -> Result<Option<ShellBackgroundAction>, u32> {
    run_folder_background_context_menu_with_state(
        folder,
        screen_x,
        screen_y,
        ShellBackgroundMenuState::default(),
    )
}

/// Shows the native Explorer folder-background menu for `folder` (its
/// View/Sort/New/Paste/Open in Terminal and registered background shell
/// extensions) at the given screen coordinates. Unlike
/// `show_shell_background_context_menu`, which always targets the desktop
/// root, this binds an `IShellFolder` for the folder being browsed. Blocks
/// until the menu closes, so callers on a GUI thread must use a worker thread.
pub fn show_folder_background_context_menu(
    folder: &Path,
    screen_x: i32,
    screen_y: i32,
) -> Result<(), u32> {
    run_folder_background_context_menu(folder, screen_x, screen_y).map(|_| ())
}

/// Shows the real Windows desktop background menu and returns view/sort/refresh
/// commands for the caller to apply. Blocks until dismissed.
pub fn run_shell_background_context_menu_with_state(
    screen_x: i32,
    screen_y: i32,
    state: ShellBackgroundMenuState,
) -> Result<Option<ShellBackgroundAction>, u32> {
    let outcome = run_shell_context_menu(
        screen_x,
        screen_y,
        None,
        Some((true, state)),
        false,
        |hwnd| unsafe {
            let desktop: IShellFolder = SHGetDesktopFolder().map_err(|err| err.code().0 as u32)?;
            build_view_background_context_menu(&desktop, hwnd)
        },
    )?;
    Ok(match outcome {
        Some(ShellMenuOutcome::Background(action)) => Some(action),
        _ => None,
    })
}

/// Same as `run_shell_background_context_menu_with_state` with the default
/// medium-icon/name-ascending state.
pub fn run_shell_background_context_menu(
    screen_x: i32,
    screen_y: i32,
) -> Result<Option<ShellBackgroundAction>, u32> {
    run_shell_background_context_menu_with_state(
        screen_x,
        screen_y,
        ShellBackgroundMenuState::default(),
    )
}

/// Shows the real Windows desktop background context menu (including its full
/// classic command set and every registered Shell extension) at physical
/// screen coordinates. Used as the default desktop background menu on all
/// Windows builds and as the final fallback from the custom desktop menu.
/// Falls back to the caller's custom menu when the Shell returns an empty menu.
pub fn show_shell_background_context_menu(screen_x: i32, screen_y: i32) -> Result<(), u32> {
    run_shell_background_context_menu(screen_x, screen_y).map(|_| ())
}

unsafe extern "system" fn collect_shell_dialog_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if unsafe { IsWindowVisible(hwnd) }.as_bool() {
        let mut class_name = [0u16; 32];
        let length = unsafe { GetClassNameW(hwnd, &mut class_name) };
        if length > 0 && String::from_utf16_lossy(&class_name[..length as usize]) == "#32770" {
            let windows = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
            windows.push(hwnd);
        }
    }
    BOOL(1)
}

fn visible_shell_dialog_windows() -> Vec<HWND> {
    let mut windows: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(collect_shell_dialog_window),
            LPARAM(&mut windows as *mut Vec<HWND> as isize),
        );
    }
    windows
}

fn pump_thread_messages() {
    unsafe {
        let mut message = MSG::default();
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// Opens the native combined Properties sheet for a multi-selection of items
/// sharing the same parent folder (the standard Windows shell behavior).
///
/// `SHMultiFileProperties` hosts the sheet out of process and returns before it
/// is shown; if the calling STA thread exits immediately the dialog is torn
/// down again (observed as "nothing happens"). Keep the STA alive, pumping
/// messages, until the new `#32770` property dialog appears and is closed.
pub fn show_multi_properties(paths: &[PathBuf]) -> Result<(), u32> {
    if paths.len() < 2 {
        return Err(87);
    }
    let paths = paths.to_vec();
    std::thread::Builder::new()
        .name("winshell-multi-props".to_string())
        .spawn(move || unsafe {
            let co_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
            let result = (|| -> Result<(), u32> {
                for path in &paths {
                    let wide: Vec<u16> = path
                        .as_os_str()
                        .encode_wide()
                        .chain(std::iter::once(0))
                        .collect();
                    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                    SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None)
                        .map_err(|err| err.code().0 as u32)?;
                    pidls.push(pidl);
                }
                let parent: IShellFolder = SHBindToParent(pidls[0] as *const _, None)
                    .map_err(|err| err.code().0 as u32)?;
                let mut children: Vec<*const ITEMIDLIST> = Vec::with_capacity(pidls.len());
                for &pidl in &pidls {
                    let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
                    let _owner_folder: IShellFolder =
                        SHBindToParent(pidl as *const _, Some(&mut child))
                            .map_err(|err| err.code().0 as u32)?;
                    if child.is_null() {
                        return Err(87);
                    }
                    children.push(child as *const ITEMIDLIST);
                }
                let data_object: IDataObject = parent
                    .GetUIObjectOf(HWND::default(), &children, None)
                    .map_err(|err| err.code().0 as u32)?;
                let before = visible_shell_dialog_windows();
                let call =
                    SHMultiFileProperties(&data_object, 0).map_err(|err| err.code().0 as u32);
                if call.is_ok() {
                    let start = Instant::now();
                    let mut target: Option<HWND> = None;
                    while start.elapsed() < Duration::from_secs(5) {
                        pump_thread_messages();
                        target = visible_shell_dialog_windows()
                            .into_iter()
                            .find(|hwnd| !before.contains(hwnd));
                        if target.is_some() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(30));
                    }
                    if let Some(dialog) = target {
                        let deadline = Instant::now() + Duration::from_secs(600);
                        while Instant::now() < deadline && IsWindow(Some(dialog)).as_bool() {
                            pump_thread_messages();
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    }
                    pump_thread_messages();
                }
                call
            })();
            for pidl in pidls {
                CoTaskMemFree(Some(pidl as *const _));
            }
            if co_init.is_ok() {
                CoUninitialize();
            }
            result
        })
        .map(|_| ())
        .map_err(|_| 8u32)
}

/// Current cursor position in physical screen pixels.
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point).ok()? };
    Some((point.x, point.y))
}

/// Whether the primary mouse button is currently held down.
pub fn left_button_down() -> bool {
    unsafe { (GetAsyncKeyState(1) as u16 & 0x8000) != 0 }
}

/// Result of an outbound OLE file drag (to Explorer, the desktop or another app).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOutcome {
    None,
    Copy,
    Move,
}

#[windows::core::implement(IDropSource)]
struct FileDropSource;

impl IDropSource_Impl for FileDropSource_Impl {
    fn QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
        if fescapepressed.as_bool() {
            HRESULT(0x0004_0101) // DRAGDROP_S_CANCEL
        } else if (grfkeystate.0 & MK_LBUTTON.0) == 0 {
            HRESULT(0x0004_0100) // DRAGDROP_S_DROP
        } else {
            HRESULT(0) // S_OK
        }
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        HRESULT(0x0004_0102) // DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Starts a native OLE drag-and-drop session for the given file paths
/// (`IShellItemArray` -> `IDataObject` + custom `IDropSource` -> `DoDragDrop`),
/// allowing drops onto Explorer windows, the desktop and other OLE drop targets.
/// The caller remains responsible for deleting moved sources when `DragOutcome::Move`
/// is returned (only if they still exist).
pub fn start_file_drag_ole(paths: &[PathBuf], allow_move: bool) -> Result<DragOutcome, u32> {
    if paths.is_empty() {
        return Err(87);
    }
    unsafe {
        let co_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
        let result = (|| {
            for path in paths {
                let wide: Vec<u16> = path
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None)
                    .map_err(|err| err.code().0 as u32)?;
                pidls.push(pidl);
            }
            let ptrs: Vec<*const ITEMIDLIST> =
                pidls.iter().map(|p| *p as *const ITEMIDLIST).collect();
            let array: IShellItemArray =
                SHCreateShellItemArrayFromIDLists(&ptrs).map_err(|err| err.code().0 as u32)?;
            let data_obj: IDataObject = array
                .BindToHandler(None, &BHID_DataObject)
                .map_err(|err| err.code().0 as u32)?;
            let source: IDropSource = FileDropSource.into();
            let allowed = if allow_move {
                DROPEFFECT_COPY | DROPEFFECT_MOVE
            } else {
                DROPEFFECT_COPY
            };
            let mut effect = DROPEFFECT_NONE;
            let hr = DoDragDrop(&data_obj, &source, allowed, &mut effect);
            if hr.is_err() {
                return Err(hr.0 as u32);
            }
            if (effect.0 & DROPEFFECT_MOVE.0) != 0 {
                Ok(DragOutcome::Move)
            } else if (effect.0 & DROPEFFECT_COPY.0) != 0 {
                Ok(DragOutcome::Copy)
            } else {
                Ok(DragOutcome::None)
            }
        })();
        for pidl in pidls {
            CoTaskMemFree(Some(pidl as *const _));
        }
        if co_init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// Extracts the Windows Shell icon for a file or directory as an RGBA PNG.
///
/// Shell item images are requested at the exact `size` (e.g. 48px desktop
/// icons) so the UI never has to upscale a 32px `SHGFI_LARGEICON` bitmap.
/// `SHGetFileInfoW` remains as a fallback for non-existent fixture paths.
pub fn extract_icon_png(path: &Path, is_dir: bool, size: u32) -> Result<Vec<u8>, u32> {
    let parsing = path.to_string_lossy();
    if (path.exists() || parsing.starts_with("::{"))
        && let Ok(png) = extract_parsing_name_icon_png(&parsing, size)
    {
        return Ok(png);
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut info = SHFILEINFOW::default();
    let mut flags = SHGFI_ICON
        | if size <= 16 {
            SHGFI_SMALLICON
        } else {
            SHGFI_LARGEICON
        };
    let attrs = if path.exists() {
        FILE_FLAGS_AND_ATTRIBUTES(0)
    } else {
        flags |= SHGFI_USEFILEATTRIBUTES;
        if is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_NORMAL
        }
    };
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attrs,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    if ok == 0 || info.hIcon.is_invalid() {
        return Err(2);
    }
    let bitmap = unsafe { hicon_to_rgba(info.hIcon) };
    unsafe {
        let _ = DestroyIcon(info.hIcon);
    }
    let (width, height, rgba) = bitmap?;
    encode_png(width, height, &rgba)
}

/// Extracts the Shell icon for a Shell parsing name (`C:\...`, `.lnk`,
/// `shell:AppsFolder\...`, or a namespace like `::{CLSID}`) at `size` px.
pub fn extract_parsing_name_icon_png(parsing: &str, size: u32) -> Result<Vec<u8>, u32> {
    let wide: Vec<u16> = parsing.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let co_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                    .map_err(|err| err.code().0 as u32)?;
            let bitmap = factory
                .GetImage(
                    SIZE {
                        cx: size as i32,
                        cy: size as i32,
                    },
                    SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                )
                .map_err(|err| err.code().0 as u32)?;
            let rgba = hbitmap_to_rgba(bitmap, None);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let (width, height, pixels) = rgba?;
            encode_png(width, height, &pixels)
        })();
        if co_init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// Number of items currently in the Recycle Bin (all drives), if the Shell
/// query succeeds. Uses only the documented `SHQueryRecycleBinW` API.
pub fn recycle_bin_item_count() -> Option<i64> {
    unsafe {
        let mut info = SHQUERYRBINFO {
            cbSize: size_of::<SHQUERYRBINFO>() as u32,
            ..Default::default()
        };
        SHQueryRecycleBinW(PCWSTR::null(), &mut info).ok()?;
        Some(info.i64NumItems)
    }
}

/// True when the Recycle Bin has no items. Honors the isolated fixture root
/// (`WIN_SHELL_RECYCLE_ROOT`) used by verification tests.
pub fn recycle_bin_is_empty() -> bool {
    // Fast path for UI polling: inspect `$I*`/`$R*` pairs in discovered
    // Recycle Bin directories. `SHQueryRecycleBinW(NULL)` enumerates every
    // drive and can stall for tens of seconds on disconnected/removable media.
    !recycle_bin_has_item_records()
}

/// True when any discovered Recycle Bin directory has a Shell-visible item
/// (`$I*` metadata paired with `$R*` payload).
fn recycle_bin_has_item_records() -> bool {
    for root in recycle_bin_roots() {
        if dir_has_recycle_items(&root) {
            return true;
        }
        let Ok(children) = std::fs::read_dir(&root) else {
            continue;
        };
        for child in children.flatten() {
            let is_dir = child.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
            if is_dir && dir_has_recycle_items(&child.path()) {
                return true;
            }
        }
    }
    false
}

/// Extracts the Windows stock empty/full Recycle Bin icon at `size` px.
/// `SIID_RECYCLER` is the empty state and `SIID_RECYCLERFULL` the full state.
pub fn recycle_bin_icon_png(empty: bool, size: u32) -> Result<Vec<u8>, u32> {
    let size = size.clamp(16, 256);
    let siid = if empty {
        SIID_RECYCLER
    } else {
        SIID_RECYCLERFULL
    };
    unsafe {
        let mut info = SHSTOCKICONINFO {
            cbSize: size_of::<SHSTOCKICONINFO>() as u32,
            ..Default::default()
        };
        if SHGetStockIconInfo(siid, SHGSI_ICONLOCATION, &mut info).is_ok() && info.szPath[0] != 0 {
            let mut hicon = HICON::default();
            let icon_size = size | (size << 16);
            let hr = SHDefExtractIconW(
                PCWSTR(info.szPath.as_ptr()),
                info.iIcon,
                0,
                Some(&mut hicon),
                None,
                icon_size,
            );
            if hr.is_ok() && !hicon.is_invalid() {
                let bitmap = hicon_to_rgba(hicon);
                let _ = DestroyIcon(hicon);
                let (width, height, rgba) = bitmap?;
                return encode_png(width, height, &rgba);
            }
        }
        let mut icon = SHSTOCKICONINFO {
            cbSize: size_of::<SHSTOCKICONINFO>() as u32,
            ..Default::default()
        };
        SHGetStockIconInfo(siid, SHGSI_ICON | SHGSI_LARGEICON, &mut icon)
            .map_err(|err| err.code().0 as u32)?;
        if icon.hIcon.is_invalid() {
            return Err(2);
        }
        let bitmap = hicon_to_rgba(icon.hIcon);
        let _ = DestroyIcon(icon.hIcon);
        let (width, height, rgba) = bitmap?;
        encode_png(width, height, &rgba)
    }
}

/// Returns the localized normal display name for a Shell parsing name, e.g.
/// `此电脑` for `::{20D04FE0-3AEA-1069-A2D8-08002B30309D}`.
pub fn shell_item_display_name(parsing: &str) -> Option<String> {
    let wide: Vec<u16> = parsing.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let co_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
            let raw = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
            let text = raw.to_string().ok();
            CoTaskMemFree(Some(raw.0 as *const _));
            text.filter(|name| !name.trim().is_empty())
        })();
        if co_init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

unsafe fn hicon_to_rgba(hicon: HICON) -> Result<(u32, u32, Vec<u8>), u32> {
    let mut icon_info = ICONINFO::default();
    if unsafe { GetIconInfo(hicon, &mut icon_info) }.is_err() {
        return Err(2);
    }
    let result = if icon_info.hbmColor.is_invalid() {
        Err(2)
    } else {
        unsafe { hbitmap_to_rgba(icon_info.hbmColor, Some(icon_info.hbmMask)) }
    };
    if !icon_info.hbmColor.is_invalid() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(icon_info.hbmColor.0));
        }
    }
    if !icon_info.hbmMask.is_invalid() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(icon_info.hbmMask.0));
        }
    }
    result
}

/// Extracts a Shell thumbnail (images, videos, documents, ...) as an RGBA PNG.
/// Uses `IShellItemImageFactory::GetImage` with `SIIGBF_THUMBNAILONLY`;
/// callers should fall back to `extract_icon_png` when this returns an error.
pub fn extract_thumbnail_png(path: &Path, size: u32) -> Result<Vec<u8>, u32> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let co_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                    .map_err(|err| err.code().0 as u32)?;
            let bitmap = factory
                .GetImage(
                    SIZE {
                        cx: size as i32,
                        cy: size as i32,
                    },
                    SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
                )
                .map_err(|err| err.code().0 as u32)?;
            let rgba = hbitmap_to_rgba(bitmap, None);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let (width, height, pixels) = rgba?;
            encode_png(width, height, &pixels)
        })();
        if co_init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// Extracts the Shell icon for a packaged app (`shell:AppsFolder\<AUMID>`) as
/// an RGBA PNG via `IShellItemImageFactory::GetImage(SIIGBF_ICONONLY)`.
pub fn extract_apps_folder_icon_png(app_user_model_id: &str, size: u32) -> Result<Vec<u8>, u32> {
    let parsing = format!("shell:AppsFolder\\{}", app_user_model_id.trim());
    extract_parsing_name_icon_png(&parsing, size)
}

unsafe fn hbitmap_to_rgba(
    hbm_color: HBITMAP,
    hbm_mask: Option<HBITMAP>,
) -> Result<(u32, u32, Vec<u8>), u32> {
    (|| {
        let mut bmp = BITMAP::default();
        let got = unsafe {
            GetObjectW(
                HGDIOBJ(hbm_color.0),
                size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut _ as *mut _),
            )
        };
        if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
            return Err(2);
        }
        let width = bmp.bmWidth as u32;
        let height = bmp.bmHeight as u32;
        let pixel_count = (width as usize).saturating_mul(height as usize);
        let hdc: HDC = unsafe { GetDC(None) };
        if hdc.is_invalid() {
            return Err(2);
        }
        let mut color_bmi = dib_bmi(width, height);
        let mut color = vec![0u8; pixel_count * 4];
        let rows = unsafe {
            GetDIBits(
                hdc,
                hbm_color,
                0,
                height,
                Some(color.as_mut_ptr() as *mut _),
                &mut color_bmi,
                DIB_RGB_COLORS,
            )
        };
        if rows == 0 {
            unsafe {
                ReleaseDC(None, hdc);
            }
            return Err(2);
        }
        let has_alpha = color.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
        if !has_alpha {
            match hbm_mask.filter(|mask| !mask.is_invalid()) {
                Some(mask_bitmap) => {
                    let mut mask_bmi = dib_bmi(width, height);
                    let mut mask = vec![0u8; pixel_count * 4];
                    let mask_rows = unsafe {
                        GetDIBits(
                            hdc,
                            mask_bitmap,
                            0,
                            height,
                            Some(mask.as_mut_ptr() as *mut _),
                            &mut mask_bmi,
                            DIB_RGB_COLORS,
                        )
                    };
                    if mask_rows > 0 {
                        // In a 1bpp icon mask, white pixels mark transparent areas.
                        for index in 0..pixel_count {
                            color[index * 4 + 3] = if mask[index * 4] == 0 { 255 } else { 0 };
                        }
                    } else {
                        for px in color.as_chunks_mut::<4>().0 {
                            px[3] = 255;
                        }
                    }
                }
                None => {
                    for px in color.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                }
            }
        }
        unsafe {
            ReleaseDC(None, hdc);
        }
        for px in color.as_chunks_mut::<4>().0 {
            px.swap(0, 2); // BGRA -> RGBA
        }
        Ok((width, height, color))
    })()
}

fn dib_bmi(width: u32, height: u32) -> BITMAPINFO {
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = width as i32;
    bmi.bmiHeader.biHeight = -(height as i32); // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;
    bmi
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, u32> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|_| 2u32)?;
        writer.write_image_data(rgba).map_err(|_| 2u32)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemID, GetMenuStringW, MENU_ITEM_FLAGS};

    static RECYCLE_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct RecycleEnvGuard {
        root: Option<OsString>,
        cache: Option<OsString>,
    }

    impl RecycleEnvGuard {
        fn capture_and_set(root: &Path, cache: &Path) -> Self {
            let guard = Self {
                root: std::env::var_os("WIN_SHELL_RECYCLE_ROOT"),
                cache: std::env::var_os("WIN_SHELL_RECYCLE_CACHE"),
            };
            unsafe {
                std::env::set_var("WIN_SHELL_RECYCLE_ROOT", root);
                std::env::set_var("WIN_SHELL_RECYCLE_CACHE", cache);
            }
            guard
        }
    }

    impl Drop for RecycleEnvGuard {
        fn drop(&mut self) {
            unsafe {
                match &self.root {
                    Some(value) => std::env::set_var("WIN_SHELL_RECYCLE_ROOT", value),
                    None => std::env::remove_var("WIN_SHELL_RECYCLE_ROOT"),
                }
                match &self.cache {
                    Some(value) => std::env::set_var("WIN_SHELL_RECYCLE_CACHE", value),
                    None => std::env::remove_var("WIN_SHELL_RECYCLE_CACHE"),
                }
            }
        }
    }

    fn write_test_recycle_info(path: &Path, original: &str, size: u64, ticks: u64) {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2u64.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&ticks.to_le_bytes());
        let units: Vec<u16> = original.encode_utf16().chain(std::iter::once(0)).collect();
        bytes.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for unit in units {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(path, bytes).unwrap();
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "win-fs-test-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_and_renames_entries_with_validation() {
        let dir = temp_dir("ops");
        assert_eq!(validate_entry_name(""), Err(123));
        assert_eq!(validate_entry_name("   "), Err(123));
        assert_eq!(validate_entry_name(".."), Err(123));
        assert_eq!(validate_entry_name("a/b"), Err(123));
        assert_eq!(validate_entry_name("bad:name"), Err(123));
        assert_eq!(validate_entry_name("trailing."), Err(123));
        assert_eq!(validate_entry_name("trailing "), Err(123));
        assert_eq!(validate_entry_name("CON"), Err(123));
        assert_eq!(validate_entry_name("nul.txt"), Err(123));
        assert_eq!(validate_entry_name("COM1"), Err(123));
        assert_eq!(validate_entry_name("新建文件夹"), Ok(()));

        let folder = create_folder(&dir, "新建文件夹").unwrap();
        assert!(folder.is_dir());
        assert_eq!(create_folder(&dir, "新建文件夹"), Err(183));

        // Rename folder and file.
        let renamed_dir = rename_entry(&folder, "已重命名").unwrap();
        assert!(renamed_dir.is_dir());
        assert!(!folder.exists());
        let file = dir.join("old.txt");
        std::fs::write(&file, b"x").unwrap();
        let other = dir.join("other.txt");
        std::fs::write(&other, b"y").unwrap();
        assert_eq!(rename_entry(&file, "other.txt"), Err(183));
        assert_eq!(rename_entry(&file, "bad|name"), Err(123));
        let renamed_file = rename_entry(&file, "new.txt").unwrap();
        assert!(renamed_file.exists());
        assert!(!file.exists());
        // Case-only rename on a case-insensitive volume must update the
        // displayed name instead of returning ERROR_ALREADY_EXISTS (183).
        let case_file = dir.join("CaseName.txt");
        std::fs::write(&case_file, b"case").unwrap();
        let case_renamed = rename_entry(&case_file, "casename.txt").unwrap();
        assert_eq!(case_renamed, dir.join("casename.txt"));
        assert_eq!(std::fs::read(&case_renamed).unwrap(), b"case");
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        assert!(names.iter().any(|name| name == "casename.txt"), "{names:?}");
        assert!(
            !names.iter().any(|name| name == "CaseName.txt"),
            "{names:?}"
        );
        assert_eq!(
            rename_entry(&renamed_dir, "已重命名"),
            Ok(renamed_dir.clone())
        );
        // A distinct hard link shares the file identity but is not a case-only
        // rename, so it must still be rejected as an existing destination.
        let hard = dir.join("hard.txt");
        let hard_alias = dir.join("hard-alias.txt");
        std::fs::write(&hard, b"hard").unwrap();
        std::fs::hard_link(&hard, &hard_alias).unwrap();
        assert_eq!(rename_entry(&hard, "hard-alias.txt"), Err(183));
        assert!(hard.exists());
        assert!(hard_alias.exists());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn copies_and_moves_files_and_directories() {
        let dir = temp_dir("copy");
        let src_dir = dir.join("src");
        let dest = dir.join("dest");
        std::fs::create_dir_all(src_dir.join("sub")).unwrap();
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(src_dir.join("a.txt"), b"alpha").unwrap();
        std::fs::write(src_dir.join("sub").join("b.txt"), b"beta").unwrap();

        // Copy directory tree.
        let copied = copy_entry(&src_dir, &dest).unwrap();
        assert_eq!(copied, dest.join("src"));
        assert_eq!(std::fs::read(copied.join("a.txt")).unwrap(), b"alpha");
        assert_eq!(
            std::fs::read(copied.join("sub").join("b.txt")).unwrap(),
            b"beta"
        );
        // Duplicate destination is refused instead of overwriting.
        assert_eq!(copy_entry(&src_dir, &dest), Err(183));
        // Copying a directory into itself is refused.
        assert_eq!(copy_entry(&src_dir, &src_dir), Err(87));
        assert_eq!(copy_entry(&src_dir, &src_dir.join("sub")), Err(87));

        // Move file into dest; source disappears.
        let moved = move_entry(&src_dir.join("a.txt"), &dest).unwrap();
        assert_eq!(moved, dest.join("a.txt"));
        assert!(!src_dir.join("a.txt").exists());
        // Moving an item onto itself is a no-op success.
        assert_eq!(
            move_entry(&dest.join("a.txt"), &dest),
            Ok(dest.join("a.txt"))
        );
        // Moving onto a different existing name is refused.
        let conflict = dir.join("conflict");
        std::fs::create_dir(&conflict).unwrap();
        std::fs::write(conflict.join("a.txt"), b"other").unwrap();
        assert_eq!(move_entry(&dest.join("a.txt"), &conflict), Err(183));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dropfiles_payload_is_well_formed() {
        assert_eq!(build_dropfiles_bytes(&[]), Err(87));
        let payload = build_dropfiles_bytes(&[
            PathBuf::from(r"C:\Alpha\one.txt"),
            PathBuf::from(r"D:\beta two"),
        ])
        .unwrap();
        let header_size = size_of::<DROPFILES>();
        let p_files = u32::from_ne_bytes(payload[0..4].try_into().unwrap()) as usize;
        assert_eq!(p_files, header_size);
        // fWide is the 4 bytes before pFiles? DROPFILES: pFiles(4), pt(8), fNC(4), fWide(4).
        let f_wide = u32::from_ne_bytes(payload[16..20].try_into().unwrap());
        assert_eq!(f_wide, 1);
        let wide: Vec<u16> = payload[header_size..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_ne_bytes([chunk[0], chunk[1]]))
            .collect();
        let text = String::from_utf16_lossy(&wide);
        let parts: Vec<&str> = text.split('\0').collect();
        assert_eq!(parts[0], r"C:\Alpha\one.txt");
        assert_eq!(parts[1], r"D:\beta two");
        // Last two units must be the final double-null terminator.
        assert_eq!(&wide[wide.len() - 2..], &[0, 0]);
        // Read-only check must never touch clipboard contents.
        let _ = clipboard_has_files();
    }

    #[test]
    fn recycle_bin_delete_rejects_missing_targets() {
        assert_eq!(delete_to_recycle_bin(Path::new("")), Err(87));
        let missing = std::env::temp_dir().join("win-fs-no-such-item-xyz");
        assert_eq!(delete_to_recycle_bin(&missing), Err(2));
        assert_eq!(describe_error(183), "同名项目已存在");
        assert!(describe_error(5).contains("拒绝访问"));
    }

    #[test]
    fn recycle_payload_detection_requires_paired_info_record() {
        let dir = temp_dir("recycle-payload");
        let payload = dir.join("$RABC");
        std::fs::write(&payload, b"payload").unwrap();
        assert!(!is_recycle_payload(&payload));
        let info = dir.join("$IABC");
        std::fs::write(&info, b"info").unwrap();
        assert!(is_recycle_payload(&payload));
        assert!(!is_recycle_payload(&info));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recycle_prefix_handles_non_ascii_names_without_panicking() {
        let dir = temp_dir("recycle-non-ascii");
        let folder = dir.join("新建文件夹");
        std::fs::create_dir_all(&folder).unwrap();
        let file = dir.join("说明.txt");
        std::fs::write(&file, b"notes").unwrap();
        assert!(!is_recycle_payload(&folder));
        assert!(!is_recycle_payload(&file));
        assert_eq!(
            strip_recycle_prefix("$R新建文件夹", "$r"),
            Some("新建文件夹")
        );
        assert_eq!(strip_recycle_prefix("新建文件夹", "$R"), None);
        assert_eq!(strip_recycle_prefix("新", "$I"), None);
        let payload = dir.join("$R中文载荷");
        std::fs::create_dir_all(&payload).unwrap();
        assert_eq!(
            recycle_info_path_for(&payload),
            Some(dir.join("$I中文载荷"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn type_labels_cover_common_extensions() {
        assert_eq!(type_label(Path::new("C:\\x"), true), "文件夹");
        assert_eq!(type_label(Path::new("C:\\app.exe"), false), "应用程序");
        assert_eq!(type_label(Path::new("C:\\notes.TXT"), false), "文本文档");
        assert_eq!(type_label(Path::new("C:\\data.csv"), false), "CSV 文件");
        assert_eq!(type_label(Path::new("C:\\readme.md"), false), "MD 文件");
        assert_eq!(type_label(Path::new("C:\\photo.png"), false), "图片");
        assert_eq!(type_label(Path::new("C:\\data.unknown"), false), "文件");
    }

    #[test]
    fn lists_and_sorts_directories_first() {
        let dir = temp_dir("list");
        std::fs::create_dir(dir.join("zeta_folder")).unwrap();
        std::fs::write(dir.join("beta.txt"), b"hello").unwrap();
        std::fs::write(dir.join("Alpha.txt"), b"hello world").unwrap();

        let entries = list_directory(&dir, false).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["zeta_folder", "Alpha.txt", "beta.txt"]);
        assert!(entries[0].is_dir);
        assert_eq!(entries[1].size, 11);
        assert_eq!(entries[1].type_label, "文本文档");
        assert!(entries[1].modified.is_some());

        let mut by_size = entries.clone();
        sort_entries(&mut by_size, SortKey::Size, false);
        assert_eq!(by_size[0].name, "zeta_folder");
        assert_eq!(by_size[1].name, "Alpha.txt");
        assert_eq!(by_size[2].name, "beta.txt");

        let mut by_name_desc = entries.clone();
        sort_entries(&mut by_name_desc, SortKey::Name, false);
        assert_eq!(by_name_desc[0].name, "zeta_folder");
        assert_eq!(by_name_desc[1].name, "beta.txt");
        assert_eq!(by_name_desc[2].name, "Alpha.txt");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn natural_name_order_compares_numeric_runs_by_value() {
        assert_eq!(
            natural_name_order("file2", "file10"),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            natural_name_order("file10", "file2"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            natural_name_order("Alpha.txt", "beta.txt"),
            std::cmp::Ordering::Less
        );
        // Windows StrCmpLogicalW orders leading-zero forms ahead of the shorter
        // representation while still comparing numeric values naturally.
        assert_eq!(natural_name_order("a01", "a1"), std::cmp::Ordering::Less);
        assert_eq!(natural_name_order("a1", "a1"), std::cmp::Ordering::Equal);

        let mut entries: Vec<FsEntry> = ["file10", "file2", "file1"]
            .into_iter()
            .map(|name| FsEntry {
                name: name.to_string(),
                display_name: None,
                path: PathBuf::from(name),
                is_dir: false,
                is_hidden: false,
                is_system: false,
                size: 0,
                modified: None,
                type_label: "文件".to_string(),
                origin: None,
            })
            .collect();
        sort_entries(&mut entries, SortKey::Name, true);
        let ordered: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(ordered, vec!["file1", "file2", "file10"]);
    }

    #[test]
    fn breadcrumb_builds_cumulative_paths() {
        let crumbs = breadcrumb(Path::new(r"C:\Users\demo\Docs"));
        let labels: Vec<&str> = crumbs.iter().map(|(label, _)| label.as_str()).collect();
        assert_eq!(labels, vec!["C:", "Users", "demo", "Docs"]);
        assert_eq!(crumbs[0].1, PathBuf::from(r"C:\"));
        assert_eq!(crumbs[1].1, PathBuf::from(r"C:\Users"));
        assert_eq!(crumbs[3].1, PathBuf::from(r"C:\Users\demo\Docs"));

        let root = breadcrumb(Path::new(r"C:\"));
        assert_eq!(root.len(), 1);
        assert_eq!(root[0].0, "C:");
    }

    #[test]
    fn formats_sizes_and_timestamps() {
        assert_eq!(format_size(512), "512 字节");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.00 MB");
        assert_eq!(format_timestamp(None), "—");
        let now = format_timestamp(Some(SystemTime::now()));
        assert_eq!(now.len(), 16, "timestamp = {now}");
        assert_eq!(&now[4..5], "/");
        assert_eq!(&now[13..14], ":");
    }

    #[test]
    fn extracts_shell_icons_as_png() {
        let dir = temp_dir("icon");
        std::fs::write(dir.join("note.txt"), b"hello").unwrap();
        let folder_png = extract_icon_png(&dir, true, 32).unwrap();
        assert_eq!(
            &folder_png[..8],
            &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]
        );
        let file_png = extract_icon_png(&dir.join("note.txt"), false, 32).unwrap();
        assert_eq!(
            &file_png[..8],
            &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]
        );
        assert!(folder_png.len() > 64 && file_png.len() > 64);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn extracts_shell_thumbnail_as_png() {
        let dir = temp_dir("thumb");
        let png_path = dir.join("swatch.png");
        let mut pixels = Vec::with_capacity(8 * 8 * 4);
        for y in 0..8 {
            for x in 0..8 {
                pixels.extend_from_slice(&[200, (x * 30) as u8, (y * 30) as u8, 255]);
            }
        }
        let png_bytes = encode_png(8, 8, &pixels).unwrap();
        std::fs::write(&png_path, png_bytes).unwrap();
        let thumb = extract_thumbnail_png(&png_path, 32).unwrap();
        assert_eq!(
            &thumb[..8],
            &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]
        );
        assert!(thumb.len() > 64);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn extracts_requested_size_shell_icons() {
        let png = extract_icon_png(Path::new(r"C:\Windows"), true, 48).unwrap();
        let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
        let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
        assert_eq!((width, height), (48, 48));
        let small = extract_icon_png(Path::new(r"C:\Windows"), true, 16).unwrap();
        let sw = u32::from_be_bytes([small[16], small[17], small[18], small[19]]);
        let sh = u32::from_be_bytes([small[20], small[21], small[22], small[23]]);
        assert_eq!((sw, sh), (16, 16));
        let namespace =
            extract_parsing_name_icon_png("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}", 48).unwrap();
        let nw = u32::from_be_bytes([namespace[16], namespace[17], namespace[18], namespace[19]]);
        let nh = u32::from_be_bytes([namespace[20], namespace[21], namespace[22], namespace[23]]);
        assert_eq!((nw, nh), (48, 48));
        assert!(shell_item_display_name("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}").is_some());
    }

    #[test]
    fn recycle_bin_state_icons_extract_for_both_states() {
        let empty = recycle_bin_icon_png(true, 48).unwrap();
        let full = recycle_bin_icon_png(false, 48).unwrap();
        for png in [&empty, &full] {
            assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
            let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
            let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
            assert_eq!((width, height), (48, 48));
        }
        assert_ne!(empty, full, "empty/full Recycle Bin icons must differ");
        // Must complete quickly; polling must never stall the UI.
        let started = std::time::Instant::now();
        let _ = recycle_bin_is_empty();
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn progress_copy_overwrite_conflict_and_cancel() {
        let dir = temp_dir("progress");
        let src_dir = dir.join("src");
        let dest = dir.join("dest");
        std::fs::create_dir_all(src_dir.join("sub")).unwrap();
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(src_dir.join("big.bin"), vec![7u8; 600 * 1024]).unwrap();
        std::fs::write(src_dir.join("sub").join("child.txt"), b"child").unwrap();

        let conflicts = existing_conflicts(std::slice::from_ref(&src_dir), &dest);
        assert!(conflicts.is_empty());
        let (bytes, files) = measure_paths(std::slice::from_ref(&src_dir));
        assert_eq!(bytes, 600 * 1024 + 5);
        assert_eq!(files, 2);

        // Progress callback observes cumulative bytes.
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let copied =
            copy_entry_with_progress(&src_dir, &dest, false, &cancel, &mut |done, name| {
                seen.push((done, name.to_string()));
            })
            .unwrap();
        assert_eq!(copied, dest.join("src"));
        assert_eq!(seen.last().unwrap().0, bytes);
        assert!(
            seen.len() >= 3,
            "chunked copy should report multiple progress steps"
        );

        // Second copy without overwrite refuses; overwrite merges/replaces files.
        assert_eq!(copy_entry(&src_dir, &dest), Err(183));
        assert_eq!(
            existing_conflicts(std::slice::from_ref(&src_dir), &dest).len(),
            1
        );
        std::fs::write(src_dir.join("sub").join("child.txt"), b"updated child").unwrap();
        let overwritten =
            copy_entry_with_progress(&src_dir, &dest, true, &cancel, &mut |_, _| {}).unwrap();
        assert_eq!(
            std::fs::read(overwritten.join("sub").join("child.txt")).unwrap(),
            b"updated child"
        );

        // Cancelled before start leaves no new destination.
        let cancel2 = AtomicBool::new(true);
        let blocked = copy_entry_with_progress(
            &src_dir.join("big.bin"),
            &dir,
            false,
            &cancel2,
            &mut |_, _| {},
        );
        assert_eq!(blocked, Err(ERR_CANCELLED));
        assert!(!dir.join("big.bin").exists());

        // Moving with overwrite replaces the destination file and removes the source.
        let dest2 = dir.join("dest2");
        std::fs::create_dir(&dest2).unwrap();
        std::fs::write(dest2.join("big.bin"), b"old").unwrap();
        let moved = move_entry_with_progress(
            &src_dir.join("big.bin"),
            &dest2,
            true,
            &cancel,
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(moved, dest2.join("big.bin"));
        assert_eq!(std::fs::metadata(&moved).unwrap().len(), 600 * 1024);
        assert!(!src_dir.join("big.bin").exists());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn enumerates_drives_and_quick_access() {
        let drives = logical_drives();
        let c = drives
            .iter()
            .find(|d| d.letter == 'C')
            .expect("expected C: drive");
        assert!(
            c.display_name.contains("(C:)"),
            "display name = {}",
            c.display_name
        );
        assert!(c.total_bytes > 0, "C: capacity should be reported");
        assert!(c.free_bytes <= c.total_bytes);
        for drive in &drives {
            assert!(drive.display_name.contains(&format!("({}:)", drive.letter)));
            assert!(drive.path.is_dir());
        }
        for (label, path) in quick_access() {
            assert!(!label.is_empty());
            assert!(path.is_dir(), "{label} -> {}", path.display());
        }
        assert!(default_folder().is_dir());
        assert!(!libraries().is_empty());
        let _ = network_locations();
        let _ = onedrive_folder();
    }

    #[test]
    fn quick_pins_roundtrip() {
        let dir = std::env::temp_dir().join(format!("winfs-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("quick.txt");
        let a = dir.join("Alpha");
        let b = dir.join("Beta");
        std::fs::create_dir_all(&a).unwrap();
        save_quick_pins_to(&file, &[a.clone(), b.clone()]).unwrap();
        let loaded = load_quick_pins_from(&file);
        assert_eq!(loaded, vec![a.clone(), b.clone()]);
        // Deduplication and blank lines are ignored.
        std::fs::write(
            &file,
            format!(
                "\n{}\r\n{}\r\n{}\r\n",
                a.display(),
                a.display(),
                b.display()
            ),
        )
        .unwrap();
        assert_eq!(load_quick_pins_from(&file), vec![a, b]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recursive_search_finds_nested_and_honours_cancel() {
        let dir = std::env::temp_dir().join(format!("winfs-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a").join("deep")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("target-root.txt"), b"1").unwrap();
        std::fs::write(dir.join("a").join("deep").join("target-deep.txt"), b"2").unwrap();
        std::fs::write(dir.join("b").join("other.txt"), b"3").unwrap();
        let cancel = AtomicBool::new(false);
        let hits = search_recursive(&dir, "TARGET", false, 50, &cancel);
        let names: Vec<&str> = hits.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["target-deep.txt", "target-root.txt"]);
        let limited = search_recursive(&dir, "target", false, 1, &cancel);
        assert_eq!(limited.len(), 1);
        let cancelled = AtomicBool::new(true);
        assert!(search_recursive(&dir, "target", false, 50, &cancelled).is_empty());
        let (parallel, scanned) = search_recursive_parallel(&dir, "TARGET", false, 50, &cancel);
        let parallel_names: Vec<&str> = parallel.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(parallel_names, names);
        assert!(scanned >= 6); // root + a + b + deep + 3 files
        assert!(
            search_recursive_parallel(&dir, "target", false, 50, &cancelled)
                .0
                .is_empty()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn home_recent_and_gallery_scans_filter_and_sort() {
        let dir = temp_dir("views");
        let sub = dir.join("sub");
        std::fs::create_dir_all(sub.join("deep").join("deeper")).unwrap();
        std::fs::write(dir.join("root.txt"), b"root").unwrap();
        std::fs::write(sub.join("nested.txt"), b"nested").unwrap();
        std::fs::write(sub.join("photo.png"), b"png").unwrap();
        std::fs::write(sub.join("deep").join("pic.jpg"), b"jpg").unwrap();
        std::fs::write(
            sub.join("deep").join("deeper").join("too-deep.txt"),
            b"deep",
        )
        .unwrap();

        let recent = recent_files_with_roots(std::slice::from_ref(&dir), 10);
        let recent_names: Vec<&str> = recent.iter().map(|e| e.name.as_str()).collect();
        assert!(recent_names.contains(&"root.txt"));
        assert!(recent_names.contains(&"nested.txt"));
        assert!(!recent_names.contains(&"too-deep.txt"));
        assert!(recent.iter().all(|e| !e.is_dir));

        let gallery = gallery_entries_with_roots(std::slice::from_ref(&dir), 10);
        let gallery_names: Vec<&str> = gallery.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(gallery_names.len(), 2);
        assert!(gallery_names.contains(&"photo.png"));
        assert!(gallery_names.contains(&"pic.jpg"));
        assert!(gallery.iter().all(|e| e.type_label == "图片"));
        assert_eq!(
            gallery_entries_with_roots(std::slice::from_ref(&dir), 1).len(),
            1
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parses_recycle_info_v2() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2u64.to_le_bytes());
        bytes.extend_from_slice(&1234u64.to_le_bytes());
        bytes.extend_from_slice(&116_444_736_010_000_000u64.to_le_bytes());
        let path: Vec<u16> = "C:\\Temp\\note.txt"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        bytes.extend_from_slice(&(path.len() as u32).to_le_bytes());
        for unit in path {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let (size, modified, original) = parse_recycle_info(&bytes).unwrap();
        assert_eq!(size, 1234);
        assert!(modified.is_some());
        assert_eq!(original, "C:\\Temp\\note.txt");
        assert!(parse_recycle_info(&[0u8; 8]).is_none());
    }

    #[test]
    fn recycle_restore_and_permanent_delete_roundtrip() {
        let dir = temp_dir("recycleops");
        let bin = dir.join("$Recycle.Bin").join("S-1-5-21-test");
        std::fs::create_dir_all(&bin).unwrap();
        let original_dir = dir.join("original");
        std::fs::create_dir_all(&original_dir).unwrap();
        let original_file = original_dir.join("恢复我.txt");

        let payload = bin.join("$RABC123.txt");
        std::fs::write(&payload, b"payload").unwrap();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2u64.to_le_bytes());
        bytes.extend_from_slice(&7u64.to_le_bytes());
        bytes.extend_from_slice(&116_444_736_010_000_000u64.to_le_bytes());
        let path: Vec<u16> = original_file
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        bytes.extend_from_slice(&(path.len() as u32).to_le_bytes());
        for unit in path {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let info = bin.join("$IABC123.txt");
        std::fs::write(&info, &bytes).unwrap();

        let restored = restore_recycle_entry(&payload).unwrap();
        assert_eq!(restored, original_file);
        assert!(original_file.exists());
        assert!(!payload.exists());
        assert!(!info.exists());

        // Existing destination blocks restore with 183.
        let payload2 = bin.join("$RDEF456.txt");
        std::fs::write(&payload2, b"x").unwrap();
        let mut bytes2 = bytes.clone();
        // Replace UTF-16 path with a different existing destination.
        let existing = dir.join("existing.txt");
        std::fs::write(&existing, b"old").unwrap();
        let path2: Vec<u16> = existing
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        bytes2.truncate(24);
        bytes2.extend_from_slice(&(path2.len() as u32).to_le_bytes());
        for unit in path2 {
            bytes2.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(bin.join("$IDEF456.txt"), &bytes2).unwrap();
        assert_eq!(restore_recycle_entry(&payload2), Err(183));

        delete_recycle_entry_permanently(&payload2).unwrap();
        assert!(!payload2.exists());
        assert!(!bin.join("$IDEF456.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn permanent_delete_handles_files_and_readonly_directories() {
        let dir = temp_dir("perm-delete");
        std::fs::create_dir_all(dir.join("tree").join("nested")).unwrap();
        let file = dir.join("tree").join("nested").join("locked.txt");
        std::fs::write(&file, b"locked").unwrap();
        let mut perms = std::fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&file, perms).unwrap();
        delete_path_permanently(&dir.join("tree")).unwrap();
        assert!(!dir.join("tree").exists());

        let single = dir.join("single.txt");
        std::fs::write(&single, b"x").unwrap();
        delete_path_permanently(&single).unwrap();
        assert!(!single.exists());
        assert!(delete_path_permanently(&single).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recycle_cache_progress_empty_and_duplicate_names() {
        let _lock = RECYCLE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = temp_dir("recycle-cache");
        let root = dir.join("bin");
        std::fs::create_dir_all(&root).unwrap();
        let cache = dir.join("cache.bin");
        let _env = RecycleEnvGuard::capture_and_set(&root, &cache);
        let ticks = 116_444_736_010_000_000u64;

        // Two entries share the original basename `dup` but come from
        // different folders; one is a file, the other a directory payload.
        write_test_recycle_info(&root.join("$I0001.txt"), r"C:\Work\A\dup.txt", 10, ticks);
        std::fs::write(root.join("$R0001.txt"), b"1234567890").unwrap();
        write_test_recycle_info(&root.join("$I0002"), r"C:\Work\B\dup.txt", 0, ticks);
        std::fs::create_dir_all(root.join("$R0002")).unwrap();
        // Orphan metadata and orphan payload: neither may become a phantom row,
        // but both must be removed by Empty Recycle Bin.
        write_test_recycle_info(&root.join("$IGONE.txt"), r"C:\Gone\x.txt", 1, ticks);
        std::fs::write(root.join("$RGHOST.bin"), b"x").unwrap();
        std::fs::write(root.join("desktop.ini"), b"keep").unwrap();

        let progress = RecycleProgress::new();
        let first = list_recycle_bin_with_progress(&progress);
        assert_eq!(first.len(), 2);
        assert_eq!(progress.total.load(Ordering::Relaxed), 3);
        assert_eq!(progress.done.load(Ordering::Relaxed), 3);
        assert!(progress.finished.load(Ordering::Relaxed));
        assert_eq!(first[0].name, "dup.txt");
        assert_eq!(first[1].name, "dup.txt");
        // Folder-first ordering puts the directory (B) first, so it keeps the
        // plain basename and the file (A) gets a unique suffix.
        assert_eq!(first[0].display_name, None);
        assert_eq!(first[1].display_name.as_deref(), Some("dup (2).txt"));
        assert_eq!(
            first
                .iter()
                .map(|entry| entry.origin.clone())
                .collect::<Vec<_>>(),
            vec![
                Some(PathBuf::from(r"C:\Work\B\dup.txt")),
                Some(PathBuf::from(r"C:\Work\A\dup.txt"))
            ]
        );
        let file_entry = first
            .iter()
            .find(|entry| entry.origin.as_deref() == Some(Path::new(r"C:\Work\A\dup.txt")))
            .unwrap();
        assert!(!file_entry.is_dir);
        assert_eq!(file_entry.size, 10);
        let dir_entry = first
            .iter()
            .find(|entry| entry.origin.as_deref() == Some(Path::new(r"C:\Work\B\dup.txt")))
            .unwrap();
        assert!(dir_entry.is_dir);
        assert!(cache.is_file());

        // Changing the `$I` file invalidates only that cache entry; the other
        // entry stays cached and the display name updates from the new record.
        write_test_recycle_info(
            &root.join("$I0001.txt"),
            r"C:\Work\A\renamed-longer.txt",
            10,
            ticks + 1,
        );
        let second = list_recycle_bin();
        assert_eq!(second.len(), 2);
        assert!(
            second
                .iter()
                .any(|entry| entry.name == "renamed-longer.txt")
        );
        assert!(second.iter().any(|entry| entry.name == "dup.txt"));
        assert!(second.iter().all(|entry| entry.display_name.is_none()));

        let empty_progress = RecycleProgress::new();
        empty_recycle_bin_with_progress(&empty_progress).unwrap();
        assert_eq!(empty_progress.total.load(Ordering::Relaxed), 4);
        assert_eq!(empty_progress.done.load(Ordering::Relaxed), 4);
        assert_eq!(empty_progress.failed.load(Ordering::Relaxed), 0);
        assert!(empty_progress.finished.load(Ordering::Relaxed));
        for name in [
            "$I0001.txt",
            "$R0001.txt",
            "$I0002",
            "$R0002",
            "$IGONE.txt",
            "$RGHOST.bin",
        ] {
            assert!(!root.join(name).exists(), "{name} should be deleted");
        }
        assert!(root.join("desktop.ini").exists());
        assert!(list_recycle_bin().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recycle_unique_display_names_skip_existing_suffix() {
        let make = |name: &str, is_dir: bool| FsEntry {
            name: name.to_string(),
            display_name: None,
            path: PathBuf::from(name),
            is_dir,
            is_hidden: false,
            is_system: false,
            size: 0,
            modified: None,
            type_label: type_label(Path::new(name), is_dir),
            origin: Some(PathBuf::from(format!(r"C:\Work\{name}"))),
        };
        let mut entries = vec![
            make("dup.txt", false),
            make("dup.txt", false),
            make("DUP (2).txt", false),
            make("dup.txt", false),
            make("folder", true),
            make("folder", true),
            make("archive.tar.gz", false),
            make("archive.tar.gz", false),
        ];
        assign_recycle_unique_names(&mut entries);
        assert_eq!(entries[0].display_name, None);
        assert_eq!(entries[1].display_name.as_deref(), Some("dup (3).txt"));
        assert_eq!(entries[2].display_name, None);
        assert_eq!(entries[3].display_name.as_deref(), Some("dup (4).txt"));
        assert_eq!(entries[4].display_name, None);
        assert_eq!(entries[5].display_name.as_deref(), Some("folder (2)"));
        assert_eq!(entries[6].display_name, None);
        assert_eq!(
            entries[7].display_name.as_deref(),
            Some("archive.tar (2).gz")
        );
        assert_eq!(entries[1].name, "dup.txt");
        assert_eq!(entries[5].name, "folder");
    }

    #[test]
    fn parallel_recycle_delete_reports_progress() {
        let _lock = RECYCLE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = temp_dir("recycle-batch");
        let root = dir.join("bin");
        std::fs::create_dir_all(&root).unwrap();
        let cache = dir.join("cache.bin");
        let _env = RecycleEnvGuard::capture_and_set(&root, &cache);
        let ticks = 116_444_736_010_000_000u64;
        let mut expected = Vec::new();
        for index in 0..40u32 {
            let payload = root.join(format!("$R{index:04}.txt"));
            let info = root.join(format!("$I{index:04}.txt"));
            std::fs::write(&payload, b"batch").unwrap();
            write_test_recycle_info(
                &info,
                &format!(r"C:\Batch\file-{index:04}.txt"),
                5,
                ticks + index as u64,
            );
            expected.push(payload);
        }
        let progress = RecycleProgress::new();
        delete_recycle_entries_permanently(&expected, &progress).unwrap();
        assert_eq!(progress.total.load(Ordering::Relaxed), 40);
        assert_eq!(progress.done.load(Ordering::Relaxed), 40);
        assert_eq!(progress.failed.load(Ordering::Relaxed), 0);
        assert!(progress.finished.load(Ordering::Relaxed));
        assert!(list_recycle_bin().is_empty());
        assert!(!dir_has_recycle_files(&root));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn remove_path_tree_skips_directory_junction_targets() {
        let dir = temp_dir("junction-delete");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), b"keep").unwrap();
        let tree = dir.join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join("inner.txt"), b"inner").unwrap();
        let link = tree.join("link");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .status();
        if status.is_ok_and(|s| s.success()) && link.exists() {
            delete_path_permanently(&tree).unwrap();
            assert!(!tree.exists());
            assert!(outside.join("keep.txt").is_file());
            assert_eq!(std::fs::read(outside.join("keep.txt")).unwrap(), b"keep");
        } else {
            std::fs::remove_dir_all(&tree).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn create_text_document_uses_unique_names() {
        let dir = temp_dir("new-text");
        std::fs::create_dir_all(&dir).unwrap();
        let first = create_text_document(&dir).unwrap();
        assert_eq!(first.file_name().unwrap(), "新建文本文档.txt");
        assert!(first.exists());
        let second = create_text_document(&dir).unwrap();
        assert_eq!(second.file_name().unwrap(), "新建文本文档 (2).txt");
        assert!(second.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn view_prefs_round_trip_and_clamp() {
        let dir = temp_dir("view-prefs");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("view-prefs.txt");
        assert_eq!(load_view_prefs_from(&path), ("details".to_string(), 2));
        save_view_prefs_to(&path, "list", 9).unwrap();
        assert_eq!(load_view_prefs_from(&path), ("list".to_string(), 5));
        std::fs::write(&path, "mode=bogus\r\nzoom=abc\r\n").unwrap();
        assert_eq!(load_view_prefs_from(&path), ("details".to_string(), 2));
        assert_eq!(
            load_view_prefs_ext_from(&path),
            ("details".to_string(), 2, true, true)
        );
        save_view_prefs_ext_to(&path, "icons", 4, false, false).unwrap();
        assert_eq!(
            load_view_prefs_ext_from(&path),
            ("icons".to_string(), 4, false, false)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_zip_folder_writes_empty_archive_with_unique_names() {
        let dir = temp_dir("new-zip");
        std::fs::create_dir_all(&dir).unwrap();
        let first = create_zip_folder(&dir).unwrap();
        assert_eq!(first.file_name().unwrap(), "新建压缩(zipped)文件夹.zip");
        let bytes = std::fs::read(&first).unwrap();
        assert_eq!(bytes.len(), 22);
        assert_eq!(&bytes[0..4], b"PK\x05\x06");
        let second = create_zip_folder(&dir).unwrap();
        assert_eq!(
            second.file_name().unwrap(),
            "新建压缩(zipped)文件夹 (2).zip"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_bitmap_image_writes_valid_bmp_with_unique_names() {
        let dir = temp_dir("new-bitmap");
        std::fs::create_dir_all(&dir).unwrap();
        let first = create_bitmap_image(&dir).unwrap();
        assert_eq!(first.file_name().unwrap(), "新建位图图像.bmp");
        let bytes = std::fs::read(&first).unwrap();
        assert_eq!(&bytes[0..2], b"BM");
        assert_eq!(bytes.len(), 54 + 32 * 32 * 3);
        assert_eq!(u32::from_le_bytes(bytes[18..22].try_into().unwrap()), 32);
        assert_eq!(u32::from_le_bytes(bytes[22..26].try_into().unwrap()), 32);
        let second = create_bitmap_image(&dir).unwrap();
        assert_eq!(second.file_name().unwrap(), "新建位图图像 (2).bmp");
        assert!(second.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_shortcut_uses_target_name_and_handles_conflicts() {
        let dir = temp_dir("new-shortcut");
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("note.txt");
        std::fs::write(&target, b"hello").unwrap();
        let first = create_shortcut(&dir, &target, Some("note - 快捷方式")).unwrap();
        assert_eq!(first.file_name().unwrap(), "note - 快捷方式.lnk");
        assert!(first.metadata().unwrap().len() > 100);
        let second = create_shortcut(&dir, &target, Some("note - 快捷方式")).unwrap();
        assert_eq!(second.file_name().unwrap(), "note - 快捷方式 (2).lnk");
        let folder = dir.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let folder_link = create_shortcut(&dir, &folder, Some("folder - 快捷方式")).unwrap();
        assert_eq!(folder_link.file_name().unwrap(), "folder - 快捷方式.lnk");
        let generic = create_shortcut(&dir, &folder, None).unwrap();
        assert_eq!(generic.file_name().unwrap(), "新建快捷方式.lnk");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_folder_copy_creates_numbered_duplicates() {
        let dir = temp_dir("same-folder-copy");
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        let file = dir.join("note.txt");
        std::fs::write(&file, b"hello").unwrap();

        let first = copy_entry(&file, &dir).unwrap();
        assert_eq!(first.file_name().unwrap(), "note - 副本.txt");
        assert_eq!(std::fs::read(&first).unwrap(), b"hello");
        let second = copy_entry(&file, &dir).unwrap();
        assert_eq!(second.file_name().unwrap(), "note - 副本 (2).txt");

        let folder_copy = copy_entry(&dir.join("folder"), &dir).unwrap();
        assert_eq!(folder_copy.file_name().unwrap(), "folder - 副本");
        assert!(folder_copy.is_dir());

        // copy_entry_to restores an exact duplicate path (used by redo).
        let exact = dir.join("exact.txt");
        copy_entry_to(&file, &exact).unwrap();
        assert_eq!(std::fs::read(&exact).unwrap(), b"hello");
        assert_eq!(copy_entry_to(&file, &exact), Err(183));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_and_move_into_case_variant_descendant_are_rejected() {
        let dir = temp_dir("self-nested-case");
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        // Windows paths are case-insensitive: an uppercase spelling must still
        // resolve to the real descendant directory and be rejected before any
        // recursive copy/move can begin.
        let upper_front = PathBuf::from(dir.to_string_lossy().to_uppercase());
        let upper_sub = upper_front.join("SUB");
        assert!(upper_sub.is_dir());

        let cancel = AtomicBool::new(false);
        let mut progress = |_: u64, _: &str| {};
        assert_eq!(
            copy_entry_with_progress(&dir, &upper_sub, true, &cancel, &mut progress),
            Err(87)
        );
        assert_eq!(
            move_entry_with_progress(&dir, &upper_sub, true, &cancel, &mut progress),
            Err(87)
        );
        assert_eq!(copy_entry_to(&dir, &upper_sub.join("copy")), Err(87));
        assert!(!sub.join("copy").exists());
        assert!(!sub.join("sub").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "performance benchmark; run with --release -- --ignored --nocapture"]
    fn benchmark_100k_directory() {
        let dir = std::env::temp_dir().join(format!("winfs-bench-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for index in 0..100_000u32 {
            let folder = if index % 10 == 0 {
                dir.join("sub")
            } else {
                dir.clone()
            };
            std::fs::write(folder.join(format!("file-{index:05}.txt")), b"").unwrap();
        }
        let started = std::time::Instant::now();
        let mut entries = list_directory(&dir, false).unwrap();
        sort_entries(&mut entries, SortKey::Name, true);
        let list_ms = started.elapsed().as_millis();
        assert_eq!(entries.len(), 90_001); // 90k root files + `sub`
        let sub_entries = list_directory(&dir.join("sub"), false).unwrap();
        assert_eq!(sub_entries.len(), 10_000);

        let cancel = AtomicBool::new(false);
        let search_started = std::time::Instant::now();
        let hits = search_recursive(&dir, "file-099", false, 1000, &cancel);
        let search_ms = search_started.elapsed().as_millis();
        eprintln!(
            "BENCH 100k: list+sort={} ms, search(file-099,{} hits)={} ms",
            list_ms,
            hits.len(),
            search_ms
        );
        assert!(
            list_ms < 5000,
            "list+sort of 100k entries took {list_ms} ms"
        );
        assert!(search_ms < 5000, "recursive search took {search_ms} ms");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recycle_bin_is_empty_ignores_orphan_payload_without_item_record() {
        let _lock = RECYCLE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = temp_dir("recycle-orphan-payload");
        let root = dir.join("bin");
        let sid = root.join("S-1-5-21-1234-5678-9012-1001");
        std::fs::create_dir_all(&sid).unwrap();
        let cache = dir.join("cache.bin");
        let _env = RecycleEnvGuard::capture_and_set(&root, &cache);
        let ticks = 116_444_736_010_000_000u64;

        // Leftover payload without its `$I` item record (e.g. a locked `$R`
        // directory surviving Explorer's empty operation): not a Shell item,
        // so the bin must already read empty and the desktop icon must switch
        // to its empty state.
        std::fs::write(sid.join("$RORPHAN.bin"), b"orphan").unwrap();
        assert!(dir_has_recycle_files(&sid));
        assert!(!dir_has_recycle_items(&sid));
        assert!(!recycle_bin_has_item_records());
        assert!(recycle_bin_is_empty());

        // Explorer's own "empty" can also leave orphan `$I` metadata records
        // (no matching `$R` payload), including zero-byte records. Those are
        // not visible Shell items either and must not keep the icon "full".
        write_test_recycle_info(
            &sid.join("$IORPHAN_INFO.bin"),
            r"C:\Work\ghost.bin",
            4,
            ticks,
        );
        std::fs::write(sid.join("$IZERO.tsv"), b"").unwrap();
        assert!(!dir_has_recycle_items(&sid));
        assert!(!recycle_bin_has_item_records());
        assert!(recycle_bin_is_empty());

        // A real item record paired with its payload makes the bin non-empty.
        write_test_recycle_info(&sid.join("$IREAL.bin"), r"C:\Work\real.bin", 4, ticks);
        std::fs::write(sid.join("$RREAL.bin"), b"real").unwrap();
        assert!(dir_has_recycle_items(&sid));
        assert!(recycle_bin_has_item_records());
        assert!(!recycle_bin_is_empty());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recycle_empty_structured_sid_dir_and_locked_payload_never_false_success() {
        use std::os::windows::fs::OpenOptionsExt;

        let _lock = RECYCLE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = temp_dir("recycle-empty-verify");
        let root = dir.join("bin");
        let sid = root.join("S-1-5-21-1234-5678-9012-1001");
        std::fs::create_dir_all(&sid).unwrap();
        let cache = dir.join("cache.bin");
        let _env = RecycleEnvGuard::capture_and_set(&root, &cache);
        let ticks = 116_444_736_010_000_000u64;

        write_test_recycle_info(&sid.join("$I0001.bin"), r"C:\Work\locked.bin", 4, ticks);
        std::fs::write(sid.join("$R0001.bin"), b"lock").unwrap();
        write_test_recycle_info(&sid.join("$I0002.bin"), r"C:\Work\free.bin", 4, ticks);
        std::fs::write(sid.join("$R0002.bin"), b"free").unwrap();
        std::fs::write(sid.join("desktop.ini"), b"keep").unwrap();

        // Hold an exclusive handle (share_mode(0)) so deleting the payload
        // fails with a sharing violation until the handle is dropped.
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(sid.join("$R0001.bin"))
            .unwrap();

        let blocked = RecycleProgress::new();
        assert!(
            empty_recycle_bin_with_progress(&blocked).is_err(),
            "must not report success while a Recycle Bin payload is still on disk"
        );
        assert!(blocked.failed.load(Ordering::Relaxed) >= 1);
        assert!(sid.join("$R0001.bin").exists());
        assert!(sid.join("$I0001.bin").exists());
        // Unlocked entries are still cleaned in the same pass.
        assert!(!sid.join("$R0002.bin").exists());
        assert!(!sid.join("$I0002.bin").exists());
        assert!(!recycle_bin_is_empty());

        drop(locked);
        let retried = RecycleProgress::new();
        empty_recycle_bin_with_progress(&retried).unwrap();
        assert_eq!(retried.failed.load(Ordering::Relaxed), 0);
        assert!(recycle_bin_is_empty());
        assert!(!sid.join("$R0001.bin").exists());
        assert!(!sid.join("$I0001.bin").exists());
        assert!(sid.join("desktop.ini").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    unsafe fn read_unicode_clipboard() -> Option<String> {
        if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32) }.is_err() {
            return None;
        }
        let _guard = ClipboardGuard::open().ok()?;
        let handle = unsafe { GetClipboardData(CF_UNICODETEXT.0 as u32) }.ok()?;
        if handle.is_invalid() {
            return None;
        }
        let ptr = unsafe { GlobalLock(HGLOBAL(handle.0)) };
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        let text_ptr = ptr as *const u16;
        while unsafe { *text_ptr.add(len) } != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text_ptr, len) });
        let _ = unsafe { GlobalUnlock(HGLOBAL(handle.0)) };
        Some(text)
    }

    unsafe fn write_unicode_clipboard(text: &str) {
        let Ok(_guard) = ClipboardGuard::open() else {
            return;
        };
        let _ = unsafe { EmptyClipboard() };
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let Ok(global) = (unsafe { GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) }) else {
            return;
        };
        let ptr = unsafe { GlobalLock(global) };
        if ptr.is_null() {
            let _ = unsafe { GlobalFree(Some(global)) };
            return;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
            let _ = GlobalUnlock(global);
        }
        if unsafe { SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(global.0))) }.is_err() {
            let _ = unsafe { GlobalFree(Some(global)) };
        }
    }

    #[test]
    fn multi_item_shell_menu_builds_and_invokes_copy_path() {
        let dir = temp_dir("shell-context-menu-multi");
        let alpha = dir.join("alpha.txt");
        let beta = dir.join("beta.txt");
        std::fs::write(&alpha, b"alpha").unwrap();
        std::fs::write(&beta, b"beta").unwrap();

        unsafe {
            let co_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let ctx = build_shell_items_context_menu(&[alpha.clone(), beta.clone()])
                .expect("multi-item IShellItemArray/BHID_SFUIObject menu");
            let menu = CreatePopupMenu().expect("popup menu");
            let query = ctx.QueryContextMenu(menu, 0, 1, 0x7fff, 0);
            assert!(query.is_ok(), "QueryContextMenu failed: {query:?}");
            let count = GetMenuItemCount(Some(menu));
            assert!(count > 5, "expected full item menu, got {count} items");

            let mut copy_path_id = None;
            let mut labels = Vec::new();
            for pos in 0..count {
                let mut buf = [0u16; 256];
                let len = GetMenuStringW(menu, pos as u32, Some(&mut buf), MENU_ITEM_FLAGS(0x400));
                if len <= 0 {
                    continue;
                }
                let label = String::from_utf16_lossy(&buf[..len as usize]);
                labels.push(label.clone());
                // Labels are localized and may contain a mnemonic '&' or a
                // trailing accelerator, so normalise before matching.
                let plain: String = label
                    .chars()
                    .filter(|ch| *ch != '&')
                    .collect::<String>()
                    .to_lowercase();
                if plain.contains("复制文件地址")
                    || plain.contains("复制为路径")
                    || plain.contains("copy as path")
                {
                    copy_path_id = Some(GetMenuItemID(menu, pos));
                    break;
                }
            }
            let _ = DestroyMenu(menu);

            let cmd = copy_path_id.unwrap_or_else(|| {
                panic!("menu should expose 复制文件地址 / Copy as path; got: {labels:?}")
            });
            let previous = read_unicode_clipboard();
            // Like the production `present_shell_context_menu`, the owner must
            // be a real window on this thread; passing a null HWND makes Shell
            // handlers such as "复制文件地址" fail with E_FAIL.
            let mut host = ShellMenuHost {
                prev_proc: 0,
                ctx2: None,
                ctx3: None,
            };
            let owner =
                PopupMenuOwner::create_for_shell(0, 0, &mut host as *mut _).expect("owner window");
            invoke_shell_context_command(&ctx, owner.0, cmd, Some(dir.as_path()))
                .expect("InvokeCommand CMINVOKECOMMANDINFOEX should succeed");

            let mut copied = None;
            for _ in 0..30 {
                if let Some(text) = read_unicode_clipboard()
                    && text.contains("alpha.txt")
                    && text.contains("beta.txt")
                {
                    copied = Some(text);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert!(
                copied.is_some(),
                "invoking 复制文件地址 should place both selected paths on the clipboard"
            );
            if let Some(previous) = previous {
                write_unicode_clipboard(&previous);
            }
            if co_init.is_ok() {
                CoUninitialize();
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_menu_action_uses_stable_host_ids() {
        use ShellBackgroundAction as Action;
        assert_eq!(
            background_menu_action(BG_CMD_REFRESH, false),
            Some(Action::Refresh)
        );
        // Raw Shell verb ID 3 ("自定义文件夹") must not be treated as Refresh.
        assert_eq!(background_menu_action(3, false), None);
        assert_eq!(
            background_menu_action(BG_CMD_PASTE, true),
            Some(Action::Paste)
        );
        assert_eq!(
            background_menu_action(BG_CMD_VIEW_DETAILS, false),
            Some(Action::View(ShellViewStyle::Details))
        );
        assert_eq!(
            background_menu_action(BG_CMD_SORT_SECOND, true),
            Some(Action::Sort {
                key: Some(ShellSortKey::Size),
                ascending: None,
            })
        );
        assert_eq!(
            background_menu_action(BG_CMD_SORT_SECOND, false),
            Some(Action::Sort {
                key: Some(ShellSortKey::Modified),
                ascending: None,
            })
        );
        assert_eq!(
            background_menu_action(BG_CMD_SORT_FOURTH, true),
            Some(Action::Sort {
                key: Some(ShellSortKey::Modified),
                ascending: None,
            })
        );
        assert_eq!(
            background_menu_action(BG_CMD_SORT_FOURTH, false),
            Some(Action::Sort {
                key: Some(ShellSortKey::Size),
                ascending: None,
            })
        );
        assert_eq!(
            background_menu_action(BG_CMD_SORT_DESCENDING, true),
            Some(Action::Sort {
                key: None,
                ascending: Some(false),
            })
        );
        assert_eq!(
            background_menu_action(BG_CMD_DISPLAY_SETTINGS, true),
            Some(Action::DisplaySettings)
        );
        assert_eq!(
            background_menu_action(BG_CMD_PERSONALIZE, true),
            Some(Action::Personalize)
        );
    }

    #[test]
    fn desktop_background_host_command_matches_localized_settings_entries() {
        assert_eq!(
            desktop_background_host_command("显示设置(&D)"),
            Some(BG_CMD_DISPLAY_SETTINGS)
        );
        assert_eq!(
            desktop_background_host_command("显示设置"),
            Some(BG_CMD_DISPLAY_SETTINGS)
        );
        assert_eq!(
            desktop_background_host_command("Display settings"),
            Some(BG_CMD_DISPLAY_SETTINGS)
        );
        assert_eq!(
            desktop_background_host_command("&Display settings"),
            Some(BG_CMD_DISPLAY_SETTINGS)
        );
        assert_eq!(
            desktop_background_host_command("个性化(&R)"),
            Some(BG_CMD_PERSONALIZE)
        );
        assert_eq!(
            desktop_background_host_command("&Personalize"),
            Some(BG_CMD_PERSONALIZE)
        );
        assert_eq!(desktop_background_host_command("显示管理"), None);
        assert_eq!(desktop_background_host_command("显示设置管理"), None);
        assert_eq!(desktop_background_host_command("个性化设置(&S)"), None);
        assert_eq!(desktop_background_host_command("自定义文件夹(&F)..."), None);
    }

    #[test]
    fn prepare_background_menu_rewrites_desktop_settings_commands() {
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, DestroyMenu, GetMenuItemID,
            };
            let add_popup = |menu: HMENU, sub: HMENU, label: &str| {
                let wide = wide_menu_text(label);
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(wide.as_ptr()));
            };
            let top = CreatePopupMenu().unwrap();
            let raw_view = CreatePopupMenu().unwrap();
            append_labeled_item(raw_view, MF_STRING, 32019, "中等图标(&M)");
            let raw_sort = CreatePopupMenu().unwrap();
            append_labeled_item(raw_sort, MF_STRING, 32033, "名称(&N)");
            add_popup(top, raw_view, "查看(&V)");
            add_popup(top, raw_sort, "排序方式(&O)");
            append_labeled_item(top, MF_STRING, 32001, "刷新(&E)");
            append_labeled_item(top, MF_STRING, 104, "显示设置(&D)");
            append_labeled_item(top, MF_STRING, 33, "NVIDIA App");
            append_labeled_item(top, MF_STRING, 107, "个性化(&R)");

            prepare_background_menu(
                top,
                true,
                ShellBackgroundMenuState {
                    view: Some(ShellViewStyle::Medium),
                    sort_key: ShellSortKey::Name,
                    sort_ascending: true,
                    auto_arrange: true,
                    align_to_grid: true,
                    can_undo_delete: false,
                    undo_label: None,
                },
            );

            let count = GetMenuItemCount(Some(top));
            let mut display_id = None;
            let mut personalize_id = None;
            let mut nvidia_id = None;
            for index in 0..count {
                match menu_label(top, index).as_str() {
                    "显示设置(&D)" => display_id = Some(GetMenuItemID(top, index)),
                    "个性化(&R)" => personalize_id = Some(GetMenuItemID(top, index)),
                    "NVIDIA App" => nvidia_id = Some(GetMenuItemID(top, index)),
                    _ => {}
                }
            }
            assert_eq!(display_id, Some(BG_CMD_DISPLAY_SETTINGS));
            assert_eq!(personalize_id, Some(BG_CMD_PERSONALIZE));
            assert_eq!(nvidia_id, Some(33), "third-party command ID untouched");
            let _ = DestroyMenu(top);

            // Folder background menus must keep raw IDs untouched even when
            // an extension happens to use the same localized label.
            let folder = CreatePopupMenu().unwrap();
            let folder_view = CreatePopupMenu().unwrap();
            append_labeled_item(folder_view, MF_STRING, 32019, "中等图标(&M)");
            let folder_sort = CreatePopupMenu().unwrap();
            append_labeled_item(folder_sort, MF_STRING, 32033, "名称(&N)");
            add_popup(folder, folder_view, "查看(&V)");
            add_popup(folder, folder_sort, "排序方式(&O)");
            append_labeled_item(folder, MF_STRING, 104, "显示设置(&D)");
            prepare_background_menu(folder, false, ShellBackgroundMenuState::default());
            let folder_count = GetMenuItemCount(Some(folder));
            let raw_display_id = (0..folder_count).find_map(|index| {
                (menu_label(folder, index) == "显示设置(&D)").then(|| GetMenuItemID(folder, index))
            });
            assert_eq!(raw_display_id, Some(104));
            let _ = DestroyMenu(folder);
        }
    }

    #[test]
    fn prepare_background_menu_rebuilds_view_sort_and_keeps_customize() {
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, DestroyMenu, GetMenuState,
            };
            let add_popup = |menu: HMENU, sub: HMENU, label: &str| {
                let wide = wide_menu_text(label);
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(wide.as_ptr()));
            };
            let top = CreatePopupMenu().unwrap();
            let raw_view = CreatePopupMenu().unwrap();
            append_labeled_item(raw_view, MF_STRING | MF_GRAYED, 31, "raw");
            let raw_sort = CreatePopupMenu().unwrap();
            append_labeled_item(raw_sort, MF_STRING | MF_GRAYED, 21, "raw");
            let raw_group = CreatePopupMenu().unwrap();
            append_labeled_item(raw_group, MF_STRING | MF_GRAYED, 13, "raw group");
            add_popup(top, raw_view, "查看(&V)");
            add_popup(top, raw_sort, "排序方式(&O)");
            add_popup(top, raw_group, "分组依据(&P)");
            append_labeled_item(top, MF_STRING, 3, "刷新(&E)");
            append_labeled_item(top, MF_SEPARATOR, 0, "");
            append_labeled_item(top, MF_STRING, 3, "自定义文件夹(&F)...");
            append_labeled_item(top, MF_SEPARATOR, 0, "");
            append_labeled_item(top, MF_STRING | MF_GRAYED, 2, "粘贴(&P)");
            append_labeled_item(top, MF_STRING, 34, "属性(&R)");
            let raw_share = CreatePopupMenu().unwrap();
            append_labeled_item(raw_share, MF_STRING, 35, "");
            add_popup(top, raw_share, "授予访问权限(&G)");

            prepare_background_menu(
                top,
                false,
                ShellBackgroundMenuState {
                    view: Some(ShellViewStyle::Details),
                    sort_key: ShellSortKey::Modified,
                    sort_ascending: false,
                    auto_arrange: true,
                    align_to_grid: true,
                    can_undo_delete: false,
                    undo_label: None,
                },
            );

            let count = GetMenuItemCount(Some(top));
            assert_eq!(
                count, 9,
                "group-by should be removed and refresh/paste rebuilt"
            );
            let labels: Vec<String> = (0..count).map(|i| menu_label(top, i)).collect();
            assert!(labels[0].contains("查看"));
            assert!(labels[1].contains("排序方式"));
            assert!(!labels.iter().any(|label| label.contains("分组")));
            assert_eq!(GetMenuItemID(top, 2), BG_CMD_REFRESH);
            assert_eq!(
                GetMenuItemID(top, 4),
                BG_CMD_CUSTOMIZE_FOLDER,
                "自定义文件夹 reroutes to host folder properties"
            );
            assert_eq!(menu_label(top, 4), "自定义文件夹(&F)...");
            assert_eq!(menu_label(top, 7), "属性(&R)");
            assert_eq!(
                GetMenuItemID(top, 7),
                BG_CMD_PROPERTIES,
                "属性 reroutes to host folder properties"
            );
            let share = GetSubMenu(top, 8);
            assert_eq!(GetMenuItemCount(Some(share)), 1);
            assert_eq!(GetMenuItemID(share, 0), BG_CMD_SHARE_WITH);
            assert!(menu_label(share, 0).contains("共享给特定用户"));
            assert_eq!(GetMenuItemID(top, 6), BG_CMD_PASTE);

            let view = GetSubMenu(top, 0);
            assert_eq!(GetMenuItemCount(Some(view)), 10);
            let mut details_checked = false;
            for i in 0..GetMenuItemCount(Some(view)) {
                let id = GetMenuItemID(view, i);
                let state = GetMenuState(view, i as u32, MF_BYPOSITION);
                if menu_label(view, i).is_empty() {
                    continue;
                }
                assert_eq!(state & 0x3, 0, "view command {id} must be enabled");
                if id == BG_CMD_VIEW_DETAILS {
                    details_checked = state & MF_CHECKED.0 != 0;
                }
            }
            assert!(
                details_checked,
                "当前 View checkmark should follow host state"
            );

            let sort = GetSubMenu(top, 1);
            let sort_labels: Vec<String> = (0..GetMenuItemCount(Some(sort)))
                .map(|i| menu_label(sort, i))
                .collect();
            assert!(sort_labels.iter().any(|label| label == "修改日期"));
            assert!(sort_labels.iter().any(|label| label == "大小"));
            let mut modified_checked = false;
            let mut desc_checked = false;
            for i in 0..GetMenuItemCount(Some(sort)) {
                let id = GetMenuItemID(sort, i);
                let state = GetMenuState(sort, i as u32, MF_BYPOSITION);
                if id == BG_CMD_SORT_SECOND {
                    modified_checked = state & MF_CHECKED.0 != 0;
                }
                if id == BG_CMD_SORT_DESCENDING {
                    desc_checked = state & MF_CHECKED.0 != 0;
                }
                if id == BG_CMD_SORT_ASCENDING || id == BG_CMD_SORT_DESCENDING {
                    assert_eq!(state & 0x3, 0, "sort direction must be enabled");
                }
            }
            assert!(
                modified_checked,
                "修改日期 should be checked for folder sort"
            );
            assert!(
                desc_checked,
                "递减 should be checked when sort_ascending=false"
            );
            let _ = DestroyMenu(top);
        }
    }

    #[test]
    fn undo_delete_label_matches_localized_explorer_items() {
        assert!(is_undo_delete_label("撤消 删除(&U)\tCtrl+Z"));
        assert!(is_undo_delete_label("撤销删除(&U)"));
        assert!(is_undo_delete_label("撤回删除"));
        assert!(is_undo_delete_label("Undo &Delete\tCtrl+Z"));
        assert!(is_undo_delete_label("Undo deletion"));
        assert!(!is_undo_delete_label("删除(&D)"));
        assert!(!is_undo_delete_label("删除并清空"));
        assert_eq!(
            background_menu_action(BG_CMD_UNDO_DELETE, false),
            Some(ShellBackgroundAction::UndoDelete)
        );
        assert_eq!(
            background_menu_action(BG_CMD_UNDO_DELETE, true),
            Some(ShellBackgroundAction::UndoDelete)
        );
    }

    #[test]
    fn prepare_background_menu_rewrites_and_disables_stale_undo_delete() {
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, DestroyMenu, GetMenuItemID, GetMenuState,
            };
            let add_popup = |menu: HMENU, sub: HMENU, label: &str| {
                let wide = wide_menu_text(label);
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(wide.as_ptr()));
            };
            let top = CreatePopupMenu().unwrap();
            let raw_view = CreatePopupMenu().unwrap();
            append_labeled_item(raw_view, MF_STRING, 32019, "中等图标(&M)");
            let raw_sort = CreatePopupMenu().unwrap();
            append_labeled_item(raw_sort, MF_STRING, 32033, "名称(&N)");
            add_popup(top, raw_view, "查看(&V)");
            add_popup(top, raw_sort, "排序方式(&O)");
            append_labeled_item(top, MF_STRING, 2, "撤消 删除(&U)\tCtrl+Z");

            prepare_background_menu(
                top,
                false,
                ShellBackgroundMenuState {
                    view: Some(ShellViewStyle::Medium),
                    sort_key: ShellSortKey::Name,
                    sort_ascending: true,
                    auto_arrange: true,
                    align_to_grid: true,
                    can_undo_delete: false,
                    undo_label: None,
                },
            );
            let mut undo = None;
            for index in 0..GetMenuItemCount(Some(top)) {
                if is_undo_delete_label(&menu_label(top, index)) {
                    undo = Some((
                        GetMenuItemID(top, index),
                        GetMenuState(top, index as u32, MF_BYPOSITION),
                    ));
                }
            }
            let (id, state) = undo.expect("raw undo-delete item must be rewritten, not removed");
            assert_eq!(id, BG_CMD_UNDO_DELETE);
            assert_ne!(
                state & MF_GRAYED.0,
                0,
                "undo must be disabled when the host stack has no deletion"
            );
            let _ = DestroyMenu(top);

            // With an undoable deletion and no raw item from the private view,
            // append our own enabled command.
            let top = CreatePopupMenu().unwrap();
            let raw_view = CreatePopupMenu().unwrap();
            append_labeled_item(raw_view, MF_STRING, 32019, "中等图标(&M)");
            let raw_sort = CreatePopupMenu().unwrap();
            append_labeled_item(raw_sort, MF_STRING, 32033, "名称(&N)");
            add_popup(top, raw_view, "查看(&V)");
            add_popup(top, raw_sort, "排序方式(&O)");
            prepare_background_menu(
                top,
                false,
                ShellBackgroundMenuState {
                    view: Some(ShellViewStyle::Medium),
                    sort_key: ShellSortKey::Name,
                    sort_ascending: true,
                    auto_arrange: true,
                    align_to_grid: true,
                    can_undo_delete: true,
                    undo_label: Some("删除"),
                },
            );
            let mut undo = None;
            for index in 0..GetMenuItemCount(Some(top)) {
                if is_undo_delete_label(&menu_label(top, index)) {
                    undo = Some((
                        GetMenuItemID(top, index),
                        GetMenuState(top, index as u32, MF_BYPOSITION),
                    ));
                }
            }
            let (id, state) = undo.expect("undoable state should expose undo item");
            assert_eq!(id, BG_CMD_UNDO_DELETE);
            assert_eq!(
                state & 0x3,
                0,
                "undo must be enabled when the host has a deletion to restore"
            );
            let _ = DestroyMenu(top);
        }
    }

    #[test]
    fn item_menu_delete_label_and_rewrite() {
        assert!(is_delete_item_label("删除(&D)"));
        assert!(is_delete_item_label("刪除(&D)"));
        assert!(is_delete_item_label("De&lete"));
        assert!(is_delete_item_label("删除 3 个项目"));
        assert!(is_delete_item_label("Delete 2 items"));
        assert!(!is_delete_item_label("删除并清空回收站"));
        assert!(!is_delete_item_label("使用火绒安全粉碎文件"));
        assert!(!is_delete_item_label("复制(&C)"));
        assert!(is_properties_item_label("属性(&R)"));
        assert!(is_properties_item_label("屬性(&R)"));
        assert!(is_properties_item_label("Properties"));
        assert!(!is_properties_item_label("还原以前的版本(&V)"));
        assert!(!is_properties_item_label("自定义文件夹(&F)..."));
        assert!(is_open_with_item_label("打开方式(H)"));
        assert!(is_open_with_item_label("開啟方式(&H)"));
        assert!(is_open_with_item_label("Open &with"));
        assert!(!is_open_with_item_label("在记事本中编辑"));
        assert!(is_choose_another_app_label("选择其他应用"));
        assert!(is_choose_another_app_label("选择其他应用(&A)..."));
        assert!(is_choose_another_app_label("Choose another app"));

        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{
                CreatePopupMenu, DestroyMenu, GetMenuItemID, GetSubMenu,
            };
            let top = CreatePopupMenu().unwrap();
            append_labeled_item(top, MF_STRING, 110, "打开方式(H)");
            append_labeled_item(top, MF_STRING, 109, "打开(&O)");
            append_labeled_item(top, MF_STRING, 20, "属性(&R)");
            append_labeled_item(top, MF_STRING, 18, "删除(&D)");
            append_labeled_item(top, MF_STRING, 101, "使用火绒安全粉碎文件");
            append_labeled_item(top, MF_STRING, 120, "删除并清空回收站");
            assert!(rewrite_item_menu_commands(top, true));
            assert_eq!(GetMenuItemID(top, 0), ITEM_CMD_OPEN_WITH);
            assert_eq!(GetMenuItemID(top, 1), 109);
            assert_eq!(GetMenuItemID(top, 2), ITEM_CMD_PROPERTIES);
            assert_eq!(GetMenuItemID(top, 3), ITEM_CMD_DELETE);
            assert_eq!(GetMenuItemID(top, 4), 101);
            assert_eq!(GetMenuItemID(top, 5), 120);
            let _ = DestroyMenu(top);

            // Desktop callers do not intercept Delete/Properties, but Open
            // With is still rerouted so it never opens the broken native
            // OpenWith.exe chooser under WinShell.
            let top = CreatePopupMenu().unwrap();
            append_labeled_item(top, MF_STRING, 110, "打开方式(H)");
            append_labeled_item(top, MF_STRING, 20, "属性(&R)");
            append_labeled_item(top, MF_STRING, 18, "删除(&D)");
            assert!(rewrite_item_menu_commands(top, false));
            assert_eq!(GetMenuItemID(top, 0), ITEM_CMD_OPEN_WITH);
            assert_eq!(GetMenuItemID(top, 1), 20);
            assert_eq!(GetMenuItemID(top, 2), 18);
            let _ = DestroyMenu(top);

            // Legacy cascading Open With menu: reroute its "Choose another
            // app" leaf to WinShell's chooser as well.
            let top = CreatePopupMenu().unwrap();
            let sub = CreatePopupMenu().unwrap();
            append_labeled_item(sub, MF_STRING, 201, "记事本");
            append_labeled_item(sub, MF_STRING, 202, "选择其他应用(&A)...");
            let _ = windows::Win32::UI::WindowsAndMessaging::AppendMenuW(
                top,
                MF_POPUP,
                sub.0 as usize,
                PCWSTR(wide_menu_text("打开方式(H)").as_ptr()),
            );
            assert!(rewrite_item_menu_commands(top, true));
            let rewritten_sub = GetSubMenu(top, 0);
            assert_eq!(GetMenuItemID(rewritten_sub, 0), 201);
            assert_eq!(GetMenuItemID(rewritten_sub, 1), ITEM_CMD_OPEN_WITH);
            let _ = DestroyMenu(top);
        }
    }

    #[test]
    fn copy_and_measure_refuse_junctions_without_touching_targets() {
        let dir = temp_dir("copy-junction");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
        let tree = dir.join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join("inner.txt"), b"inner").unwrap();
        let link = tree.join("link");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .status();
        if status.is_ok_and(|s| s.success()) && link.exists() {
            let (bytes, files) = measure_paths(std::slice::from_ref(&tree));
            assert_eq!(bytes, 5, "junction target contents must not be counted");
            assert_eq!(files, 2);

            let dest = dir.join("dest");
            std::fs::create_dir_all(&dest).unwrap();
            assert_eq!(copy_entry(&tree, &dest), Err(ERR_NOT_SUPPORTED_REPARSE));
            assert!(
                !dest.join("tree").exists(),
                "failed new directory copy must not leave a partial tree"
            );
            let exact = dir.join("exact");
            assert_eq!(copy_entry_to(&tree, &exact), Err(ERR_NOT_SUPPORTED_REPARSE));
            assert!(!exact.exists());

            // Merging into an existing destination must refuse a junction there
            // too instead of writing through it into the link target.
            let src2 = dir.join("src2");
            std::fs::create_dir_all(src2.join("sub")).unwrap();
            std::fs::write(src2.join("sub").join("new.txt"), b"new").unwrap();
            let dest2 = dir.join("dest2");
            std::fs::create_dir_all(dest2.join("src2")).unwrap();
            let dest_link = dest2.join("src2").join("sub");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&dest_link)
                .arg(&outside)
                .status();
            assert!(status.is_ok_and(|s| s.success()) && dest_link.exists());
            let cancel = AtomicBool::new(false);
            assert_eq!(
                copy_entry_with_progress(&src2, &dest2, true, &cancel, &mut |_, _| {}),
                Err(ERR_NOT_SUPPORTED_REPARSE)
            );
            assert_eq!(
                std::fs::read(outside.join("secret.txt")).unwrap(),
                b"secret"
            );
            assert!(!outside.join("new.txt").exists());
        } else {
            eprintln!("junction fixture unavailable; skipping reparse assertions");
        }
        remove_path_tree(&dir).unwrap();
    }

    #[test]
    fn cancelled_copies_preserve_existing_files_and_clean_partial_outputs() {
        let dir = temp_dir("cancel-cleanup");
        let src = dir.join("src");
        let dest = dir.join("dest");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        let big = vec![9u8; 1024 * 1024];
        std::fs::write(src.join("big.bin"), &big).unwrap();
        std::fs::write(dest.join("big.bin"), b"old").unwrap();
        let cancel = AtomicBool::new(false);
        let result = copy_entry_with_progress(&src, &dest, true, &cancel, &mut |done, _| {
            if done > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(result, Err(ERR_CANCELLED));
        assert_eq!(
            std::fs::read(dest.join("big.bin")).unwrap(),
            b"old",
            "cancelling an overwrite must leave the pre-existing file intact"
        );
        for entry in std::fs::read_dir(&dest).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            assert!(
                !name.starts_with(".winshell-tmp-"),
                "temp file leaked: {name}"
            );
        }

        let fresh = dir.join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        let cancel2 = AtomicBool::new(false);
        let result = copy_entry_with_progress(
            &src.join("big.bin"),
            &fresh,
            false,
            &cancel2,
            &mut |done, _| {
                if done > 0 {
                    cancel2.store(true, Ordering::Relaxed);
                }
            },
        );
        assert_eq!(result, Err(ERR_CANCELLED));
        assert!(!fresh.join("big.bin").exists());
        for entry in std::fs::read_dir(&fresh).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            assert!(
                !name.starts_with(".winshell-tmp-"),
                "temp file leaked: {name}"
            );
        }
        remove_path_tree(&dir).unwrap();
    }

    #[test]
    fn copy_preserves_file_times_and_attributes() {
        let dir = temp_dir("copy-metadata");
        let src = dir.join("src");
        let dest = dir.join("dest");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        let file = src.join("old.txt");
        std::fs::write(&file, b"hello").unwrap();
        let stamp = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        let mut perms = std::fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&file, perms).unwrap();

        let out = copy_entry(&file, &dest).unwrap();
        let copied = std::fs::metadata(&out).unwrap();
        assert_eq!(copied.modified().unwrap(), stamp, "mtime must be preserved");
        assert!(
            copied.permissions().readonly(),
            "read-only attribute must be preserved"
        );

        // Overwriting a read-only destination with a read-only source still works.
        let cancel = AtomicBool::new(false);
        copy_entry_with_progress(&file, &dest, true, &cancel, &mut |_, _| {}).unwrap();
        let overwritten = std::fs::metadata(dest.join("old.txt")).unwrap();
        assert!(overwritten.permissions().readonly());
        assert_eq!(overwritten.modified().unwrap(), stamp);

        clear_readonly(&file);
        remove_path_tree(&dir).unwrap();
    }
}
