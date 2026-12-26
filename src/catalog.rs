//! Non-modal Start Menu shelf. Selection is keyed by link, never by filtered row.
use crate::{
    Entry,
    discovery::{self, Shortcut},
    icons::Icons,
    tile_caption,
};
use cpui::{IconName, Side, Ui};
use std::{collections::HashSet, path::PathBuf};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Available,
    Added,
}
#[derive(Default)]
pub struct Catalog {
    pub open: bool,
    pub loaded: bool,
    pub focus: bool,
    pub icons: Icons,
    items: Vec<Shortcut>,
    pub pressed: Option<Vec<PathBuf>>,
    carried: Option<usize>,
    folded: Vec<String>,
    added: HashSet<PathBuf>,
    selected: HashSet<PathBuf>,
    query: String,
    applied: String,
    filter: Filter,
    by_date: bool,
    descending: bool,
    source_paths: Vec<(String, PathBuf)>,
    source_enabled: Vec<bool>,
    source_panel_open: bool,
    dirty: bool,
    visible: Vec<usize>,
}
#[derive(Default)]
pub struct Action {
    pub refresh: bool,
    pub close: bool,
    pub add: Vec<PathBuf>,
}

fn toolbar_group(ui: &mut Ui<'_>, buttons: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .items_center()
        .gap(4)
        .p(3)
        .bg_surface()
        .bordered()
        .rounded_md()
        .children(buttons);
}

impl Catalog {
    pub fn replace(&mut self, items: Vec<Shortcut>, entries: &[Entry]) {
        self.folded = items.iter().map(|s| s.name.to_lowercase()).collect();
        self.items = items;
        let previous = self
            .source_paths
            .iter()
            .zip(&self.source_enabled)
            .map(|((_, path), enabled)| (path.clone(), *enabled))
            .collect::<Vec<_>>();
        self.source_paths = discovery::source_paths();
        self.source_enabled = self
            .source_paths
            .iter()
            .map(|(_, path)| {
                previous
                    .iter()
                    .find(|(old_path, _)| old_path == path)
                    .is_none_or(|(_, enabled)| *enabled)
            })
            .collect();
        self.loaded = true;
        self.icons = Icons::default();
        self.sync(entries);
    }
    pub fn scan_roots(&self) -> Vec<PathBuf> {
        // Before the first scan `replace` has not run yet, so the source list has not been
        // populated. Returning an empty list here made the initial library scan succeed with no
        // items; pressing Refresh then performed a second scan after `replace` had initialized the
        // source presets. Resolve the presets for that first scan as well.
        let sources = if self.source_paths.is_empty() {
            discovery::source_paths()
        } else {
            self.source_paths.clone()
        };
        sources
            .iter()
            .enumerate()
            .filter(|(index, _)| self.source_enabled.get(*index).copied().unwrap_or(true))
            .map(|(_, (_, path))| path.clone())
            .collect()
    }

    pub fn sync(&mut self, entries: &[Entry]) {
        self.added = entries
            .iter()
            .flat_map(Entry::apps)
            .map(|e| e.path.clone())
            .collect();
        self.selected
            .retain(|p| !self.added.contains(p) && self.items.iter().any(|s| s.path == *p));
        self.dirty = true;
    }
    // Drawing is independent of the virtual list row: that row disappears
    // during retraction and must not own the drag or its icon.
    pub fn floating(&self, ui: &mut Ui<'_>, count: usize) {
        let Some(item) = self.carried.and_then(|i| self.items.get(i)) else {
            return;
        };
        crate::ghost(
            ui,
            |ui| {
                if let Some(bitmap) = self.icons.get(&item.path) {
                    ui.image(bitmap).size(40, 40);
                } else {
                    ui.icon(IconName::File).size(32);
                }
            },
            |ui| {
                ui.text(tile_caption(&item.name).as_ref());
                if count > 1 {
                    ui.text(format_args!("共 {count} 项"));
                }
            },
        );
    }
    pub fn close(&mut self) {
        self.pressed = None;
        self.open = false;
        self.focus = false;
        self.selected.clear();
        self.source_panel_open = false;
    }

    pub fn show_source_panel(&mut self, ui: &mut Ui<'_>, height: f32, locked: bool) -> bool {
        let mut refresh = false;
        let (width, _) = ui.window_size();
        let panel_w = (width * 0.30).clamp(260.0, 360.0).min(width.max(0.0));
        let travel = ui.animate(
            "catalog-source-panel",
            if self.source_panel_open { 1.0 } else { 0.0 },
        );
        if travel <= 0.0 {
            return false;
        }
        let x = width - panel_w + (1.0 - travel) * panel_w;
        let border = ui.theme().border_strong;
        ui.overlay(cpui::Place::Edge(Side::Bottom))
            .offset(x, 0.0)
            .w(panel_w)
            .h(height)
            .bg_surface()
            .border(1, border)
            .box_shadow(crate::drawer::shadow(1.0, (-1.0, 0.0)))
            .children(|ui| {
                ui.column()
                    .w_fill()
                    .h_fill()
                    .px(16)
                    .py(14)
                    .gap(8)
                    .children(|ui| {
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            ui.heading("图标来源");
                            ui.spacer();
                            if ui.button("关闭").small().ghost().clicked() {
                                self.source_panel_open = false;
                            }
                        });
                        ui.text("选择要扫描的开始菜单路径").muted().text_sm();
                        ui.scroll()
                            .w_fill()
                            .h_fill()
                            .scrollbar(cpui::Scrollbar::Auto)
                            .children(|ui| {
                                for (index, (label, path)) in self.source_paths.iter().enumerate() {
                                    let mut enabled =
                                        self.source_enabled.get(index).copied().unwrap_or(true);
                                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                                        if ui
                                            .checkbox(&mut enabled, label)
                                            .disabled(locked)
                                            .changed()
                                        {
                                            if let Some(value) = self.source_enabled.get_mut(index)
                                            {
                                                *value = enabled;
                                            }
                                            self.dirty = true;
                                            refresh = true;
                                        }
                                    });
                                    ui.text(path.display()).muted().text_sm().truncate();
                                    ui.separator();
                                }
                            });
                    });
            });
        refresh
    }
    pub fn escape(&mut self) {
        if self.source_panel_open {
            self.source_panel_open = false;
        } else if !self.selected.is_empty() {
            self.selected.clear();
        } else if !self.query.is_empty() {
            self.query.clear();
            self.focus = true;
        } else {
            self.close();
        }
    }
    fn filter_items(&mut self) -> bool {
        if !self.dirty && self.query == self.applied {
            return false;
        }
        self.dirty = false;
        self.applied.clone_from(&self.query);
        let needle = self.query.trim().to_lowercase();
        self.visible.clear();
        self.visible
            .extend(self.items.iter().enumerate().filter_map(|(i, item)| {
                let source_allowed = self
                    .source_paths
                    .iter()
                    .enumerate()
                    .find(|(_, (_, root))| item.path.starts_with(root))
                    .is_none_or(|(source, _)| {
                        self.source_enabled.get(source).copied().unwrap_or(true)
                    });
                if !source_allowed {
                    return None;
                }
                let added = self.added.contains(&item.path);
                (self.folded[i].contains(&needle)
                    && match self.filter {
                        Filter::All => true,
                        Filter::Added => added,
                        Filter::Available => !added,
                    })
                .then_some(i)
            }));
        self.visible.sort_unstable_by(|&a, &b| {
            let (left, right) = (&self.items[a], &self.items[b]);
            let names = self.folded[a].cmp(&self.folded[b]);
            let primary = if self.by_date {
                match (left.created, right.created) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    (None, Some(_)) => return std::cmp::Ordering::Greater,
                    (Some(_), None) => return std::cmp::Ordering::Less,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            } else {
                names
            };
            let order = if self.descending {
                primary.reverse()
            } else {
                primary
            };
            order.then(names).then_with(|| left.path.cmp(&right.path))
        });
        true
    }
    fn chosen(&self) -> Vec<PathBuf> {
        self.items
            .iter()
            .filter(|s| self.selected.contains(&s.path))
            .map(|s| s.path.clone())
            .collect()
    }
    pub fn show(&mut self, ui: &mut Ui<'_>, height: f32, scanning: bool, locked: bool) -> Action {
        self.icons.recover_if_disabled();
        // Consume an icon batch before painting the cards too. This avoids a one-frame stale
        // library when the worker finishes between the app update and this drawer's first paint.
        self.icons.finish();
        let mut out = Action::default();
        let (width, _) = ui.window_size();
        let cols = ((width - 60.) / 160.).floor().clamp(1., 10.) as usize;
        let mut submit = false;
        ui.column()
            .w_fill()
            .h(height)
            .bg_muted()
            .px(20)
            .py(10)
            .gap(8)
            .children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.heading("应用库");
                    let input = ui
                        .text_input(&mut self.query)
                        .placeholder("搜索开始菜单应用")
                        .w_fill()
                        .icon(IconName::Search)
                        .response();
                    if std::mem::take(&mut self.focus) {
                        ui.focus(&input);
                    }
                    submit = input.submitted();
                    toolbar_group(ui, |ui| {
                        for (label, by_date) in [("名称", false), ("时间", true)] {
                            let active = self.by_date == by_date;
                            let button = ui
                                .button(label)
                                .small()
                                .when(active, |b| b.primary())
                                .response();
                            if by_date {
                                ui.tooltip(&button, "按快捷方式创建时间排序（非安装时间）");
                            }
                            if button.clicked() && !active {
                                self.by_date = by_date;
                                self.descending = by_date;
                                self.dirty = true;
                                ui.request_repaint();
                            }
                        }
                        let direction = match (self.by_date, self.descending) {
                            (true, true) => "最新优先",
                            (true, false) => "最早优先",
                            (false, true) => "降序 ↓",
                            (false, false) => "升序 ↑",
                        };
                        if ui.button(direction).small().clicked() {
                            self.descending = !self.descending;
                            self.dirty = true;
                            ui.request_repaint();
                        }
                    });
                    toolbar_group(ui, |ui| {
                        for (label, kind) in [
                            ("全部", Filter::All),
                            ("未添加", Filter::Available),
                            ("已添加", Filter::Added),
                        ] {
                            let active = self.filter == kind;
                            if ui
                                .button(label)
                                .small()
                                .when(active, |b| b.primary())
                                .clicked()
                                && !active
                            {
                                self.filter = kind;
                                self.dirty = true;
                                ui.request_repaint();
                            }
                        }
                    });
                    if ui.button("图标来源").small().clicked() {
                        self.source_panel_open = !self.source_panel_open;
                        ui.request_repaint();
                    }
                    out.refresh |= ui
                        .button("刷新")
                        .small()
                        .disabled(scanning || locked)
                        .clicked();
                    out.close = ui.button("关闭").small().ghost().clicked();
                });
                let reset = self.filter_items();
                let mut displayed = Vec::new();
                // Collect row interaction locally. The virtual list borrows the catalog
                // while rendering, but a continuing drag belongs to the entire window.
                let mut pressed = None;
                let mut carried = None;
                if self.visible.is_empty() {
                    ui.column().fill().center().children(|ui| {
                        ui.text(if scanning {
                            "正在扫描开始菜单…"
                        } else if !self.loaded {
                            "无法读取应用库，请刷新重试"
                        } else {
                            "没有匹配的应用"
                        })
                        .muted();
                    });
                } else {
                    let list = ui
                        .list(self.visible.len().div_ceil(cols))
                        .row_height(80)
                        .fill()
                        .show(|ui, row| {
                            ui.grid_cols(cols as u32).w_fill().gap(8).children(|ui| {
                                for &idx in self.visible.iter().skip(row * cols).take(cols) {
                                    displayed.push(idx);
                                    let item = &self.items[idx];
                                    let added = self.added.contains(&item.path);
                                    let checked = self.selected.contains(&item.path);
                                    let active = ui.key(&item.path, |ui| {
                                        let (button, card) = ui
                                            .column()
                                            .h(74)
                                            .w_fill()
                                            .center()
                                            .gap(3)
                                            .disabled(locked || added)
                                            .children_with_response(|ui| {
                                                if added {
                                                    ui.stack().size(40, 40).children(|ui| {
                                                        ui.column()
                                                            .size(32, 32)
                                                            .opacity(0.5)
                                                            .children(|ui| {
                                                                if let Some(bitmap) =
                                                                    self.icons.get(&item.path)
                                                                {
                                                                    ui.image(bitmap).size(32, 32);
                                                                } else {
                                                                    ui.icon(IconName::File)
                                                                        .size(28);
                                                                }
                                                            });
                                                        ui.column()
                                                            .size(16, 16)
                                                            .center()
                                                            .bg(cpui::Color::hex(0xffffff))
                                                            .rounded_full()
                                                            .self_start()
                                                            .justify_self_end()
                                                            .offset(4, -4)
                                                            .children(|ui| {
                                                                ui.icon(IconName::Check)
                                                                    .size(12)
                                                                    .text_color(cpui::Color::hex(
                                                                        0x16a34a,
                                                                    ));
                                                            });
                                                    });
                                                } else if let Some(bitmap) =
                                                    self.icons.get(&item.path)
                                                {
                                                    ui.image(bitmap).size(32, 32);
                                                } else {
                                                    ui.icon(IconName::File).size(28);
                                                }
                                                crate::caption_with_opacity(
                                                    ui,
                                                    &item.name,
                                                    &tile_caption(&item.name),
                                                    checked,
                                                    if added { 0.5 } else { 1.0 },
                                                )
                                            });
                                        if !ui.is_dragging() {
                                            ui.tooltip(
                                                &card,
                                                format_args!(
                                                    "{} · {}",
                                                    item.name,
                                                    item.path.display()
                                                ),
                                            );
                                        }
                                        if !locked && !added {
                                            let payload = || {
                                                if checked {
                                                    self.chosen()
                                                } else {
                                                    vec![item.path.clone()]
                                                }
                                            };
                                            // Keep the pressed tile even if the very next sample is outside.

                                            if ui.drag_source(&card, payload)
                                                || ui.drag_source(&button, payload)
                                            {
                                                carried = Some(idx);
                                            } else if ui.input().pressed
                                                && ui.pointer().is_some_and(|(x, y)| {
                                                    card.rect().contains(x, y)
                                                })
                                            {
                                                pressed = Some(payload());
                                                carried = Some(idx);
                                            }
                                        }
                                        card.clicked() || button.clicked()
                                    });
                                    if active && !added && !locked {
                                        if !self.selected.remove(&item.path) {
                                            self.selected.insert(item.path.clone());
                                        }
                                        ui.request_repaint();
                                    }
                                }
                            });
                        });
                    if reset {
                        ui.scroll_to_row(&list, 0);
                    }
                }
                if let Some(index) = carried {
                    self.carried = Some(index);
                }
                if let Some(paths) = pressed {
                    self.pressed = Some(paths);
                }
                self.icons.request(
                    displayed
                        .iter()
                        .take(90)
                        .map(|&i| self.items[i].path.as_path()),
                    ui.waker(),
                );
                if self.icons.pending() {
                    ui.request_repaint_after(std::time::Duration::from_millis(40));
                }
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    if scanning {
                        ui.text("正在扫描…").muted();
                    } else {
                        ui.text(format_args!(
                            "{} 项 · 已选 {} 项",
                            self.visible.len(),
                            self.selected.len()
                        ))
                        .muted();
                    }
                    if width > 900. {
                        ui.text("选择后添加，或拖到上方网格").muted();
                    }
                    ui.spacer();
                    if ui
                        .button("全选当前结果")
                        .small()
                        .disabled(locked || self.visible.is_empty())
                        .clicked()
                    {
                        self.selected.extend(
                            self.visible
                                .iter()
                                .map(|&i| &self.items[i].path)
                                .filter(|p| !self.added.contains(*p))
                                .cloned(),
                        );
                        ui.request_repaint();
                    }
                    if ui
                        .button("取消选择")
                        .small()
                        .ghost()
                        .disabled(self.selected.is_empty() || locked)
                        .clicked()
                    {
                        self.selected.clear();
                        ui.request_repaint();
                    }
                    let enabled = !locked && !self.selected.is_empty();
                    if (ui
                        .button("添加到主面板")
                        .primary()
                        .disabled(!enabled)
                        .clicked()
                        || submit)
                        && enabled
                    {
                        out.add = self.chosen();
                    }
                });
            });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(name: &str) -> Shortcut {
        Shortcut {
            path: PathBuf::from(format!(r"C:\Menu\{name}.lnk")),
            name: name.into(),
            target: r"C:\tool.exe".into(),
            arguments: name.into(),
            working_directory: None,
            icon_path: None,
            icon_index: 0,
            created: None,
        }
    }
    #[test]
    fn sorting_preserves_selection_and_puts_unknown_dates_last() {
        use std::time::{Duration, UNIX_EPOCH};
        let mut c = Catalog::default();
        let mut a = item("Alpha");
        let mut z = item("zulu");
        a.created = Some(UNIX_EPOCH);
        z.created = Some(UNIX_EPOCH + Duration::from_secs(3));
        c.replace(vec![z.clone(), item("Beta"), a], &[]);
        c.selected.insert(z.path.clone());
        for (date, rev, expected) in [
            (false, false, [2, 1, 0]),
            (false, true, [0, 1, 2]),
            (true, true, [0, 2, 1]),
            (true, false, [2, 0, 1]),
        ] {
            c.by_date = date;
            c.descending = rev;
            c.dirty = true;
            c.filter_items();
            assert_eq!(c.visible, expected);
        }
        c.query = "ALPH".into();
        c.filter_items();
        assert_eq!(c.visible, [2]);
        assert_eq!(c.chosen(), [z.path]);
    }
    #[test]
    fn selection_survives_filter_and_refresh_but_not_removal_or_import() {
        let mut c = Catalog::default();
        let a = item("工具A");
        let b = item("工具B");
        c.replace(vec![a.clone(), b.clone()], &[]);
        c.selected.extend([b.path.clone(), a.path.clone()]);
        c.query = "具a".into();
        c.filter_items();
        assert_eq!(c.visible, [0]);
        assert_eq!(c.chosen(), [a.path.clone(), b.path.clone()]);
        c.replace(vec![b.clone()], &[]);
        assert_eq!(c.chosen().as_slice(), std::slice::from_ref(&b.path));
        c.sync(&[Entry::new(b.path, &[])]);
        assert!(c.chosen().is_empty());
        c.query.clear();
        c.filter = Filter::Available;
        c.filter_items();
        assert!(c.visible.is_empty());
    }
}
