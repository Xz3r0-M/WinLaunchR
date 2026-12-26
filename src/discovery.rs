//! Read-only discovery of classic Start Menu shortcuts.
use std::{
    collections::HashSet,
    ffi::OsString,
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use windows::{
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
        },
        UI::Shell::{
            FOLDERID_CommonPrograms, FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath,
        },
    },
    core::{GUID, Interface, PCWSTR},
};

const SHELL_LINK_CLSID: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const MAX_LINK_TEXT: usize = 32_768;
const MAX_SCAN_DEPTH: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Shortcut {
    /// The .lnk itself is the identity; distinct links can have distinct arguments.
    pub path: PathBuf,
    pub name: String,
    pub target: PathBuf,
    pub arguments: OsString,
    pub working_directory: Option<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub icon_index: i32,
    pub created: Option<std::time::SystemTime>,
}

pub fn source_paths() -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    for (label, id) in [
        ("当前用户开始菜单", &FOLDERID_Programs),
        ("所有用户开始菜单", &FOLDERID_CommonPrograms),
    ] {
        let Ok(raw) = (unsafe { SHGetKnownFolderPath(id, Default::default(), None) }) else {
            continue;
        };
        if raw.0.is_null() {
            continue;
        }
        // SAFETY: The shell returns a terminated string owned by the caller.
        let path = unsafe {
            let owned = PathBuf::from(OsString::from_wide(raw.as_wide()));
            CoTaskMemFree(Some(raw.0.cast()));
            owned
        };
        if path.is_absolute() && !roots.iter().any(|(_, root)| root == &path) {
            roots.push((label.to_owned(), path));
        }
    }
    roots
}

/// Enumerate only .lnk files below the supplied roots. Individual unreadable folders
/// and invalid shortcuts are skipped so one broken entry cannot hide the rest.
fn scan(roots: &[PathBuf]) -> io::Result<Vec<Shortcut>> {
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let mut pending: Vec<_> = roots.iter().cloned().map(|p| (p, 0)).collect();
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let mut readable = false;
    let mut text = vec![0u16; MAX_LINK_TEXT];
    while let Some((directory, depth)) = pending.pop() {
        if !directory.is_absolute() || !seen.insert(directory.clone()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        readable = true;
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() && depth < MAX_SCAN_DEPTH {
                pending.push((path, depth + 1));
            } else if meta.is_file()
                && is_shortcut(&path)
                && let Ok(mut item) = read_shortcut(&path, &mut text)
            {
                item.created = meta.created().ok();
                found.push(item);
            }
        }
    }
    if !readable {
        return Err(io::Error::other("无法读取开始菜单程序目录"));
    }
    found.sort_by_cached_key(|s| (s.name.to_lowercase(), s.path.clone()));
    Ok(found)
}

struct ComApartment;
impl ComApartment {
    fn initialize() -> io::Result<Self> {
        // S_OK and S_FALSE both require a matching CoUninitialize on this thread.
        // SAFETY: This worker thread has no other COM apartment initialization.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result.is_ok() {
            Ok(Self)
        } else if result == RPC_E_CHANGED_MODE {
            Err(io::Error::other("快捷方式扫描线程无法切换到 STA"))
        } else {
            Err(io::Error::other(format!(
                "初始化快捷方式解析失败：{result}"
            )))
        }
    }
}
impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: initialize succeeded on this same worker thread.
        unsafe { CoUninitialize() };
    }
}

fn read_shortcut(path: &Path, buf: &mut [u16]) -> io::Result<Shortcut> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the caller owns the STA on this thread. Use the Windows Shell Link
    // class, read only, never Resolve (no search, repair, execution or prompts).
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&SHELL_LINK_CLSID, None, CLSCTX_INPROC_SERVER) }
            .map_err(io::Error::other)?;
    let persist: IPersistFile = link.cast().map_err(io::Error::other)?;
    // SAFETY: the terminated path outlives Load; output slices are writable for their full size.
    unsafe { persist.Load(PCWSTR(wide.as_ptr()), STGM_READ) }.map_err(io::Error::other)?;
    let mut field =
        |get: &mut dyn FnMut(&mut [u16]) -> windows::core::Result<()>| -> io::Result<OsString> {
            buf[0] = 0;
            get(buf).map_err(io::Error::other)?;
            let end = buf
                .iter()
                .position(|&c| c == 0)
                .ok_or_else(|| io::Error::other("快捷方式字段过长"))?;
            Ok(OsString::from_wide(&buf[..end]))
        };
    // SAFETY: no WIN32_FIND_DATA required, and all calls finish before buf is reused.
    let target = PathBuf::from(field(&mut |out| unsafe {
        link.GetPath(out, std::ptr::null_mut(), 0)
    })?);
    // This stage supports classic local executable links only. Do not probe UNC targets.
    if !target.is_absolute()
        || !matches!(target.components().next(),Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(),std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
        || !target
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
        || !target.is_file()
    {
        return Err(io::Error::other("目标不可用"));
    }
    // SAFETY: same initialized apartment and live buffers; icon index is writable.
    let (arguments, directory, icon, icon_index) = unsafe {
        let args = field(&mut |out| link.GetArguments(out))?;
        let cwd = field(&mut |out| link.GetWorkingDirectory(out))?;
        let mut index = 0;
        let icon = field(&mut |out| link.GetIconLocation(out, &mut index)).unwrap_or_default();
        (args, cwd, icon, index)
    };
    Ok(Shortcut {
        created: None,
        path: path.to_owned(),
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        target,
        arguments,
        working_directory: (!directory.is_empty()).then(|| PathBuf::from(directory)),
        icon_path: (!icon.is_empty()).then(|| PathBuf::from(icon)),
        icon_index,
    })
}

/// Re-read the current link on a worker before handing it to the shell.
pub fn with_link<T>(path: &Path, f: impl FnOnce(&Shortcut) -> io::Result<T>) -> io::Result<T> {
    let _apartment = ComApartment::initialize()?;
    let link = read_shortcut(path, &mut vec![0; MAX_LINK_TEXT])?;
    f(&link)
}

pub fn scan_start_menu_from(roots: Vec<PathBuf>) -> io::Result<Vec<Shortcut>> {
    let _apartment = ComApartment::initialize()?;
    scan(&roots)
}

#[cfg_attr(not(test), expect(dead_code))]
pub fn scan_start_menu() -> io::Result<Vec<Shortcut>> {
    scan_start_menu_from(source_paths().into_iter().map(|(_, path)| path).collect())
}

pub fn is_shortcut(path: &Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_absolute_lnk_paths_are_shortcuts() {
        assert!(is_shortcut(Path::new(r"C:\Users\me\Start Menu\App.lnk")));
        assert!(!is_shortcut(Path::new("App.lnk")));
        assert!(!is_shortcut(Path::new(r"C:\Apps\app.exe")));
    }

    #[test]
    fn real_shell_links_preserve_variants_and_skip_broken_targets() -> io::Result<()> {
        let _apartment = ComApartment::initialize()?;
        let root = std::env::temp_dir().join(format!(
            "winlaunchr-links-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root)?;
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _scratch = Scratch(root.clone());
        let nested = root.join("测试 tools");
        std::fs::create_dir(&nested)?;
        let exe = std::env::current_exe()?;
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
        let cwd = wide(&nested);
        for (name, args, target) in [
            ("Z.LNK", "--profile two", exe.clone()),
            ("A.lnk", "--profile \"用户 一\"", exe.clone()),
            ("bad.lnk", "", root.join("missing.exe")),
        ] {
            let path = wide(&nested.join(name));
            let binary = wide(&target);
            let params: Vec<_> = args.encode_utf16().chain([0]).collect();
            // SAFETY: STA is active; all input buffers are live, NUL terminated and
            // the only writes are new shortcut files under the test-owned directory.
            unsafe {
                let link: IShellLinkW =
                    CoCreateInstance(&SHELL_LINK_CLSID, None, CLSCTX_INPROC_SERVER).unwrap();
                link.SetPath(PCWSTR(binary.as_ptr())).unwrap();
                link.SetArguments(PCWSTR(params.as_ptr())).unwrap();
                link.SetWorkingDirectory(PCWSTR(cwd.as_ptr())).unwrap();
                link.SetIconLocation(PCWSTR(binary.as_ptr()), 3).unwrap();
                link.cast::<IPersistFile>()
                    .unwrap()
                    .Save(PCWSTR(path.as_ptr()), true)
                    .unwrap();
            }
        }
        std::fs::write(root.join("invalid.lnk"), b"invalid")?;
        std::fs::write(root.join("ignore.url"), b"ignored")?;
        let items = scan(&[root.clone(), nested.clone(), root.join("not-present")])?;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "A");
        assert_eq!(items[0].arguments, "--profile \"用户 一\"");
        assert_eq!(items[1].arguments, "--profile two");
        assert_eq!(items[0].working_directory.as_ref(), Some(&nested));
        assert_eq!(items[0].target, exe);
        assert_eq!(items[0].icon_path.as_ref(), Some(&exe));
        assert_eq!(items[0].icon_index, 3);
        assert!(scan(&[root.join("inaccessible")]).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "explicit read-only check of the actual Windows Start Menu"]
    fn local_menu_inspection() {
        let t = std::time::Instant::now();
        let items = scan_start_menu().unwrap();
        println!(
            "Start Menu: {} valid links in {:?}",
            items.len(),
            t.elapsed()
        );
        assert!(
            items
                .iter()
                .all(|s| is_shortcut(&s.path) && s.target.is_absolute())
        );
    }
}
