//! Small, paint-only launcher removal target. Coordinates never depend on animation.
use crate::{
    Entry,
    drawer::Edge,
    icons::Icons,
    panel_layout::{Panel, Source as PanelSource},
    reorder::Drag,
};
use cpui::{Color, Font, IconName, Place, Rect, Ui};
use std::time::{Duration, Instant};

const RADIUS: f32 = 44.;
fn center((w, h): (f32, f32)) -> (f32, f32) {
    (w * 0.5, h - 61.)
}
fn hit(size: (f32, f32), point: Option<(f32, f32)>) -> bool {
    let (cx, cy) = center(size);
    point.is_some_and(|(x, y)| (x - cx).abs() < RADIUS && (y - cy).abs() < RADIUS)
}
#[derive(Clone, Copy, PartialEq, Default)]
enum Phase {
    #[default]
    Idle,
    Show,
    Ready,
    Exit,
    Accept,
}
enum Source {
    Main { drag: Drag, parent: Option<usize> },
    Drawer { edge: Edge, source: PanelSource },
}

pub enum Removal {
    Main { index: usize, parent: Option<usize> },
    Drawer { edge: Edge, index: usize },
}
#[derive(Default)]
pub struct Bin {
    source: Option<Source>,
    phase: Phase,
    since: Option<Instant>,
    count: usize,
    picture: Option<cpui::Bitmap>,
    fallback: Option<IconName>,
}
impl Bin {
    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.since = Some(Instant::now());
    }
    pub fn hot(&self) -> bool {
        self.phase == Phase::Ready
    }
    pub fn active(&self) -> bool {
        self.source.is_some()
    }
    // A release must immediately follow a real internal pickup. There is no
    // fallback based merely on pointer position, a click or a catalog drag.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        ui: &Ui<'_>,
        scope: Option<usize>,
        entries: &[Entry],
        drawer_entries: &[Vec<Entry>; Edge::ALL.len()],
        capacity: usize,
        allowed: bool,
        drawer_fallback: Option<&PanelSource>,
        icons: &Icons,
    ) -> Option<Removal> {
        let valid_main =
            |drag: &Drag| drag.valid(capacity, entries.get(drag.index).map(|e| e.path.as_path()));
        let valid_drawer = |source: &PanelSource| {
            let Panel::Drawer(edge) = source.panel else {
                return false;
            };
            drawer_entries[edge.index()]
                .get(source.drag.index)
                .is_some_and(|entry| entry.path == source.drag.path)
        };
        let over = hit(ui.window_size(), ui.pointer());
        let allowed = allowed && !ui.drag_outside_window() && ui.pointer().is_some();
        let active = if allowed && !(ui.input().released && !ui.is_dragging()) {
            ui.drag_payload::<Drag>()
                .filter(|drag| valid_main(drag))
                .map(|drag| Source::Main {
                    drag: drag.clone(),
                    parent: scope,
                })
                .or_else(|| {
                    ui.drag_payload::<PanelSource>()
                        .or(drawer_fallback)
                        .filter(|source| valid_drawer(source))
                        .and_then(|source| match source.panel {
                            Panel::Drawer(edge) => Some(Source::Drawer {
                                edge,
                                source: source.clone(),
                            }),
                            Panel::Main => None,
                        })
                })
        } else {
            None
        };
        if let Some(source) = active {
            if self.source.is_none() {
                let e = match &source {
                    Source::Main { drag, .. } => &entries[drag.index],
                    Source::Drawer { edge, source } => {
                        &drawer_entries[edge.index()][source.drag.index]
                    }
                };
                self.count = e.members.len();
                self.picture = if self.count == 0 {
                    icons.get(&e.path).cloned()
                } else {
                    None
                };
                self.fallback = Some(if self.count == 0 {
                    e.icon
                } else {
                    IconName::Folder
                });
                self.source = Some(source);
                self.enter(Phase::Show);
            }
            if over != self.hot() {
                self.enter(if over { Phase::Ready } else { Phase::Show });
            }
        } else if let Some(src) = self.source.take() {
            self.enter(Phase::Exit);
            if allowed && over && ui.input().released && !ui.is_dragging() {
                match src {
                    Source::Main { drag, parent } if parent == scope && valid_main(&drag) => {
                        return Some(Removal::Main {
                            index: drag.index,
                            parent,
                        });
                    }
                    Source::Drawer { edge, source } if valid_drawer(&source) => {
                        return Some(Removal::Drawer {
                            edge,
                            index: source.drag.index,
                        });
                    }
                    _ => {}
                }
            }
        }
        None
    }
    pub fn accepted(&mut self) {
        self.enter(Phase::Accept);
    }
    pub fn paint(&mut self, ui: &mut Ui<'_>) {
        let Some(start) = self.since else { return };
        let phase = self.phase;
        let ms = match phase {
            Phase::Idle => return,
            Phase::Show => 195.,
            Phase::Ready => 155.,
            Phase::Exit => 125.,
            Phase::Accept => 340.,
        };
        let t = (start.elapsed().as_secs_f32() * 1000. / ms).min(1.);
        if t < 1. {
            ui.request_repaint_after(Duration::from_millis(16));
        } else if matches!(phase, Phase::Exit | Phase::Accept) {
            *self = Self::default();
            return;
        }
        let (cx, cy) = center(ui.window_size());
        let hot = self.hot();
        let eating = phase == Phase::Accept;
        let pulse = (t * std::f32::consts::PI).sin();
        let scale = match phase {
            Phase::Show => 1. - 0.3 * (1. - t).powi(3) + 0.105 * pulse,
            Phase::Ready => 1. + 0.1 * t + 0.11 * pulse,
            Phase::Exit => 1. - 0.26 * t,
            _ => 1.1 - 0.23 * t,
        };
        let fade = if phase == Phase::Exit {
            1. - t
        } else if eating {
            ((1. - t) * 3.).min(1.)
        } else {
            1.
        };
        let lid = if hot {
            1. - (1. - t).powi(3)
        } else if eating {
            (1. - t * 2.).max(0.)
        } else {
            0.
        };
        let squash = if eating {
            (1. - ((t - 0.48) * 5.).abs()).max(0.)
        } else {
            0.
        };
        let ink = ui.theme().foreground;
        let paper = ui.theme().surface;
        let label = if hot && self.count > 0 {
            format!("松开移除文件夹及 {} 个入口", self.count)
        } else if hot {
            "松开移除 · 不删除原文件".into()
        } else {
            "拖到这里 · 仅从启动器移除".into()
        };
        // The hint floats above the pictogram, outside the deletion rectangle.
        let w = 264_f32.min(ui.window_size().0);
        ui.overlay(Place::At(cx - w / 2., cy - 81.))
            .w(w)
            .h(140)
            .opacity(fade)
            .children(|ui| {
                ui.canvas(w, 140.).aria_label(&label).paint(|p| {
                    let x = w * 0.5;
                    let red = if hot {
                        Color::hex(0xf13c42)
                    } else {
                        Color::hex(0xe54b42)
                    };
                    let light = Color::hex(0xffffff);
                    let rect = |x, y, w, h| Rect { x, y, w, h };
                    if !eating && phase != Phase::Exit {
                        let font = Font::ui(13.).bold();
                        let tw = p.measure(font, &label);
                        let y = 5. + if hot { 2. * pulse } else { 0. };
                        p.text(
                            font,
                            (x - tw / 2., y + 1.),
                            &label,
                            Color::hex(0).alpha(0.19),
                        );
                        p.text(font, (x - tw / 2., y), &label, if hot { red } else { ink });
                    }
                    let k = scale;
                    let y = 81. + squash * 5.;
                    let bw = 42. * k + 4. * squash;
                    let bh = 40. * k - 6. * squash;
                    // Coral bucket with white slots, separate pivoting lid and a
                    // round minus badge. No system recycle glyph or panel chrome.
                    p.rounded(rect(x - bw / 2., y - 14. * k, bw, bh), 8., red);
                    for dx in [-10., 0., 10.] {
                        p.rounded(
                            rect(
                                x + (dx - 1.5) * k,
                                y - 7. * k,
                                3. * k,
                                23. * k - 4. * squash,
                            ),
                            1.5,
                            light.alpha(0.82),
                        );
                    }
                    let pivot = (x + 22. * k, y - 20. * k);
                    let point = |dx: f32, dy: f32| {
                        (
                            pivot.0 + k * (dx * 0.94 - dy * lid * 0.38),
                            pivot.1 + k * (dy + dx * lid * 0.36),
                        )
                    };
                    p.line(point(-49., 0.), point(3., 0.), 6. * k, red);
                    p.line(point(-31., -5.), point(-15., -5.), 5. * k, red);
                    p.rounded(
                        rect(x + 7. * k, y + 5. * k, 27. * k, 27. * k),
                        14. * k,
                        paper,
                    );
                    p.rounded(
                        rect(x + 9. * k, y + 7. * k, 23. * k, 23. * k),
                        12. * k,
                        Color::hex(0x99243b),
                    );
                    p.rounded(rect(x + 14. * k, y + 16.5 * k, 13. * k, 4. * k), 2., light);
                });
            });
        if hot || (eating && t < 0.52) {
            let progress = if eating { t / 0.52 } else { 0. };
            let side = 29. * (1. - progress) + 1.;
            ui.overlay(Place::At(
                cx - side / 2.,
                cy - 39. + progress * 40. - side / 2.,
            ))
            .w(side)
            .h(side)
            .opacity(1. - progress)
            .children(|ui| {
                if let Some(bitmap) = &self.picture {
                    ui.image(bitmap).size(side, side);
                } else if let Some(icon) = self.fallback {
                    ui.icon(icon).size(side);
                }
            });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_square_is_a_target() {
        for size in [(1920., 1032.), (5120., 1440.), (800., 540.)] {
            let (x, y) = center(size);
            assert!(hit(size, Some((x, y))));
            assert!(!hit(size, Some((x + 45., y))));
            assert!(!hit(size, Some((x, y - 62.))));
            assert!(!hit(size, None));
        }
    }
}
