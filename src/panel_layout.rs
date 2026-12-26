//! Ordered drawer entries and transfers on a private save snapshot.
use crate::{
    drawer::Edge,
    folders::{self, Edit, Item},
    placement::Layout,
    reorder,
};
use std::io;

pub type Drawers = [Vec<Item>; Edge::ALL.len()];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Main,
    Drawer(Edge),
}

#[derive(Clone)]
pub struct Source {
    pub panel: Panel,
    pub drag: reorder::Drag,
    pub groupable: bool,
}

pub struct Transfer {
    pub source: Source,
    pub target: Panel,
    // A list insertion gap, or an absolute cell for a manual main grid.
    pub slot: usize,
    pub group: bool,
}

pub fn apply_folder_edit(
    drawers: &mut Drawers,
    edge: Edge,
    index: usize,
    edit: Edit,
) -> io::Result<Option<usize>> {
    let list = &mut drawers[edge.index()];
    let item = list.get(index).cloned().ok_or_else(stale)?;
    if !matches!(item, Item::Folder { .. }) {
        return Err(stale());
    }
    let mut one = vec![item];
    let focus = folders::apply(&mut one, edit)?;
    list.splice(index..=index, one);
    Ok(focus.map(|_| index))
}

pub fn extract_folder_member(
    items: &mut Vec<Item>,
    layout: &mut Layout,
    drawers: &mut Drawers,
    edge: Edge,
    index: usize,
    child: usize,
) -> io::Result<Option<usize>> {
    let list = &mut drawers[edge.index()];
    let Some(Item::Folder { name, members }) = list.get_mut(index) else {
        return Err(stale());
    };
    if child >= members.len() {
        return Err(stale());
    }
    let path = members.remove(child);
    let replacement = if members.len() == 1 {
        Item::App(members.remove(0))
    } else {
        Item::Folder {
            name: name.clone(),
            members: std::mem::take(members),
        }
    };
    list[index] = replacement;
    let slot = items.len();
    let focus = layout.insert_at(items, vec![Item::App(path)], slot)?;
    Ok(Some(focus))
}

fn stale() -> io::Error {
    io::Error::other("移动位置已失效，应用入口未更改")
}

pub fn matches_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

pub fn apply(
    items: &mut Vec<Item>,
    layout: &mut Layout,
    drawers: &mut Drawers,
    transfer: Transfer,
) -> io::Result<Option<usize>> {
    let Transfer {
        source,
        target,
        slot,
        group,
    } = transfer;
    let Source {
        panel,
        drag,
        groupable,
    } = source;
    let reorder::Drag { index, path, .. } = drag;
    layout.check(items.len())?;
    let source_item = match panel {
        Panel::Main => items.get(index),
        Panel::Drawer(edge) => drawers[edge.index()].get(index),
    }
    .filter(|item| item.key() == path.as_path())
    .ok_or_else(stale)?
    .clone();
    if panel == target {
        let Panel::Drawer(edge) = target else {
            return Err(stale());
        };
        let list = &mut drawers[edge.index()];
        if group {
            if slot >= list.len()
                || index == slot
                || !groupable
                || !matches!(list.get(slot), Some(Item::App(_) | Item::Folder { .. }))
            {
                return Err(stale());
            }
            folders::apply(
                list,
                Edit::Group(
                    reorder::Drag {
                        index,
                        path,
                        capacity: drag.capacity,
                    },
                    slot,
                ),
            )?;
            return Ok(None);
        }
        if slot > list.len() {
            return Err(stale());
        }
        if let Some(to) = reorder::destination(index, slot, list.len()) {
            let item = list.remove(index);
            list.insert(to, item);
        }
        return Ok(None);
    }
    // Existing entries can predate the cross-panel uniqueness rule. Never merge them silently.
    // Exclude the source item while checking because it is removed after insertion.
    let conflicts = |candidate: &Item| {
        items
            .iter()
            .enumerate()
            .filter(|(i, _)| !(panel == Panel::Main && *i == index))
            .flat_map(|(_, item)| item.paths())
            .chain(drawers.iter().enumerate().flat_map(|(edge, list)| {
                list.iter()
                    .enumerate()
                    .filter(move |(i, _)| {
                        !(matches!(panel, Panel::Drawer(source) if source.index() == edge)
                            && *i == index)
                    })
                    .flat_map(|(_, item)| item.paths())
            }))
            .any(|path| candidate.paths().iter().any(|p| matches_path(p, path)))
    };
    if conflicts(&source_item) {
        return Err(stale());
    }
    if group {
        let Panel::Drawer(edge) = target else {
            return Err(stale());
        };
        let list = &mut drawers[edge.index()];
        let Some(target_item) = list.get_mut(slot) else {
            return Err(stale());
        };
        let Item::App(source_path) = source_item else {
            return Err(stale());
        };
        match target_item {
            Item::App(target_path) => {
                *target_item = Item::Folder {
                    name: "新建文件夹".into(),
                    members: vec![target_path.clone(), source_path],
                };
            }
            Item::Folder { members, .. } => members.push(source_path),
        }
        match panel {
            Panel::Main => {
                items.remove(index);
                if let Some(cells) = &mut layout.0 {
                    cells.remove(index);
                }
            }
            Panel::Drawer(edge) => {
                drawers[edge.index()].remove(index);
            }
        }
        return Ok(None);
    }
    let focus = match target {
        Panel::Main => Some(layout.insert_at(items, vec![source_item], slot)?),
        Panel::Drawer(edge) => {
            let list = &mut drawers[edge.index()];
            if slot > list.len() {
                return Err(stale());
            }
            list.insert(slot, source_item);
            None
        }
    };
    match panel {
        Panel::Main => {
            items.remove(index);
            if let Some(cells) = &mut layout.0 {
                cells.remove(index);
            }
        }
        Panel::Drawer(edge) => {
            drawers[edge.index()].remove(index);
        }
    }
    Ok(focus)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn path(n: usize) -> PathBuf {
        format!(r"C:\demo\{n}.exe").into()
    }
    fn transfer(panel: Panel, target: Panel, index: usize, n: usize, slot: usize) -> Transfer {
        Transfer {
            source: Source {
                panel,
                drag: reorder::Drag {
                    index,
                    path: path(n),
                    capacity: 1,
                },
                groupable: true,
            },
            target,
            slot,
            group: false,
        }
    }

    #[test]
    fn moves_between_all_panels_and_preserves_manual_cells() -> io::Result<()> {
        let [left, right, top] = [Edge::Left, Edge::Right, Edge::Top].map(Panel::Drawer);
        let mut drawers = Drawers::default();
        let mut items = vec![Item::App(path(1)), Item::App(path(2))];
        let mut layout = Layout(Some(vec![1, 9]));
        apply(
            &mut items,
            &mut layout,
            &mut drawers,
            transfer(Panel::Main, left, 0, 1, 0),
        )?;
        assert_eq!(items, [Item::App(path(2))]);
        assert_eq!(layout, Layout(Some(vec![9])));
        apply(
            &mut items,
            &mut layout,
            &mut drawers,
            transfer(left, right, 0, 1, 0),
        )?;
        apply(
            &mut items,
            &mut layout,
            &mut drawers,
            transfer(right, top, 0, 1, 0),
        )?;
        assert_eq!(
            apply(
                &mut items,
                &mut layout,
                &mut drawers,
                transfer(top, Panel::Main, 0, 1, 9)
            )?,
            Some(10)
        );
        assert_eq!(items, [Item::App(path(2)), Item::App(path(1))]);
        assert_eq!(layout, Layout(Some(vec![9, 10])));
        assert!(drawers.iter().all(Vec::is_empty));
        Ok(())
    }

    #[test]
    fn groups_apps_inside_a_drawer() -> io::Result<()> {
        let mut drawers = Drawers::default();
        drawers[Edge::Left.index()] = vec![Item::App(path(1)), Item::App(path(2))];
        let mut items = Vec::new();
        let mut layout = Layout::default();
        apply(
            &mut items,
            &mut layout,
            &mut drawers,
            Transfer {
                source: Source {
                    panel: Panel::Drawer(Edge::Left),
                    drag: reorder::Drag {
                        index: 0,
                        path: path(1),
                        capacity: 2,
                    },
                    groupable: true,
                },
                target: Panel::Drawer(Edge::Left),
                slot: 1,
                group: true,
            },
        )?;
        assert_eq!(
            drawers[Edge::Left.index()],
            [Item::Folder {
                name: "新建文件夹".into(),
                members: vec![path(2), path(1)],
            }]
        );
        Ok(())
    }

    #[test]
    fn transfers_folders_without_losing_members() -> io::Result<()> {
        let mut drawers = Drawers::default();
        drawers[Edge::Left.index()] = vec![Item::Folder {
            name: "工具".into(),
            members: vec![path(1), path(2)],
        }];
        let mut items = vec![Item::App(path(3))];
        let mut layout = Layout::default();
        apply(
            &mut items,
            &mut layout,
            &mut drawers,
            transfer(Panel::Drawer(Edge::Left), Panel::Main, 0, 1, 1),
        )?;
        assert_eq!(
            items[1],
            Item::Folder {
                name: "工具".into(),
                members: vec![path(1), path(2)],
            }
        );
        assert!(drawers[Edge::Left.index()].is_empty());
        Ok(())
    }

    #[test]
    fn extracts_a_drawer_member_to_the_main_grid() -> io::Result<()> {
        let mut drawers = Drawers::default();
        drawers[Edge::Left.index()] = vec![Item::Folder {
            name: "工具".into(),
            members: vec![path(1), path(2), path(3)],
        }];
        let mut items = vec![Item::App(path(4))];
        let mut layout = Layout::default();
        assert_eq!(
            extract_folder_member(&mut items, &mut layout, &mut drawers, Edge::Left, 0, 1,)?,
            Some(1)
        );
        assert_eq!(
            drawers[Edge::Left.index()][0],
            Item::Folder {
                name: "工具".into(),
                members: vec![path(1), path(3)],
            }
        );
        assert_eq!(items, [Item::App(path(4)), Item::App(path(2))]);
        Ok(())
    }

    #[test]
    fn validates_before_removing_and_reorders_within_drawer() -> io::Result<()> {
        let left = Panel::Drawer(Edge::Left);
        let mut drawers = Drawers::default();
        drawers[Edge::Left.index()] = vec![Item::App(path(1)), Item::App(path(2))];
        let mut layout = Layout::default();
        let mut items = vec![Item::Folder {
            name: "工具".into(),
            members: vec![path(3), path(4)],
        }];
        let original = drawers.clone();
        for invalid in [
            transfer(left, Panel::Main, 0, 2, 0),
            transfer(left, left, 0, 1, 3),
        ] {
            assert!(apply(&mut items, &mut layout, &mut drawers, invalid).is_err());
            assert_eq!(drawers, original);
        }
        apply(
            &mut items,
            &mut layout,
            &mut drawers,
            transfer(left, left, 0, 1, 2),
        )?;
        assert_eq!(
            drawers[Edge::Left.index()],
            [Item::App(path(2)), Item::App(path(1))]
        );
        assert!(matches!(items[0], Item::Folder { .. }));
        Ok(())
    }
}
