use std::path::PathBuf;

#[cfg(windows)]
pub(super) fn pick_audio_files() -> Result<Option<Vec<PathBuf>>, String> {
    use std::{mem::size_of, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER,
        OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let pattern = sumi_app::application::cloud_upload::SUPPORTED_EXTENSIONS
        .iter()
        .map(|extension| format!("*.{extension}"))
        .collect::<Vec<_>>()
        .join(";");
    let filter: Vec<u16> = format!("Audio files ({pattern})\0{pattern}\0\0")
        .encode_utf16()
        .collect();
    let mut buffer = vec![0u16; 32_768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_ALLOWMULTISELECT
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 {
            Ok(None)
        } else {
            Err(format!("Could not open the audio file picker ({error:#x})"))
        };
    }

    let parts = buffer
        .split(|unit| *unit == 0)
        .take_while(|part| !part.is_empty())
        .map(std::ffi::OsString::from_wide)
        .collect::<Vec<_>>();
    if parts.is_empty() {
        return Ok(None);
    }
    let paths = if parts.len() == 1 {
        vec![PathBuf::from(&parts[0])]
    } else {
        let directory = PathBuf::from(&parts[0]);
        parts[1..].iter().map(|name| directory.join(name)).collect()
    };
    Ok(Some(paths))
}

#[cfg(not(windows))]
pub(super) fn pick_audio_files() -> Result<Option<Vec<PathBuf>>, String> {
    Err("Audio file selection is currently available on Windows only".into())
}
