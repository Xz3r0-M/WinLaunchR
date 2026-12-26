//! Sparse main grid: positions are sorted cell numbers, parallel to the dense entries.
//! Empty cells never become fake applications. Only the save worker mutates the map.
use crate::{
    folders::{self, Edit, Item},
    reorder::Drag,
};
use std::io;

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Layout(pub Option<Vec<usize>>);
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "网格位置无效，未修改应用列表")
}
impl Layout {
    pub fn manual(&self) -> bool {
        self.0.is_some()
    }
    pub fn len(&self, count: usize) -> usize {
        self.0
            .as_ref()
            .and_then(|v| v.last())
            .map_or(count, |i| i + 1)
    }
    pub fn cell(&self, index: usize) -> usize {
        self.0.as_ref().map_or(index, |v| v[index])
    }
    pub fn at(&self, slot: usize, count: usize) -> Option<usize> {
        match &self.0 {
            Some(v) => v.binary_search(&slot).ok(),
            None => (slot < count).then_some(slot),
        }
    }
    pub fn check(&self, n: usize) -> io::Result<()> {
        if let Some(v) = &self.0
            && (v.len() != n
                || v.last().is_some_and(|i| *i >= 1_000_000)
                || !v.windows(2).all(|w| w[0] < w[1]))
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn free_cell(cells: &[usize], slot: usize) -> (usize, usize) {
        let mut cell = slot;
        let mut index = cells.partition_point(|&i| i < slot);
        while cells.get(index) == Some(&cell) {
            cell += 1;
            index += 1;
        }
        (cell, index)
    }

    /// The destination of a single incoming item, before committing the edit.
    pub fn insertion_cell(&self, slot: usize, count: usize) -> usize {
        self.0
            .as_ref()
            .map_or(slot.min(count), |cells| Self::free_cell(cells, slot).0)
    }

    // Called on the save worker after path validation and de-duplication.
    pub fn insert_at(
        &mut self,
        items: &mut Vec<Item>,
        batch: Vec<Item>,
        slot: usize,
    ) -> io::Result<usize> {
        if batch.is_empty() {
            return Err(invalid());
        }
        let Some(cells) = &mut self.0 else {
            let at = slot.min(items.len());
            items.splice(at..at, batch);
            return Ok(at);
        };
        let (mut cell, mut index) = Self::free_cell(cells, slot);
        let first = cell;
        for app in batch {
            while cells.get(index) == Some(&cell) {
                cell += 1;
                index += 1;
            }
            if cell >= 1_000_000 {
                return Err(invalid());
            }
            cells.insert(index, cell);
            items.insert(index, app);
            cell += 1;
            index += 1;
        }
        Ok(first)
    }
    // Returns the cell to reveal after an atomic save, not a dense item index.
    pub fn apply(&mut self, items: &mut Vec<Item>, edit: Edit) -> io::Result<Option<usize>> {
        self.check(items.len())?;
        if let Edit::ImportAt(links, slot) = edit {
            let start = items.len();
            folders::apply(items, Edit::Import(links))?;
            let batch = items.split_off(start);
            return self.insert_at(items, batch, slot).map(Some);
        }
        if let Edit::Manual(on) = edit {
            if on != self.manual() {
                self.0 = on.then(|| (0..items.len()).collect());
            }
            return Ok(None);
        }
        let Some(cells) = &mut self.0 else {
            return folders::apply(items, edit);
        };
        let n = items.len();
        match &edit {
            Edit::Place(Drag { index, path, .. }, to) => {
                if *to >= 1_000_000 || items.get(*index).map(Item::key) != Some(path.as_path()) {
                    return Err(invalid());
                }
                match cells.binary_search(to) {
                    Ok(other) => items.swap(*index, other),
                    Err(pos) => {
                        let pos = pos - usize::from(*index < pos);
                        cells.remove(*index);
                        cells.insert(pos, *to);
                        let item = items.remove(*index);
                        items.insert(pos, item);
                    }
                }
                return Ok(Some(*to));
            }
            Edit::Move(..) => return Err(invalid()),
            _ => {}
        }
        let removed = match &edit {
            Edit::Remove(i) => Some(*i),
            Edit::Group(drag, _) => Some(drag.index),
            _ => None,
        };
        let insert = match &edit {
            Edit::Dissolve(i) | Edit::Extract(i, _) => Some(i + 1),
            _ => None,
        };
        let focus = folders::apply(items, edit)?;
        if let Some(i) = removed {
            cells.remove(i);
        }
        if items.len() > n {
            let extra = items.len() - n;
            if let Some(start) = insert {
                // Use local holes first. Only displace neighbours until the next free cell.
                cells.splice(start..start, std::iter::repeat_n(0, extra));
                for i in start..cells.len() {
                    cells[i] = cells[i].max(cells[i - 1] + 1);
                }
            } else {
                let first = cells.last().map_or(0, |i| i + 1);
                cells.extend(first..first + extra);
            }
        }
        self.check(items.len())?;
        Ok(focus.map(|i| self.cell(i)))
    }
}

/// A small dead band at each zone boundary prevents short pointer reversals
/// from toggling grouping or sorting. State belongs to one stationary cell only.
#[derive(Default, Clone, Copy)]
pub struct Hover(Option<(usize, crate::folders::Zone)>);
impl Hover {
    pub fn zone(&mut self, slot: usize, x: f32, groupable: bool) -> crate::folders::Zone {
        use crate::folders::Zone::*;
        let candidate = crate::folders::Zone::at(x, groupable);
        let zone = match self.0.filter(|(last, _)| *last == slot).map(|(_, z)| z) {
            Some(Before) if x < (if groupable { 0.35 } else { 0.55 }) => Before,
            Some(After) if x >= (if groupable { 0.65 } else { 0.45 }) => After,
            Some(Group) if groupable && (0.25..0.75).contains(&x) => Group,
            _ => candidate,
        };
        self.0 = Some((slot, zone));
        zone
    }
}

/// Drawing order when an item enters a compact grid from another panel.
pub fn incoming_preview(cell: usize, to: usize, count: usize) -> Option<usize> {
    (cell != to && cell <= count).then(|| cell - usize::from(cell > to))
}

/// Return the original item to draw at a stationary cell during an insertion.
/// The empty cell is the final destination, not an extra item in the saved order.
pub fn preview(cell: usize, from: usize, to: usize) -> Option<usize> {
    if cell == to {
        None
    } else if (from..to).contains(&cell) {
        Some(cell + 1)
    } else if cell > to && cell <= from {
        Some(cell - 1)
    } else {
        Some(cell)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn item(i: usize) -> Item {
        Item::App(format!(r"C:\demo\{i}.exe").into())
    }
    fn drag(i: usize) -> Drag {
        Drag {
            index: i,
            path: item(i).key().into(),
            capacity: 12,
        }
    }
    #[test]
    fn stationary_zones_ignore_boundary_noise() {
        use crate::folders::Zone::*;
        let mut hover = Hover::default();
        for x in [0.12, 0.29, 0.31, 0.28, 0.34] {
            assert_eq!(hover.zone(2, x, true), Before);
        }
        for x in [0.4, 0.31, 0.28, 0.7, 0.73] {
            assert_eq!(hover.zone(2, x, true), Group);
        }
        assert_eq!(hover.zone(2, 0.8, true), After);
        assert_eq!(hover.zone(2, 0.68, true), After);
        assert_eq!(hover.zone(3, 0.68, true), Group);
        for x in [0.3, 0.49, 0.52, 0.54] {
            assert_eq!(hover.zone(4, x, false), Before);
        }
        assert_eq!(hover.zone(4, 0.6, false), After);
    }
    #[test]
    fn live_gap_matches_final_order() {
        for from in 0..6 {
            for to in 0..6 {
                let mut expected: Vec<_> = (0..6).map(Some).collect();
                expected.remove(from);
                expected.insert(to, None);
                assert_eq!(
                    (0..6).map(|i| preview(i, from, to)).collect::<Vec<_>>(),
                    expected
                );
            }
        }
    }
    #[test]
    fn incoming_preview_matches_the_committed_insertion() -> io::Result<()> {
        for count in 0..8 {
            for gap in 0..=count {
                let mut items = (0..count).map(item).collect();
                let mut layout = Layout::default();
                let to = layout.insertion_cell(gap, count);
                let drawn = (0..=count)
                    .map(|cell| incoming_preview(cell, to, count).map_or_else(|| item(count), item))
                    .collect::<Vec<_>>();
                assert_eq!(layout.insert_at(&mut items, vec![item(count)], gap)?, to);
                assert_eq!(drawn, items);
            }
        }
        let mut items = vec![item(0), item(1), item(2)];
        let mut manual = Layout(Some(vec![0, 3, 4]));
        assert_eq!(manual.insertion_cell(1, items.len()), 1);
        let to = manual.insertion_cell(3, items.len());
        assert_eq!(to, 5);
        assert_eq!(manual.insert_at(&mut items, vec![item(3)], 3)?, to);
        assert_eq!(manual.0, Some(vec![0, 3, 4, 5]));
        Ok(())
    }

    #[test]
    fn dropping_imports_respects_the_cell_and_existing_neighbours() -> io::Result<()> {
        let mut items = vec![item(0), item(1)];
        let mut layout = Layout(Some(vec![0, 23]));
        assert_eq!(
            layout.insert_at(&mut items, vec![item(2), item(3)], 22)?,
            22
        );
        assert_eq!(layout.0, Some(vec![0, 22, 23, 24]));
        assert_eq!(items[2], item(1));
        let mut auto = Layout::default();
        auto.insert_at(&mut items, vec![item(4)], 1)?;
        assert_eq!(items[1], item(4));
        Ok(())
    }
    #[test]
    fn sparse_move_and_compact() -> io::Result<()> {
        let mut v = (0..5).map(item).collect();
        let mut map = Layout::default();
        map.apply(&mut v, Edit::Manual(true))?;
        map.apply(&mut v, Edit::Place(drag(4), 11))?;
        assert_eq!(map.at(4, 5), None);
        assert_eq!(map.at(11, 5), Some(4));
        map.apply(&mut v, Edit::Place(drag(2), 7))?;
        assert_eq!(map.0.as_deref(), Some([0, 1, 3, 7, 11].as_slice()));
        map.apply(&mut v, Edit::Place(drag(0), 1))?;
        assert_eq!(v[1], item(0));
        map.apply(&mut v, Edit::Group(drag(3), 0)).unwrap_err();
        map.apply(&mut v, Edit::Group(drag(4), 0))?;
        assert_eq!(map.at(11, 4), None);
        map.apply(&mut v, Edit::Dissolve(0))?;
        assert_eq!(map.cell(4), 7);
        map.apply(&mut v, Edit::Manual(false))?;
        assert_eq!(map.cell(4), 4);
        Ok(())
    }
}
