//! Single-level folder navigation. All mutations pass through the main save worker.
use super::{Change, Entry, Grid, TILE_GAP, app_tile, icons::Icons, reorder, tile_caption};
use crate::panel_layout::Panel;
use cpui::Ui;
use std::path::PathBuf;

// Logical coordinates shared with trash hit testing. Page changes never resize the shell.
pub(crate) fn geometry(width: f32, height: f32, count: usize) -> (cpui::Rect, Grid) {
    let w = (count.clamp(3, 5) as f32 * 155. + 36.).min((width - 40.).max(1.));
    let room = (height - 80.).max(1.);
    let columns = Grid::new(w - 48., room).columns.min(5);
    let max_rows = (((room - 148. + 12.) / 123.).floor() as usize).clamp(1, 3);
    let rows = count.div_ceil(columns).clamp(2, 3).min(max_rows);
    let h = (148. + rows as f32 * 123. - 12.).min(room);
    let grid = Grid {
        columns,
        capacity: columns * rows,
        tile: ((h - 148. - (rows - 1) as f32 * TILE_GAP as f32) / rows as f32).clamp(64., 111.),
    };
    (
        cpui::Rect {
            x: ((width - w) / 2.).floor(),
            y: ((height - h) / 2.).floor(),
            w,
            h,
        },
        grid,
    )
}

#[cfg(test)]
#[test]
fn centered_popup_fits_work_area() {
    for (w, h) in [
        (1920., 1032.),
        (5120., 1440.),
        (800., 540.),
        (640., 400.),
        (1024.5, 700.25),
    ] {
        for n in [2, 5, 7, 17, 50] {
            let (b, g) = geometry(w, h, n);
            assert!((b.x * 2. + b.w - w).abs() < 2. && (b.y * 2. + b.h - h).abs() < 2.);
            assert!(b.w < w && b.h < h && g.capacity > 0 && g.capacity <= 15);
            assert!(g.columns <= 5 && g.capacity.is_multiple_of(g.columns));
            assert!(g.tile * (g.capacity / g.columns) as f32 <= b.h - 148.);
        }
    }
}

pub struct View {
    renaming: bool,
    focus_title: bool,
    outside_press: bool,
    pub index: usize,
    location: Panel,
    title: String,
    page: usize,
    capacity: usize,
    preview: Option<usize>,
    hover: crate::placement::Hover,
    tracking: reorder::Tracking,
}
#[derive(Default)]
pub struct Outcome {
    pub back: bool,
    pub launch: Option<PathBuf>,
    pub edit: Option<Change>,
}
impl View {
    pub fn new(location: Panel, index: usize, entry: &Entry) -> Self {
        Self {
            index,
            location,
            title: entry.label.clone(),
            renaming: false,
            focus_title: false,
            outside_press: false,
            page: 0,
            capacity: 1,
            preview: None,
            hover: Default::default(),
            tracking: Default::default(),
        }
    }
    pub fn location(&self) -> Panel {
        self.location
    }

    fn rename_change(&self, name: String) -> Change {
        match self.location {
            Panel::Main => Change::Rename(self.index, name),
            Panel::Drawer(edge) => Change::RenameDrawer(edge, self.index, name),
        }
    }

    fn extract_change(&self, child: usize) -> Change {
        match self.location {
            Panel::Main => Change::Extract(self.index, child),
            Panel::Drawer(edge) => Change::ExtractDrawer(edge, self.index, child),
        }
    }

    fn sort_change(&self, drag: reorder::Drag, gap: usize) -> Change {
        match self.location {
            Panel::Main => Change::SortInside(self.index, drag, gap),
            Panel::Drawer(edge) => Change::SortDrawerInside(edge, self.index, drag, gap),
        }
    }

    fn dissolve_change(&self) -> Change {
        match self.location {
            Panel::Main => Change::Dissolve(self.index),
            Panel::Drawer(edge) => Change::DissolveDrawer(edge, self.index),
        }
    }

    pub fn saved_name(&mut self, name: &str) {
        self.renaming = false;
        self.focus_title = false;
        self.title.clear();
        self.title.push_str(name);
    }
    pub fn saved_order(&mut self, target: usize) {
        self.page = target / self.capacity;
    }
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        folder: &Entry,
        icons: &mut Icons,
        locked: bool,
        hot: bool,
        error: Option<&str>,
        dismiss: bool,
    ) -> Outcome {
        let mut out = Outcome::default();
        let members = &folder.members;
        let (width, height) = ui.window_size();
        let (bounds, grid) = geometry(width, height, members.len());
        if dismiss && !locked {
            if self.renaming {
                self.saved_name(&folder.label);
                ui.request_repaint();
            } else {
                out.back = true;
            }
        }
        let outside = ui.pointer().is_some_and(|(x, y)| {
            x >= 0. && x < width && y >= 0. && y < height && !bounds.contains(x, y)
        });
        // An outside release following a press inside is a drag, not a backdrop click.
        if ui.input().pressed {
            self.outside_press = outside && !locked && !ui.is_dragging();
        }
        if ui.input().released
            && std::mem::take(&mut self.outside_press)
            && outside
            && !locked
            && !hot
        {
            out.back = true;
        }
        self.page = (self.page * self.capacity / grid.capacity)
            .min(members.len().saturating_sub(1) / grid.capacity);
        self.capacity = grid.capacity;
        let first = self.page * grid.capacity;
        let end = (first + grid.capacity).min(members.len());
        icons.request(
            members[first..end].iter().map(|e| e.path.as_path()),
            ui.waker(),
        );
        self.tracking.frame(ui, !locked && !hot && !self.renaming);
        let mut insertion = None;
        let mut hint = None;
        let moving = ui.drag_payload::<reorder::Drag>().cloned();
        let active = moving.is_some();
        let mut next_preview = None;
        ui.overlay(cpui::Place::At(0., 0.))
            .w(width)
            .h(height)
            .bg(cpui::Color::hex(0x101827).alpha(0.11))
            .children(|_| {});
        let theme = ui.theme();
        ui.overlay(cpui::Place::At(bounds.x, bounds.y))
            .w(bounds.w)
            .h(bounds.h)
            .rounded(20)
            .bg_surface()
            .shadow(30, 9, cpui::Color::hex(0x101827).alpha(0.26))
            .px(24)
            .py(18)
            .gap(10)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(38)
                    .items_center()
                    .gap(8)
                    .children(|ui| {
                        if self.renaming {
                            let input = ui
                                .text_input(&mut self.title)
                                .placeholder("文件夹名称")
                                .w_fill()
                                .disabled(locked)
                                .response();
                            if self.focus_title {
                                ui.focus(&input);
                                self.focus_title = false;
                            }
                            let valid = crate::folders::valid_name(self.title.trim());
                            let save = ui
                                .button("保存名称")
                                .primary()
                                .disabled(locked || !valid)
                                .clicked();
                            if ui.button("取消").ghost().disabled(locked).clicked() {
                                self.saved_name(&folder.label);
                            } else if (input.submitted() || save) && !locked && valid {
                                if self.title.trim() == folder.label {
                                    self.saved_name(&folder.label);
                                } else {
                                    out.edit = Some(self.rename_change(self.title.clone()));
                                }
                            }
                        } else {
                            let title = ui
                                .button(tile_caption(&folder.label).as_ref())
                                .ghost()
                                .disabled(locked)
                                .response();
                            ui.tooltip(&title, format_args!("{} · 双击修改名称", folder.label));
                            ui.spacer();
                            if bounds.w > 465. {
                                ui.text(format_args!("{} 个应用", members.len())).muted();
                            }
                            let rename = ui.button("改名").ghost().disabled(locked).clicked();
                            if (title.double_clicked() || rename) && !active && !locked {
                                self.renaming = true;
                                self.focus_title = true;
                                ui.request_repaint();
                            }
                            out.back |=
                                ui.button("关闭").ghost().disabled(locked).clicked() && !active;
                        }
                    });
                let (_, area) = ui.column().fill().children_with_response(|ui| {
                    ui.grid_cols(grid.columns as u32)
                        .w_fill()
                        .gap(TILE_GAP)
                        .children(|ui| {
                            for idx in first..end {
                                let shown = moving.as_ref().map_or(Some(idx), |drag| {
                                    crate::placement::preview(
                                        idx,
                                        drag.index,
                                        self.preview.unwrap_or(drag.index),
                                    )
                                });
                                let (_, cell) = ui.key(idx, |ui| {
                                    ui.column()
                                        .w_fill()
                                        .h(grid.tile)
                                        .children_with_response(|ui| {
                                            if let Some(i) = shown
                                                && let Some(entry) = members.get(i)
                                            {
                                                let (clicked, card, caption) =
                                                    ui.key(&entry.path, |ui| {
                                                        app_tile(
                                                            ui,
                                                            entry,
                                                            icons,
                                                            false,
                                                            crate::TileMode::Browse,
                                                            locked,
                                                            grid.tile,
                                                        )
                                                    });
                                                if !locked && !active && !self.renaming {
                                                    let pickup = || reorder::Drag {
                                                        index: i,
                                                        path: entry.path.clone(),
                                                        capacity: grid.capacity,
                                                    };
                                                    let _held = ui.drag_source(&card, pickup)
                                                        || ui.drag_source(&caption, pickup);
                                                    if clicked {
                                                        out.launch = Some(entry.path.clone());
                                                    }
                                                }
                                            }
                                        })
                                });
                                if locked {
                                    continue;
                                }
                                let mut target =
                                    self.tracking.target(ui, &cell, TILE_GAP as f32 / 2.);
                                if let Some((x, _)) = target.pointer_relative() {
                                    let gap = idx
                                        + usize::from(
                                            self.hover.zone(idx, x, false)
                                                == crate::folders::Zone::After,
                                        );
                                    next_preview = moving.as_ref().and_then(|s| {
                                        reorder::destination(s.index, gap, members.len())
                                    });
                                    hint = Some("调整顺序".into());
                                    if let Some(drag) = target.drop() {
                                        insertion = Some((drag, gap));
                                    }
                                }
                            }
                        });
                });
                if !locked
                    && hint.is_none()
                    && let Some(drag) = self.tracking.target(ui, &area, 0.).drop()
                {
                    insertion = Some((drag, end));
                }
                ui.row()
                    .w_fill()
                    .h(34)
                    .items_center()
                    .gap(6)
                    .children(|ui| {
                        if ui
                            .button("解散文件夹")
                            .ghost()
                            .disabled(locked || active || self.renaming)
                            .clicked()
                        {
                            out.edit = Some(self.dissolve_change());
                        }
                        ui.spacer();
                        if members.len() > grid.capacity {
                            for (title, enabled, gap) in [
                                ("上一页", first > 0, first.saturating_sub(1)),
                                ("下一页", end < members.len(), end + 1),
                            ] {
                                let b = ui.button(title).disabled(!enabled || locked).response();
                                if enabled && !locked {
                                    if b.clicked() && !active {
                                        self.page = if first > gap {
                                            self.page - 1
                                        } else {
                                            self.page + 1
                                        };
                                        ui.request_repaint();
                                    }
                                    let mut target = self.tracking.target(ui, &b, 0.);
                                    if target.hovered() {
                                        hint = Some(title.to_string());
                                    }
                                    if let Some(drag) = target.drop() {
                                        insertion = Some((drag, gap));
                                    }
                                }
                            }
                            ui.text(format_args!(
                                "{} / {}",
                                self.page + 1,
                                members.len().div_ceil(grid.capacity)
                            ));
                        }
                    });
                if let Some(message) = error {
                    ui.text(message).text_color(theme.danger).truncate();
                } else if self.renaming {
                    ui.text("输入新名称，按 Enter 保存或 Esc 取消")
                        .muted()
                        .truncate();
                } else {
                    ui.text("双击标题改名 · 拖到窗外移回主面板")
                        .muted()
                        .truncate();
                }
            });
        if outside && !hot && !locked && !self.renaming {
            hint = Some("松开移回主面板".into());
            next_preview = None;
            insertion = None;
            if let Some(drag) = self.tracking.release_outside()
                && drag.valid(
                    grid.capacity,
                    members.get(drag.index).map(|e| e.path.as_path()),
                )
            {
                out.edit = Some(self.extract_change(drag.index));
            }
        }
        if let Some((drag, gap)) = insertion
            && drag.valid(
                grid.capacity,
                members.get(drag.index).map(|e| e.path.as_path()),
            )
            && reorder::destination(drag.index, gap, members.len()).is_some()
        {
            out.edit = Some(self.sort_change(drag, gap));
        }
        if !active || hint.is_none() {
            self.hover = Default::default();
        }
        if self.preview != next_preview {
            self.preview = next_preview;
            ui.request_repaint();
        }
        if !hot
            && let Some(source) = moving
            && let Some(entry) = members.get(source.index)
        {
            crate::floating(ui, entry, icons, hint.as_deref());
        }
        out
    }
}
