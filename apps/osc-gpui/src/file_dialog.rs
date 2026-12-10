//! Native file picking for the edit-mode preview slot — the port of
//! FlyingPan's `pick_wallpaper_file_native` (ui/backdrop.rs), which
//! wraps comdlg32's `GetOpenFileNameW` directly (no extra crate) and
//! is verified on real Windows. Two adaptations for the preview
//! picker (preview-upload.js `doFileDialog`): multi-select is enabled
//! (several picks become an image sequence) and the dialog opens in a
//! caller-provided initial directory.
//!
//! MUST be called on a background thread: the dialog runs its own
//! modal message loop, and calling it on the UI thread would block
//! GPUI rendering and risk re-entrancy (the same constraint FlyingPan
//! documents). Callers use `cx.background_executor().spawn(...)`.

use std::path::PathBuf;

/// Which filter the dialog shows (the original's `api.selectFile`
/// filter lists, per call site).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum PickFilter {
    /// Preview picker (preview-upload.js): image extensions.
    Images,
    /// INI path fields (ini-editor.js): PNG only.
    Png,
    /// File-operation picker (file-copy-editor.js): all files.
    AllFiles,
    /// Tint/layer source picker (tint-editor.js / layer-editor.js):
    /// png/jpg/jpeg only.
    PngJpg,
}

/// Show the Windows open-file dialog filtered to image files and
/// return the picked absolute paths (empty on cancel / non-Windows).
pub(crate) fn pick_image_files_native(initial_dir: Option<&str>) -> Vec<PathBuf> {
    pick_files_native(initial_dir, PickFilter::Images)
}

/// Show the Windows open-file dialog with the given filter and
/// return the picked absolute paths (empty on cancel / non-Windows).
pub(crate) fn pick_files_native(initial_dir: Option<&str>, filter: PickFilter) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        #[repr(C)]
        struct OpenFileNameW {
            l_struct_size: u32,
            hwnd_owner: isize,
            h_instance: isize,
            lpstr_filter: *const u16,
            lpstr_custom_filter: *mut u16,
            n_max_cust_filter: u32,
            n_filter_index: u32,
            lpstr_file: *mut u16,
            n_max_file: u32,
            lpstr_file_title: *mut u16,
            n_max_file_title: u32,
            lpstr_initial_dir: *const u16,
            lpstr_title: *const u16,
            flags: u32,
            n_file_offset: u16,
            n_file_extension: u16,
            lpstr_def_ext: *const u16,
            l_cust_data: isize,
            lpfn_hook: isize,
            lp_template_name: *const u16,
            pv_reserved: *mut std::ffi::c_void,
            dw_reserved: u32,
            flags_ex: u32,
        }

        #[link(name = "comdlg32")]
        unsafe extern "system" {
            fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
        }

        // The original's filters (api.selectFile call sites).
        let filter_str = match filter {
            PickFilter::Images => concat!(
                "Image\0*.png;*.jpg;*.jpeg;*.gif;*.webp;*.apng;*.bmp\0",
                "All files\0*.*\0\0"
            ),
            PickFilter::Png => concat!("PNG\0*.png\0", "All files\0*.*\0\0"),
            PickFilter::AllFiles => concat!("All files\0*.*\0\0"),
            PickFilter::PngJpg => concat!("Image\0*.png;*.jpg;*.jpeg\0", "All files\0*.*\0\0"),
        };
        let filter_wide: Vec<u16> = filter_str.encode_utf16().collect();
        let initial_wide: Vec<u16> = initial_dir
            .map(|d| {
                std::path::Path::new(d)
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect()
            })
            .unwrap_or_default();
        let mut file_buf: Vec<u16> = vec![0u16; 32_768];

        const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
        const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
        const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
        const OFN_ALLOWMULTISELECT: u32 = 0x0000_0200;
        const OFN_EXPLORER: u32 = 0x0008_0000;

        let mut ofn: OpenFileNameW = unsafe { std::mem::zeroed() };
        ofn.l_struct_size = std::mem::size_of::<OpenFileNameW>() as u32;
        ofn.lpstr_filter = filter_wide.as_ptr();
        ofn.n_filter_index = 1;
        ofn.lpstr_file = file_buf.as_mut_ptr();
        ofn.n_max_file = file_buf.len() as u32;
        if !initial_wide.is_empty() {
            ofn.lpstr_initial_dir = initial_wide.as_ptr();
        }
        ofn.flags = OFN_PATHMUSTEXIST
            | OFN_FILEMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_ALLOWMULTISELECT
            | OFN_EXPLORER;

        let ok = unsafe { GetOpenFileNameW(&mut ofn) };
        if ok == 0 {
            return Vec::new();
        }
        // Multi-select buffer layout (OFN_EXPLORER): NUL-separated
        // segments ending with an empty segment. One segment total =
        // a single full path; more = directory, then bare file names.
        let mut segments: Vec<String> = Vec::new();
        let mut start = 0;
        for i in 0..file_buf.len() {
            if file_buf[i] == 0 {
                if i == start {
                    break;
                }
                segments.push(
                    OsString::from_wide(&file_buf[start..i])
                        .to_string_lossy()
                        .into_owned(),
                );
                start = i + 1;
            }
        }
        match segments.len() {
            0 => Vec::new(),
            1 => vec![PathBuf::from(segments.pop().unwrap())],
            _ => {
                let dir = PathBuf::from(segments.remove(0));
                segments.iter().map(|name| dir.join(name)).collect()
            }
        }
    }

    #[cfg(not(windows))]
    {
        let _ = initial_dir;
        let _ = filter;
        Vec::new()
    }
}
