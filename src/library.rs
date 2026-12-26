//! Local, versioned list. Paths are UTF-16 code units so even non-Unicode Windows names round-trip.
use crate::{
    folders::{Item, valid_name},
    panel_layout::Drawers,
    placement::Layout,
};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
    core::PCWSTR,
};

const MAGIC: &[u8] = b"WLR1";
const MAX_BYTES: u64 = 4 * 1024 * 1024;

fn data_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("找不到本地应用数据目录"))?;
    Ok(base.join("WinLaunchR"))
}

pub fn location() -> io::Result<PathBuf> {
    Ok(data_dir()?.join("apps.v1"))
}

pub fn hotkey_location() -> io::Result<PathBuf> {
    Ok(data_dir()?.join("hotkey.v1"))
}

pub fn load_hotkey(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text.trim_start_matches('\u{feff}').trim().to_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn save_hotkey(path: &Path, text: &str) -> io::Result<()> {
    let parent = path.parent().ok_or_else(invalid)?;
    fs::create_dir_all(parent)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| -> io::Result<()> {
        let mut file = File::options().write(true).create_new(true).open(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let from = wide(&tmp);
        let to = wide(path);
        // SAFETY: Both buffers are terminated and remain alive until the same-directory move returns.
        unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(io::Error::other)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub fn supported(path: &Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

fn storable(path: &Path) -> bool {
    supported(path) || crate::discovery::is_shortcut(path)
}

// Append once, in discovery order. An error aborts the entire save transaction.
pub fn import(items: &mut Vec<PathBuf>, links: Vec<PathBuf>) -> io::Result<()> {
    let mut batch = Vec::new();
    for path in links {
        if !crate::discovery::is_shortcut(&path) || !path.is_file() {
            return Err(io::Error::other("快捷方式已失效，请刷新应用库"));
        }
        if !items
            .iter()
            .chain(&batch)
            .any(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
        {
            batch.push(path);
        }
    }
    if batch.is_empty() {
        return Err(io::Error::other("所选应用已添加"));
    }
    items.extend(batch);
    Ok(())
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "应用列表格式有误，未覆盖原文件")
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Workspace {
    pub items: Vec<Item>,
    pub layout: Layout,
    pub drawers: Drawers,
}

#[cfg(test)]
pub fn load_items(path: &Path) -> io::Result<Option<Vec<Item>>> {
    Ok(load_workspace(path)?.map(|state| state.items))
}
pub fn load_workspace(path: &Path) -> io::Result<Option<Workspace>> {
    use std::io::Read;
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    unpack_workspace(&bytes).map(Some)
}

// WLR1: path records. WLR2: tagged app (0 + path) or folder (1 + name + u32 count
// + path records). Both use length-prefixed UTF-16 and a bounded, atomic write.
const GROUPED: &[u8] = b"WLR2";
fn take<'a>(rest: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
    let (value, next) = rest.split_at_checked(n).ok_or_else(invalid)?;
    *rest = next;
    Ok(value)
}
fn read_text(rest: &mut &[u8]) -> io::Result<OsString> {
    let len = take(rest, 2)?;
    let units = u16::from_le_bytes([len[0], len[1]]) as usize;
    let wide: Vec<_> = take(rest, units * 2)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes(*p))
        .collect();
    if wide.is_empty() || wide.contains(&0) {
        return Err(invalid());
    }
    Ok(OsString::from_wide(&wide))
}
fn read_app(rest: &mut &[u8]) -> io::Result<PathBuf> {
    let path = PathBuf::from(read_text(rest)?);
    if !storable(&path) {
        return Err(invalid());
    }
    Ok(path)
}
fn decode(bytes: &[u8]) -> io::Result<Vec<Item>> {
    let grouped = bytes.starts_with(GROUPED);
    let mut rest = bytes
        .strip_prefix(if grouped { GROUPED } else { MAGIC })
        .ok_or_else(invalid)?;
    let mut list = Vec::new();
    while !rest.is_empty() {
        let tag = if grouped { take(&mut rest, 1)?[0] } else { 0 };
        match tag {
            0 => list.push(Item::App(read_app(&mut rest)?)),
            1 => {
                let name = read_text(&mut rest)?.into_string().map_err(|_| invalid())?;
                let count =
                    u32::from_le_bytes(take(&mut rest, 4)?.try_into().map_err(|_| invalid())?)
                        as usize;
                if !valid_name(&name) || count < 2 || count > rest.len() / 4 {
                    return Err(invalid());
                }
                let mut members = Vec::new();
                for _ in 0..count {
                    members.push(read_app(&mut rest)?);
                }
                list.push(Item::Folder { name, members });
            }
            _ => return Err(invalid()),
        }
    }
    Ok(list)
}
fn put(data: &mut Vec<u8>, text: &std::ffi::OsStr) -> io::Result<()> {
    let units: Vec<_> = text.encode_wide().collect();
    if units.is_empty() || units.contains(&0) {
        return Err(invalid());
    }
    let size = u16::try_from(units.len()).map_err(|_| invalid())?;
    data.extend(size.to_le_bytes());
    for unit in units {
        data.extend(unit.to_le_bytes());
    }
    if data.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("应用列表过大"));
    }
    Ok(())
}
fn encode(items: &[Item]) -> io::Result<Vec<u8>> {
    let grouped = items.iter().any(|item| matches!(item, Item::Folder { .. }));
    let mut data = if grouped { GROUPED } else { MAGIC }.to_vec();
    for item in items {
        match item {
            Item::App(_) => {
                if grouped {
                    data.push(0)
                }
            }
            Item::Folder { name, members } => {
                if !valid_name(name) || members.len() < 2 {
                    return Err(invalid());
                }
                data.push(1);
                put(&mut data, name.as_ref())?;
                data.extend(
                    u32::try_from(members.len())
                        .map_err(|_| invalid())?
                        .to_le_bytes(),
                );
            }
        }
        for p in item.paths() {
            if !storable(p) {
                return Err(invalid());
            }
            put(&mut data, p.as_os_str())?;
        }
    }
    Ok(data)
}

#[cfg(test)]
pub fn load(path: &Path) -> io::Result<Option<Vec<PathBuf>>> {
    Ok(load_items(path)?.map(|v| v.iter().flat_map(Item::paths).cloned().collect()))
}
#[cfg(test)]
fn save(path: &Path, paths: &[PathBuf]) -> io::Result<()> {
    save_items(
        path,
        &paths.iter().cloned().map(Item::App).collect::<Vec<_>>(),
    )
}

// WLR3 wraps an intact WLR1/2 stream with strictly increasing manual cell indices.
fn unpack(bytes: &[u8]) -> io::Result<(Vec<Item>, Layout)> {
    let Some(mut rest) = bytes.strip_prefix(b"WLR3") else {
        return Ok((decode(bytes)?, Layout::default()));
    };
    let n = u32::from_le_bytes(take(&mut rest, 4)?.try_into().map_err(|_| invalid())?) as usize;
    if n > rest.len() / 4 {
        return Err(invalid());
    }
    let positions = take(&mut rest, n * 4)?
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u32::from_le_bytes(*p) as usize)
        .collect();
    let items = decode(rest)?;
    let layout = Layout(Some(positions));
    layout.check(items.len())?;
    Ok((items, layout))
}
fn pack(items: &[Item], layout: &Layout) -> io::Result<Vec<u8>> {
    layout.check(items.len())?;
    let body = encode(items)?;
    let Some(pos) = &layout.0 else {
        return Ok(body);
    };
    if body.len() + 8 + pos.len() * 4 > MAX_BYTES as usize {
        return Err(invalid());
    }
    let mut data = b"WLR3".to_vec();
    data.extend((pos.len() as u32).to_le_bytes());
    for i in pos {
        data.extend((*i as u32).to_le_bytes());
    }
    data.extend(body);
    Ok(data)
}
fn read_chunk<'a>(rest: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let len = u32::from_le_bytes(take(rest, 4)?.try_into().map_err(|_| invalid())?) as usize;
    take(rest, len)
}

// WLR4 stores the main layout and each drawer in one atomic snapshot. The
// fixed drawer order is left, right, top; the main chunk uses the prior codec.
fn unpack_workspace(bytes: &[u8]) -> io::Result<Workspace> {
    let Some(mut rest) = bytes.strip_prefix(b"WLR4") else {
        let (items, layout) = unpack(bytes)?;
        return Ok(Workspace {
            items,
            layout,
            drawers: Drawers::default(),
        });
    };
    let (items, layout) = unpack(read_chunk(&mut rest)?)?;
    let mut drawers = Drawers::default();
    for list in &mut drawers {
        *list = decode(read_chunk(&mut rest)?)?;
    }
    if !rest.is_empty() {
        return Err(invalid());
    }
    check_drawer_paths(&items, &drawers)?;
    Ok(Workspace {
        items,
        layout,
        drawers,
    })
}

fn check_drawer_paths(items: &[Item], drawers: &Drawers) -> io::Result<()> {
    if drawers.iter().all(Vec::is_empty) {
        return Ok(());
    }
    // As elsewhere in the launcher, compare Windows paths case-insensitively
    // for ASCII without losing non-Unicode path units.
    let mut seen: std::collections::HashSet<_> = items
        .iter()
        .flat_map(Item::paths)
        .map(|p| p.as_os_str().to_ascii_lowercase())
        .collect();
    for path in drawers.iter().flatten().flat_map(Item::paths) {
        if !storable(path) || !seen.insert(path.as_os_str().to_ascii_lowercase()) {
            return Err(invalid());
        }
    }
    Ok(())
}

fn pack_workspace(items: &[Item], layout: &Layout, drawers: &Drawers) -> io::Result<Vec<u8>> {
    let main = pack(items, layout)?;
    if drawers.iter().all(Vec::is_empty) {
        return Ok(main);
    }
    check_drawer_paths(items, drawers)?;
    let mut result = b"WLR4".to_vec();
    let mut append = |bytes: &[u8]| -> io::Result<()> {
        if result.len() + 4 + bytes.len() > MAX_BYTES as usize {
            return Err(invalid());
        }
        result.extend((bytes.len() as u32).to_le_bytes());
        result.extend(bytes);
        Ok(())
    };
    append(&main)?;
    for list in drawers {
        append(&encode(list)?)?;
    }
    Ok(result)
}

#[cfg(test)]
pub fn save_items(path: &Path, items: &[Item]) -> io::Result<()> {
    save_workspace(path, items, &Layout::default(), &Drawers::default())
}
pub fn save_workspace(
    path: &Path,
    items: &[Item],
    layout: &Layout,
    drawers: &Drawers,
) -> io::Result<()> {
    let data = pack_workspace(items, layout, drawers)?;
    fs::create_dir_all(path.parent().ok_or_else(invalid)?)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = File::options().write(true).create_new(true).open(&tmp)?;
    let result = (|| -> io::Result<()> {
        let written = file.write_all(&data).and_then(|_| file.sync_all());
        drop(file);
        written?;
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let from = wide(&tmp);
        let to = wide(path);
        // SAFETY: Both buffers are terminated and remain alive until the same-directory move returns.
        unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(io::Error::other)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub fn add(items: &mut Vec<PathBuf>, path: PathBuf) -> io::Result<()> {
    if !supported(&path) || !path.is_file() {
        return Err(io::Error::other("请选择存在的 .exe 文件"));
    }
    if items
        .iter()
        .any(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
    {
        return Err(io::Error::other("该应用已在列表中"));
    }
    items.push(path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_codec_preserves_holes_and_rejects_duplicates() {
        let list = vec![Item::App(r"C:\a.exe".into()), Item::App(r"C:\b.lnk".into())];
        let layout = Layout(Some(vec![1, 15]));
        let mut data = pack(&list, &layout).unwrap();
        assert_eq!(unpack(&data).unwrap(), (list, layout));
        data[12] = 1;
        assert!(unpack(&data).is_err());
        assert!(unpack(b"WLR3\xff\xff\xff\xff").is_err());
    }
    #[test]
    fn workspace_codec_preserves_legacy_grid_and_drawer_order() -> io::Result<()> {
        let items = vec![Item::Folder {
            name: "工具".into(),
            members: vec![r"C:\a.exe".into(), r"C:\b.lnk".into()],
        }];
        let layout = Layout(Some(vec![7]));
        let old = pack(&items, &layout)?;
        let legacy = unpack_workspace(&old)?;
        assert_eq!(legacy.items, items);
        assert_eq!(legacy.layout, layout);
        assert_eq!(legacy.drawers, Drawers::default());
        assert_eq!(pack_workspace(&items, &layout, &legacy.drawers)?, old);

        let mut drawers = [
            vec![
                Item::App(r"C:\二.exe".into()),
                Item::App(r"C:\一.exe".into()),
            ],
            vec![Item::Folder {
                name: "右侧工具".into(),
                members: vec![r"C:\right.lnk".into(), r"C:\right2.exe".into()],
            }],
            vec![Item::App(r"C:\top.exe".into())],
        ];
        let bytes = pack_workspace(&items, &layout, &drawers)?;
        assert!(bytes.starts_with(b"WLR4"));
        assert_eq!(
            unpack_workspace(&bytes)?,
            Workspace {
                items: items.clone(),
                layout: layout.clone(),
                drawers: drawers.clone()
            }
        );
        for cut in 4..bytes.len() {
            assert!(unpack_workspace(&bytes[..cut]).is_err());
        }
        drawers[1].push(Item::App(r"C:\A.EXE".into()));
        assert!(pack_workspace(&items, &layout, &drawers).is_err());
        Ok(())
    }

    #[test]
    fn folder_codec_rejects_malformed_records_and_keeps_flat_compatibility() {
        let exe = PathBuf::from(r"C:\工具\editor.exe");
        let link = PathBuf::from(r"C:\开始菜单\代码.lnk");
        let flat = [Item::App(exe.clone())];
        let bytes = encode(&flat).unwrap();
        assert!(bytes.starts_with(MAGIC));
        assert_eq!(decode(&bytes).unwrap(), flat);
        let folder = Item::Folder {
            name: "开发工具".into(),
            members: vec![link, exe],
        };
        let bytes = encode(std::slice::from_ref(&folder)).unwrap();
        assert!(bytes.starts_with(GROUPED));
        assert_eq!(decode(&bytes).unwrap(), [folder]);
        for cut in 5..bytes.len() {
            assert!(decode(&bytes[..cut]).is_err());
        }
        assert!(decode(b"WLR2\x01\x01\0a\0\xff\xff\xff\xff").is_err());
        assert!(decode(b"WLR2\x03").is_err());
    }
    #[test]
    fn isolated_library_round_trip() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "wlr-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let store = dir.join("apps.v1");
        let exe = dir.join("中文 应用.EXE");
        fs::write(&exe, b"fixture")?;
        assert!(load(&store)?.is_none());
        let mut list = Vec::new();
        add(&mut list, exe.clone())?;
        assert!(add(&mut list, exe.clone()).is_err());
        assert!(add(&mut list, dir.join("missing.exe")).is_err());
        save(&store, &list)?;
        assert_eq!(load(&store)?, Some(list));
        assert!(save(&store, &[PathBuf::from("oops.txt")]).is_err());
        assert_eq!(load(&store)?, Some(vec![exe.clone()]));
        let link = dir.join("示例.lnk");
        fs::write(&link, b"fixture")?;
        let mut mixed = vec![exe.clone()];
        assert!(import(&mut mixed, vec![link.clone(), dir.join("missing.lnk")]).is_err());
        assert_eq!(mixed.len(), 1);
        import(&mut mixed, vec![link.clone(), link.clone()])?;
        assert_eq!(mixed.len(), 2);
        assert!(import(&mut mixed, vec![link.clone()]).is_err());
        save(&store, &mixed)?;
        assert_eq!(load(&store)?, Some(mixed));
        fs::remove_file(link)?;
        save(&store, &[])?;
        assert_eq!(load(&store)?, Some(vec![]));
        assert_eq!(fs::read(&exe)?, b"fixture");
        fs::write(&store, b"WLR1\x08\x00a")?;
        assert!(load(&store).is_err());
        fs::remove_file(store)?;
        fs::remove_file(exe)?;
        fs::remove_dir(dir)
    }
    #[test]
    fn only_absolute_executables() {
        assert!(!supported(Path::new("tool.exe")));
        assert!(!supported(Path::new(r"C:\foo.lnk")));
        assert!(supported(Path::new(r"C:\foo.EXE")));
    }
}
