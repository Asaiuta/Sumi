//! Media Foundation 的可用性探测。
//!
//! `mfplat.dll` 与 `mfreadwrite.dll` 在 Windows N 版默认缺失，需要单独安装
//! Media Feature Pack，因此这两个 DLL 在导入表里是 delay-load：进程照常
//! 启动，缺失时只关闭动感封面，不进入任何 Media Foundation 导出。
//!
//! 这里只做加载探测，不调用 Media Foundation 本身的函数。

use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::core::{HSTRING, PCWSTR};

/// 动感封面解码必需的两个 DLL。
pub(super) const REQUIRED: [&str; 2] = ["mfplat.dll", "mfreadwrite.dll"];

/// 逐个尝试加载，全部成功才算可用；加载句柄立刻释放，只用于探测。
pub(super) fn all_loadable(names: &[&str]) -> bool {
    names.iter().all(|name| {
        let name = HSTRING::from(*name);
        unsafe {
            match LoadLibraryW(PCWSTR(name.as_ptr())) {
                Ok(module) => {
                    let _ = FreeLibrary(module);
                    true
                }
                Err(_) => false,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_present_system_dll_as_loadable() {
        assert!(all_loadable(&["kernel32.dll"]));
    }

    #[test]
    fn reports_absent_dll_as_unloadable() {
        assert!(!all_loadable(&["sumi-no-such-runtime-dependency.dll"]));
    }

    #[test]
    fn treats_a_partial_set_as_unavailable() {
        assert!(!all_loadable(&[
            "kernel32.dll",
            "sumi-no-such-runtime-dependency.dll"
        ]));
    }

    #[test]
    fn accepts_an_empty_set() {
        assert!(all_loadable(&[]));
    }
}
