//! Side drawers share the same launchable entries and overlay behavior.
use crate::{
    Entry, Grid, TILE_GAP, TileMode, app_tile,
    drawer::{self, Edge},
    drop_placeholder,
    icons::Icons,
    panel_layout::{Panel as Location, Source, Transfer},
    reorder::Drag,
};
use cpui::{Place, Rect, Ui};
use std::path::PathBuf;

const PAD: f32 = 12.;
const EDGE_PEEK: f32 = 10.;

fn bounds(side: Edge, width: f32, height: f32) -> Rect {
    let width = width.max(0.);
    let height = height.max(0.);
    let (x, w, h) = match side {
        Edge::Top => (
            0.,
            width,
            (height * 0.32).clamp(196., 360.).min(height * 0.5),
        ),
        Edge::Left | Edge::Right => {
            let w = (width * 0.32).clamp(260., 420.).min(width * 0.5);
            (if side == Edge::Left { 0. } else { width - w }, w, height)
        }
    };
    Rect { x, y: 0., w, h }
}

fn inward(side: Edge) -> (f32, f32) {
    match side {
        Edge::Left => (1., 0.),
        Edge::Right => (-1., 0.),
        Edge::Top => (0., 1.),
    }
}

fn slide(side: Edge, rect: Rect, travel: f32) -> (f32, f32) {
    let (x, y) = inward(side);
    let depth = if side == Edge::Top { rect.h } else { rect.w };
    let distance = (depth - EDGE_PEEK.min(depth)) * (1. - travel);
    (-x * distance, -y * distance)
}

// Map the temporary display order without mutating (or cloning) the saved list.
#[derive(Clone, Copy)]
struct Preview {
    source: Option<usize>,
    gap: usize,
    group: Option<usize>,
}

impl Preview {
    fn placeholder(self) -> usize {
        self.gap - usize::from(self.source.is_some_and(|index| index < self.gap))
    }

    fn entry(self, slot: usize) -> Option<usize> {
        if let Some(target) = self.group {
            let Some(from) = self.source else {
                return Some(slot);
            };
            let target_slot = target - usize::from(from < target);
            if slot == target_slot {
                return Some(target);
            }
            return Some(if slot < from { slot } else { slot + 1 });
        }
        let at = self.placeholder();
        match self.source {
            Some(from) => crate::placement::preview(slot, from, at),
            None if slot == at => None,
            None => Some(slot - usize::from(slot > at)),
        }
    }
}

pub enum Pick {
    App(PathBuf),
    Folder {
        edge: Edge,
        index: usize,
        entry: crate::Entry,
    },
}

pub enum DragFrame<'a> {
    Hover(&'a Source),
    Release(Source),
}

impl DragFrame<'_> {
    fn source(&self) -> &Source {
        match self {
            Self::Hover(source) => source,
            Self::Release(source) => source,
        }
    }
}

pub struct Panels([Panel; Edge::ALL.len()]);

impl Default for Panels {
    fn default() -> Self {
        Self(Edge::ALL.map(|side| Panel {
            side,
            motion: drawer::Drawer::default(),
            open: false,
            travel: 0.,
            preview_gap: None,
            preview_group: None,
            hover: crate::placement::Hover::default(),
        }))
    }
}

impl Panels {
    pub fn open(&self) -> bool {
        self.0.iter().any(|panel| panel.open)
    }

    pub fn close(&mut self) {
        for panel in &mut self.0 {
            panel.close();
        }
    }

    #[cfg(test)]
    pub fn show_from_button(&mut self, side: Edge) {
        self.close();
        for panel in &mut self.0 {
            if panel.side == side {
                panel.motion.reset();
                panel.open = true;
            }
        }
    }

    pub fn covers(&self, size: (f32, f32), pointer: Option<(f32, f32)>) -> bool {
        pointer.is_some_and(|(x, y)| {
            self.0.iter().any(|panel| {
                let mut rect = bounds(panel.side, size.0, size.1);
                if !panel.open {
                    let (x, y) = slide(panel.side, rect, panel.travel);
                    rect.x += x;
                    rect.y += y;
                }
                rect.contains(x, y)
            })
        })
    }

    pub fn update(
        &mut self,
        ui: &mut Ui<'_>,
        allowed: bool,
        pointer: Option<(f32, f32)>,
        carrying: bool,
    ) {
        // Keep the drop target stable until this release has been resolved.
        if carrying && ui.input().released {
            return;
        }
        let (w, h) = ui.window_size();
        let hovered_edge =
            pointer.and_then(|(x, y)| Edge::ALL.into_iter().find(|edge| edge.contains(w, h, x, y)));
        for panel in &mut self.0 {
            let inside = pointer.is_some_and(|(x, y)| bounds(panel.side, w, h).contains(x, y));
            // A toolbar-opened drawer otherwise waits for its first pointer visit.
            let switching = allowed && hovered_edge.is_some_and(|edge| edge != panel.side);
            if panel.open && (switching || panel.motion.leave(inside, false)) {
                panel.close();
                ui.request_repaint();
            }
        }
        let mut may_open = allowed && !self.open();
        for panel in &mut self.0 {
            if panel
                .motion
                .trigger(ui, panel.side, may_open, pointer, carrying)
            {
                panel.open = true;
                may_open = false;
                ui.request_repaint();
            }
        }
    }

    pub fn paint(
        &mut self,
        ui: &mut Ui<'_>,
        entries: &[Vec<Entry>; Edge::ALL.len()],
        icons: &mut Icons,
        busy: bool,
        editable: bool,
        drag: Option<DragFrame<'_>>,
    ) -> (Option<Pick>, Option<Transfer>) {
        for panel in self.0.iter_mut().filter(|panel| !panel.open) {
            panel.paint(ui, &entries[panel.side.index()], icons, busy, false, None);
        }
        // Only the open panel can receive the drop, even while another retracts.
        self.0
            .iter_mut()
            .find(|panel| panel.open)
            .map_or((None, None), |panel| {
                panel.paint(
                    ui,
                    &entries[panel.side.index()],
                    icons,
                    busy,
                    editable,
                    drag,
                )
            })
    }
}

struct Panel {
    side: Edge,
    motion: drawer::Drawer,
    open: bool,
    travel: f32,
    preview_gap: Option<usize>,
    preview_group: Option<usize>,
    hover: crate::placement::Hover,
}

impl Panel {
    fn close(&mut self) {
        if self.open {
            self.motion.reset();
            self.open = false;
            self.preview_gap = None;
            self.preview_group = None;
            self.hover = Default::default();
        }
    }

    fn paint(
        &mut self,
        ui: &mut Ui<'_>,
        entries: &[Entry],
        icons: &mut Icons,
        busy: bool,
        editable: bool,
        drag: Option<DragFrame<'_>>,
    ) -> (Option<Pick>, Option<Transfer>) {
        let (w, h) = ui.window_size();
        let rect = bounds(self.side, w, h);
        if rect.w <= 0. || rect.h <= 0. {
            return (None, None);
        }
        let previous = self.travel;
        let travel = self.motion.fraction(ui, self.open);
        self.travel = travel;
        let (x, y) = slide(self.side, rect, travel);
        let grid = Grid::new(rect.w - 2. * PAD, rect.h - 2. * PAD);
        let shadow = drawer::shadow(travel, inward(self.side));
        let target = Location::Drawer(self.side);
        let (old_x, old_y) = slide(self.side, rect, previous);
        let area = Rect {
            x: rect.x + old_x,
            y: rect.y + old_y,
            ..rect
        };
        let drag = drag.filter(|drag| {
            let source = drag.source();
            source.panel != target
                || source.drag.valid(
                    grid.columns,
                    entries
                        .get(source.drag.index)
                        .map(|entry| entry.path.as_path()),
                )
        });
        let drop_at = ui
            .pointer()
            .filter(|&(x, y)| editable && drag.is_some() && area.contains(x, y));
        let preview = drop_at.and_then(|_| {
            let source = drag.as_ref()?.source();
            let gap = self.preview_gap?.min(entries.len());
            Some(Preview {
                source: (source.panel == target).then_some(source.drag.index),
                gap,
                group: self.preview_group,
            })
        });
        let count = entries.len()
            - usize::from(preview.is_some_and(|p| p.group.is_some() && p.source.is_some()))
            + usize::from(preview.is_some_and(|p| p.source.is_none() && p.group.is_none()));
        let (result, next) = ui.key(("side-drawer", self.side), |ui| {
            ui.overlay(Place::Edge(self.side.side()))
                .offset(x, y)
                .w(rect.w)
                .h(rect.h)
                .bg_muted()
                .box_shadow(shadow)
                .p(PAD)
                .disabled(!self.open)
                .children_with_response(|ui| {
                    if !self.open && travel == 0. {
                        return ((None, None), None);
                    }
                    let mut launch = None;
                    let mut gap = entries.len();
                    let mut group_target: Option<usize> = None;
                    let mut hit = false;
                    let mut displayed = Vec::new();
                    ui.list(count.div_ceil(grid.columns))
                        .row_height(grid.tile + TILE_GAP as f32)
                        .fill()
                        .show(|ui, row| {
                            ui.grid_cols(grid.columns as u32)
                                .w_fill()
                                .gap(TILE_GAP)
                                .children(|ui| {
                                    let first = row * grid.columns;
                                    for slot in first..(first + grid.columns).min(count) {
                                        let index = preview.map_or(Some(slot), |p| p.entry(slot));
                                        // The cell stays fixed even when its displayed application changes.
                                        let (_, cell) = ui.key(("drawer-cell", slot), |ui| {
                                            ui.column()
                                                .w_fill()
                                                .h(grid.tile)
                                                .children_with_response(|ui| {
                                                    let Some(index) = index else {
                                                        drop_placeholder(ui);
                                                        return;
                                                    };
                                                    let Some(original) = entries.get(index) else {
                                                        return;
                                                    };
                                                    let grouping = preview.is_some_and(|p| {
                                                        p.group == Some(index)
                                                            && original.members.is_empty()
                                                    });
                                                    let entry = original;
                                                    displayed.push(index);
                                                    let (clicked, card, label) =
                                                        ui.key(&entry.path, |ui| {
                                                            app_tile(
                                                                ui,
                                                                entry,
                                                                icons,
                                                                false,
                                                                if grouping {
                                                                    TileMode::FolderPreview
                                                                } else {
                                                                    TileMode::Browse
                                                                },
                                                                busy,
                                                                grid.tile,
                                                            )
                                                        });
                                                    if editable && drag.is_none() {
                                                        let pickup = || Source {
                                                            panel: target,
                                                            drag: Drag {
                                                                index,
                                                                path: entry.path.clone(),
                                                                capacity: grid.columns,
                                                            },
                                                            groupable: entry.members.is_empty(),
                                                        };
                                                        let _ = ui.drag_source(&card, pickup)
                                                            || ui.drag_source(&label, pickup);
                                                    }
                                                    if clicked
                                                        && !busy
                                                        && self.open
                                                        && drag.is_none()
                                                        && !ui.is_dragging()
                                                    {
                                                        launch =
                                                            Some(if entry.members.is_empty() {
                                                                Pick::App(entry.path.clone())
                                                            } else {
                                                                Pick::Folder {
                                                                    edge: self.side,
                                                                    index,
                                                                    entry: entry.clone(),
                                                                }
                                                            });
                                                    }
                                                })
                                        });
                                        let tile = cell.rect();
                                        let pad = TILE_GAP as f32 / 2.;
                                        if slot < entries.len()
                                            && let Some((px, py)) = drop_at
                                            && tile.w > 0.
                                            && tile.h > 0.
                                            && px >= tile.x - pad
                                            && px < tile.x + tile.w + pad
                                            && py >= tile.y - pad
                                            && py < tile.y + tile.h + pad
                                        {
                                            let relative = (px - tile.x) / tile.w;
                                            let source = drag.as_ref().map(DragFrame::source);
                                            let can_group = source.is_some_and(|source| {
                                                source.groupable
                                                    && index.is_some_and(|target_index| {
                                                        source.panel == target
                                                            && source.drag.index != target_index
                                                    })
                                            });
                                            let zone = self.hover.zone(slot, relative, can_group);
                                            if zone == crate::folders::Zone::Group {
                                                if let Some(index) = index {
                                                    group_target = Some(index);
                                                    gap = index;
                                                }
                                            } else {
                                                gap = slot
                                                    + usize::from(
                                                        zone == crate::folders::Zone::After,
                                                    );
                                            }
                                            hit = true;
                                        }
                                    }
                                });
                        });
                    if !hit {
                        self.hover = Default::default();
                    }
                    if self.open {
                        icons.request(
                            displayed.iter().flat_map(|&index| {
                                let entry = &entries[index];
                                std::iter::once(entry.path.as_path()).chain(
                                    entry
                                        .members
                                        .iter()
                                        .take(3)
                                        .map(|member| member.path.as_path()),
                                )
                            }),
                            ui.waker(),
                        );
                    }
                    let next = drop_at
                        .filter(|_| matches!(&drag, Some(DragFrame::Hover(_))))
                        .map(|_| (gap, group_target));
                    let transfer = match drag {
                        Some(DragFrame::Release(source))
                            if drop_at.is_some()
                                && (group_target.is_some()
                                    || source.panel != target
                                    || crate::reorder::destination(
                                        source.drag.index,
                                        gap,
                                        entries.len(),
                                    )
                                    .is_some()) =>
                        {
                            Some(Transfer {
                                source,
                                target,
                                slot: group_target.unwrap_or(gap),
                                group: group_target.is_some(),
                            })
                        }
                        _ => None,
                    };
                    ((launch, transfer), next)
                })
                .0
        });
        if self.preview_gap != next.map(|(gap, _)| gap)
            || self.preview_group != next.and_then(|(_, group)| group)
        {
            self.preview_gap = next.map(|(gap, _)| gap);
            self.preview_group = next.and_then(|(_, group)| group);
            ui.request_repaint();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_reserves_one_slot_without_duplicating_the_source() {
        for count in 0..8 {
            for gap in 0..=count {
                let external = Preview {
                    source: None,
                    gap,
                    group: None,
                };
                let mut expected: Vec<_> = (0..count).map(Some).collect();
                expected.insert(gap, None);
                assert_eq!(
                    (0..=count)
                        .map(|slot| external.entry(slot))
                        .collect::<Vec<_>>(),
                    expected
                );

                for source in 0..count {
                    let own = Preview {
                        source: Some(source),
                        gap,
                        group: None,
                    };
                    let mut expected: Vec<_> = (0..count).map(Some).collect();
                    expected.remove(source);
                    expected.insert(gap - usize::from(source < gap), None);
                    assert_eq!(
                        (0..count).map(|slot| own.entry(slot)).collect::<Vec<_>>(),
                        expected
                    );
                }
            }
        }
    }

    #[test]
    fn side_overlays_mirror_each_other_without_overlapping() {
        for (w, h) in [(1920., 1032.), (1024., 768.5), (640., 400.), (400., 300.)] {
            let left = bounds(Edge::Left, w, h);
            let right = bounds(Edge::Right, w, h);
            assert!(left.w > 0. && left.w <= w * 0.5);
            assert_eq!(left.w, right.w);
            assert_eq!(left.x, 0.);
            assert_eq!(right.x, w - right.w);
            assert!(left.x + left.w <= right.x);
            for rect in [left, right] {
                assert_eq!(rect.y, 0.);
                assert_eq!(rect.h, h);
                assert!(rect.contains(rect.x + rect.w / 2., 0.));
                assert!(rect.contains(rect.x + rect.w / 2., h - 0.5));
            }
        }
    }

    #[test]
    fn top_overlay_fills_width_and_retracts_to_the_upper_edge() {
        let (w, h) = (800., 540.);
        let rect = bounds(Edge::Top, w, h);
        assert_eq!(rect.x, 0.);
        assert_eq!(rect.y, 0.);
        assert_eq!(rect.w, w);
        assert!(rect.h > EDGE_PEEK && rect.h <= h * 0.5);
        let (x, y) = slide(Edge::Top, rect, 0.);
        assert_eq!(x, 0.);
        assert_eq!(y + rect.h, EDGE_PEEK);
        assert_eq!(slide(Edge::Top, rect, 1.), (0., 0.));

        let mut panels = Panels::default();
        assert!(panels.covers((w, h), Some((w / 2., EDGE_PEEK - 1.))));
        assert!(!panels.covers((w, h), Some((w / 2., EDGE_PEEK + 1.))));
        panels.show_from_button(Edge::Top);
        assert!(panels.covers((w, h), Some((w / 2., rect.h - 1.))));
        assert!(!panels.covers((w, h), Some((w / 2., rect.h + 1.))));
        panels.show_from_button(Edge::Right);
        assert!(!panels.covers((w, h), Some((w / 2., rect.h - 1.))));
    }

    #[test]
    fn only_the_open_or_visibly_retracting_side_covers_the_grid() {
        let (w, h) = (800., 540.);
        let mut panels = Panels::default();
        assert!(panels.covers((w, h), Some((w - 2., 100.))));
        assert!(!panels.covers((w, h), Some((w - 12., 100.))));
        panels.show_from_button(Edge::Right);
        assert!(panels.covers((w, h), Some((w - 100., 100.))));
        let right = Edge::ALL
            .iter()
            .position(|&edge| edge == Edge::Right)
            .unwrap();
        panels.0[right].travel = 1.;
        panels.show_from_button(Edge::Left);
        assert!(!panels.0[right].open && panels.open());
        assert!(panels.covers((w, h), Some((w - 100., 100.))));
        panels.0[right].travel = 0.;
        assert!(!panels.covers((w, h), Some((w - 100., 100.))));
    }
}
