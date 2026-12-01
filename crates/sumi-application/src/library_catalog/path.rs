//! Physical path identity and catalog folder projection.
pub(crate) fn normalize_media_path_for_id(path: &str) -> &str {
    path.strip_prefix(r"\\?\UNC\")
        .map(strip_leading_separator)
        .or_else(|| path.strip_prefix("//?/UNC/").map(strip_leading_separator))
        .or_else(|| path.strip_prefix(r"\\?\"))
        .or_else(|| path.strip_prefix("//?/"))
        .or_else(|| path.strip_prefix(r"\\").map(strip_leading_separator))
        .or_else(|| path.strip_prefix("//").map(strip_leading_separator))
        .unwrap_or(path)
}

fn strip_leading_separator(value: &str) -> &str {
    value
        .strip_prefix('\\')
        .or_else(|| value.strip_prefix('/'))
        .unwrap_or(value)
}

pub(super) fn split_source_path_for_library(source_path: &str) -> (String, String, String) {
    let physical_path = source_path
        .split_once(crate::cue_sheet::VIRTUAL_SOURCE_MARKER)
        .map_or(source_path, |(physical, _)| physical);
    let normalized = normalize_media_path_for_id(physical_path)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    let Some(index) = normalized.rfind('/') else {
        return (String::new(), String::new(), normalized.trim().to_string());
    };
    let folder_path = normalized[..index].to_string();
    let file_name = normalized[index + 1..].to_string();
    let folder_label = folder_path
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(folder_path.as_str())
        .to_string();
    (folder_path, folder_label, file_name)
}

pub(super) fn stable_key_for_text(value: &str) -> String {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    let hash = value.as_bytes().iter().fold(FNV_OFFSET, |acc, byte| {
        (acc ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
    });
    format!("{:016x}", hash)
}

pub(super) fn normalized_folder_path(value: &str) -> String {
    normalize_media_path_for_id(value)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}
