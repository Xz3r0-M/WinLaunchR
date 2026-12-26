//! Single-level, ordered folders. The first application is a unique card key, never
//! a synthetic filesystem path. A folder itself is never passed to the launcher.
use crate::{library, reorder};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Item {
    App(PathBuf),
    Folder { name: String, members: Vec<PathBuf> },
}
impl Item {
    pub fn paths(&self) -> &[PathBuf] {
        match self {
            Self::App(path) => std::slice::from_ref(path),
            Self::Folder { members, .. } => members,
        }
    }
    pub fn key(&self) -> &Path {
        &self.paths()[0]
    }
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && !name.chars().any(char::is_control)
        && name.chars().count() <= 48
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Before,
    Group,
    After,
}
impl Zone {
    pub fn at(x: f32, groupable: bool) -> Self {
        if groupable && (0.30..0.70).contains(&x) {
            Self::Group
        } else if x < 0.5 {
            Self::Before
        } else {
            Self::After
        }
    }
}

pub enum Edit {
    Add(PathBuf),
    Import(Vec<PathBuf>),
    ImportAt(Vec<PathBuf>, usize),
    Transfer(crate::panel_layout::Transfer),
    Remove(usize),
    RemoveMember(usize, usize),
    Restore,
    Move(reorder::Drag, usize),
    Manual(bool),
    ClearMain,
    ClearDrawer(crate::drawer::Edge),
    Place(reorder::Drag, usize),
    Group(reorder::Drag, usize),
    Rename(usize, String),
    Extract(usize, usize),
    SortInside(usize, reorder::Drag, usize),
    Dissolve(usize),
    RenameDrawer(crate::drawer::Edge, usize, String),
    ExtractDrawer(crate::drawer::Edge, usize, usize),
    SortDrawerInside(crate::drawer::Edge, usize, reorder::Drag, usize),
    DissolveDrawer(crate::drawer::Edge, usize),
    RemoveDrawer(crate::drawer::Edge, usize),
}

fn stale() -> io::Error {
    io::Error::other("应用列表已经变化，请重试")
}
fn members_mut(items: &mut [Item], index: usize) -> io::Result<&mut Vec<PathBuf>> {
    match items.get_mut(index) {
        Some(Item::Folder { members, .. }) => Ok(members),
        _ => Err(stale()),
    }
}

/// Only called on a private snapshot. Return the top-level index to bring into view.
pub fn apply(items: &mut Vec<Item>, change: Edit) -> io::Result<Option<usize>> {
    let focus = match change {
        Edit::Add(_) | Edit::Import(_) => {
            let mut all: Vec<_> = items.iter().flat_map(Item::paths).cloned().collect();
            let first = all.len();
            match change {
                Edit::Add(p) => library::add(&mut all, p)?,
                Edit::Import(links) => library::import(&mut all, links)?,
                _ => unreachable!(),
            }
            items.extend(all.into_iter().skip(first).map(Item::App));
            Some(items.len() - 1)
        }
        Edit::Manual(_)
        | Edit::Place(..)
        | Edit::ImportAt(..)
        | Edit::Transfer(_)
        | Edit::RenameDrawer(..)
        | Edit::ExtractDrawer(..)
        | Edit::SortDrawerInside(..)
        | Edit::DissolveDrawer(..)
        | Edit::RemoveDrawer(..)
        | Edit::ClearMain
        | Edit::ClearDrawer(..) => {
            return Err(stale());
        }
        Edit::Remove(idx) => {
            if idx >= items.len() {
                return Err(stale());
            }
            items.remove(idx);
            None
        }
        Edit::Restore => return Err(stale()),
        Edit::RemoveMember(parent, index) => {
            let members = members_mut(items, parent)?;
            if index >= members.len() || members.len() < 2 {
                return Err(stale());
            }
            members.remove(index);
            if members.len() == 1 {
                items[parent] = Item::App(members.remove(0));
            }
            Some(parent)
        }
        Edit::Move(drag, gap) => {
            let target = reorder::destination(drag.index, gap, items.len()).ok_or_else(stale)?;
            if items.get(drag.index).map(Item::key) != Some(drag.path.as_path()) {
                return Err(stale());
            }
            let card = items.remove(drag.index);
            items.insert(target, card);
            Some(target)
        }
        Edit::Group(drag, to) => {
            let from = drag.index;
            if from == to
                || to >= items.len()
                || !matches!(items.get(from),Some(Item::App(p)) if *p==drag.path)
            {
                return Err(stale());
            }
            let target = to - usize::from(from < to);
            items.remove(from);
            match &mut items[target] {
                Item::App(p) => {
                    items[target] = Item::Folder {
                        name: "新建文件夹".into(),
                        members: vec![p.clone(), drag.path],
                    };
                }
                Item::Folder { members, .. } => members.push(drag.path),
            }
            Some(target)
        }
        Edit::Rename(index, input) => {
            let title = input.trim();
            if !valid_name(title) {
                return Err(io::Error::other(
                    "请输入 1–48 个字符的文件夹名称，不含控制字符",
                ));
            }
            let Some(Item::Folder { name, .. }) = items.get_mut(index) else {
                return Err(stale());
            };
            *name = title.to_owned();
            Some(index)
        }
        Edit::Extract(index, child) => {
            let members = members_mut(items, index)?;
            if child >= members.len() {
                return Err(stale());
            }
            let path = members.remove(child);
            if members.len() == 1 {
                items[index] = Item::App(members.remove(0));
            }
            items.insert(index + 1, Item::App(path));
            Some(index + 1)
        }
        Edit::SortInside(index, drag, gap) => {
            reorder::apply(members_mut(items, index)?, &drag, gap)?;
            Some(index)
        }
        Edit::Dissolve(index) => {
            let paths = std::mem::take(members_mut(items, index)?);
            items.splice(index..=index, paths.into_iter().map(Item::App));
            Some(index)
        }
    };
    Ok(focus)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path(n: usize) -> PathBuf {
        PathBuf::from(format!(r"C:\Apps\工具{n}.exe"))
    }
    fn drag(n: usize, index: usize) -> reorder::Drag {
        reorder::Drag {
            index,
            path: path(n),
            capacity: 6,
        }
    }
    fn list() -> Vec<Item> {
        (0..4).map(|n| Item::App(path(n))).collect()
    }
    #[test]
    fn group_rename_sort_extract_and_unwrap() -> io::Result<()> {
        let mut items = list();
        assert_eq!(apply(&mut items, Edit::Group(drag(0, 0), 2))?, Some(1));
        assert_eq!(items[1].paths(), [path(2), path(0)]);
        apply(&mut items, Edit::Group(drag(3, 2), 1))?;
        apply(&mut items, Edit::Rename(1, " 中文 工具箱 ".into()))?;
        apply(&mut items, Edit::SortInside(1, drag(2, 0), 3))?;
        assert_eq!(
            items[1],
            Item::Folder {
                name: "中文 工具箱".into(),
                members: vec![path(0), path(3), path(2)]
            }
        );
        apply(&mut items, Edit::Extract(1, 1))?;
        apply(&mut items, Edit::Extract(1, 1))?;
        assert_eq!(items, [1, 0, 2, 3].map(|i| Item::App(path(i))));
        Ok(())
    }
    #[test]
    fn reject_invalid_edits_without_losing_apps() {
        let mut items = list();
        apply(&mut items, Edit::Group(drag(1, 1), 0)).unwrap();
        let original = items.clone();
        for edit in [
            Edit::Remove(99),
            Edit::RemoveMember(0, 9),
            Edit::Extract(0, 5),
            Edit::Group(drag(0, 0), 1),
            Edit::Group(drag(2, 1), 1),
            Edit::Rename(0, "  ".into()),
            Edit::Rename(0, "x".repeat(49)),
        ] {
            assert!(apply(&mut items, edit).is_err());
            assert_eq!(items, original);
        }
        apply(&mut items, Edit::Move(drag(0, 0), 3)).unwrap();
        apply(&mut items, Edit::Dissolve(2)).unwrap();
        assert_eq!(items, [2, 3, 0, 1].map(|i| Item::App(path(i))));
    }
    #[test]
    fn remove_folder_or_member_only_changes_entries() {
        let mut items = list();
        apply(&mut items, Edit::Group(drag(1, 1), 0)).unwrap();
        let mut other = items.clone();
        apply(&mut other, Edit::Remove(0)).unwrap();
        assert_eq!(other, [Item::App(path(2)), Item::App(path(3))]);
        apply(&mut items, Edit::RemoveMember(0, 0)).unwrap();
        assert_eq!(items, [1, 2, 3].map(|i| Item::App(path(i))));
    }
    #[test]
    fn thirds_only_group_applications() {
        assert_eq!(Zone::at(0.2, true), Zone::Before);
        assert_eq!(Zone::at(0.5, true), Zone::Group);
        assert_eq!(Zone::at(0.8, true), Zone::After);
        assert_ne!(Zone::at(0.5, false), Zone::Group);
    }
}
