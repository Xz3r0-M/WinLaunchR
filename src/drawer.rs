//! Edge activation and panel travel are independent of both layout and drag ownership.
use std::time::{Duration, Instant};
const DWELL: Duration = Duration::from_millis(130);
const TRAVEL: Duration = Duration::from_millis(145);
const SHADOW_CLOSED_ALPHA: f32 = 0.10;
const SHADOW_OPEN_ALPHA: f32 = 0.44;
const SHADOW_BLUR: f32 = 9.;
const SHADOW_OFFSET: f32 = 3.;

/// Short edge shadow: subdued while folded, stronger while open.
pub fn shadow(progress: f32, inward: (f32, f32)) -> cpui::BoxShadow {
    let openness = progress.clamp(0., 1.);
    let alpha = SHADOW_CLOSED_ALPHA + (SHADOW_OPEN_ALPHA - SHADOW_CLOSED_ALPHA) * openness;
    let offset = (inward.0 * SHADOW_OFFSET, inward.1 * SHADOW_OFFSET);
    cpui::BoxShadow::new(SHADOW_BLUR, cpui::Color::hex(0x000000).alpha(alpha))
        .offset(offset.0, offset.1)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Edge {
    Left,
    Right,
    Top,
}
impl Edge {
    pub const ALL: [Self; 3] = [Self::Top, Self::Left, Self::Right];

    // Persisted drawer order, independent of visual order.
    pub fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Top => 2,
        }
    }

    pub fn side(self) -> cpui::Side {
        match self {
            Self::Left => cpui::Side::Left,
            Self::Right => cpui::Side::Right,
            Self::Top => cpui::Side::Top,
        }
    }

    pub fn contains(self, w: f32, h: f32, x: f32, y: f32) -> bool {
        let strip = 6_f32.min(w * 0.5);
        x >= 0.
            && x < w
            && y >= 0.
            && y < h
            && match self {
                Self::Left => x < strip,
                Self::Right => x >= w - strip,
                // Preserve the existing left/right gestures at the upper corners.
                Self::Top => y < 6. && x >= strip && x < w - strip,
            }
    }
}

#[derive(Default)]
pub struct Drawer {
    edge_since: Option<Instant>,
    blocked: bool,
    entered: bool,
    motion: Option<(Instant, bool)>,
    visible: bool,
}
impl Drawer {
    // Never require a sample on the boundary itself. Once inside, *any*
    // subsequent sample outside (including a missing pointer) ends the visit.
    pub fn leave(&mut self, inside: bool, carrying: bool) -> bool {
        self.entered |= inside || carrying;
        self.entered && !inside
    }
    pub fn reset(&mut self) {
        self.entered = false;
        self.edge_since = None;
        self.blocked = true;
    }
    fn edge(&mut self, now: Instant, in_strip: bool, allowed: bool) -> bool {
        if !in_strip {
            self.blocked = false;
            self.edge_since = None;
            return false;
        }
        if !allowed || self.blocked {
            self.blocked = true;
            self.edge_since = None;
            return false;
        }
        let since = *self.edge_since.get_or_insert(now);
        if now.duration_since(since) < DWELL {
            return false;
        }
        self.reset();
        self.entered = true;
        true
    }
    pub fn track_edges(ui: &mut cpui::Ui<'_>, width: f32, height: f32) {
        const STRIP: f32 = 8.;
        // These transparent hit areas keep CPUI producing frames while the pointer
        // traverses otherwise empty edge space. The normal coordinate check below
        // still decides whether the dwell timer is active.
        for (tag, edge) in Edge::ALL.into_iter().enumerate() {
            let (w, h) = match edge {
                Edge::Top => (width, STRIP.min(height)),
                Edge::Left | Edge::Right => (STRIP.min(width * 0.5), height),
            };
            ui.overlay(cpui::Place::Edge(edge.side()))
                .w(w)
                .h(h)
                .children(|ui| {
                    ui.custom_area(tag as u32, cpui::Sizing::FILL, cpui::Sizing::FILL)
                        .track_pointer();
                });
        }
    }

    pub fn trigger(
        &mut self,
        ui: &mut cpui::Ui<'_>,
        edge: Edge,
        allowed: bool,
        pointer: Option<(f32, f32)>,
        carrying: bool,
    ) -> bool {
        let (w, h) = ui.window_size();
        let now = Instant::now();
        let strip = pointer.is_some_and(|(x, y)| edge.contains(w, h, x, y));
        let show = self.edge(
            now,
            strip,
            allowed
                && !ui.input().released
                && (carrying || (!ui.input().down && !ui.is_dragging())),
        );
        if let Some(since) = self.edge_since {
            ui.request_repaint_after(DWELL.saturating_sub(now.duration_since(since)));
        }
        show
    }
    pub fn fraction(&mut self, ui: &mut cpui::Ui<'_>, open: bool) -> f32 {
        let now = Instant::now();
        if open != self.visible {
            self.visible = open;
            let reverse = self.motion.map_or(Duration::ZERO, |(start, _)| {
                TRAVEL.saturating_sub(now.duration_since(start))
            });
            self.motion = Some((now - reverse, open));
            if !open {
                self.reset();
            }
        }
        if let Some((start, opening)) = self.motion {
            let t = now.duration_since(start).as_secs_f32() / TRAVEL.as_secs_f32();
            if t < 1. {
                ui.request_repaint_after(Duration::from_millis(12));
                let smooth = t * t * (3. - 2. * t);
                return if opening { smooth } else { 1. - smooth };
            }
            self.motion = None;
        }
        if open { 1. } else { 0. }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_exit_and_button_approach() {
        let mut d = Drawer::default();
        assert!(!d.leave(false, false));
        assert!(!d.leave(true, false));
        assert!(d.leave(false, false));
        d.reset();
        assert!(d.leave(false, true));
    }
    #[test]
    fn side_strips_are_inside_the_window_and_do_not_overlap() {
        let (w, h) = (800., 540.);
        assert!(Edge::Left.contains(w, h, 0., 0.));
        assert!(Edge::Left.contains(w, h, 0., h - 0.5));
        assert!(!Edge::Left.contains(w, h, 6., 100.));
        assert!(!Edge::Left.contains(w, h, -1., 100.));
        assert!(Edge::Right.contains(w, h, w - 6., 100.));
        assert!(!Edge::Right.contains(w, h, w - 6.5, 100.));
        assert!(!Edge::Right.contains(w, h, w, 100.));
        assert!(!Edge::Right.contains(w, h, w - 1., h));
        assert!(!Edge::Left.contains(8., h, 4., 100.));
        assert!(Edge::Right.contains(8., h, 4., 100.));
    }
    #[test]
    fn top_strip_excludes_both_side_corners() {
        let (w, h) = (800., 540.);
        for (x, y, expected) in [
            (1., 1., Some(Edge::Left)),
            (w - 1., 1., Some(Edge::Right)),
            (6., 1., Some(Edge::Top)),
            (w - 6., 1., Some(Edge::Right)),
            (w / 2., 6., None),
            (w / 2., -1., None),
        ] {
            let count = Edge::ALL
                .into_iter()
                .filter(|edge| edge.contains(w, h, x, y))
                .count();
            assert_eq!(count, usize::from(expected.is_some()));
            if let Some(edge) = expected {
                assert!(edge.contains(w, h, x, y));
            }
        }
    }

    #[test]
    fn shadow_stays_compact_and_strengthens_when_open() {
        let folded = shadow(0., (1., 0.));
        let expanded = shadow(1., (1., 0.));
        assert_ne!(folded, expanded);
        assert_eq!(shadow(-1., (1., 0.)), folded);
        assert_eq!(shadow(2., (1., 0.)), expanded);
    }

    #[test]
    fn edge_does_not_reopen_while_carrying() {
        let mut d = Drawer::default();
        let now = Instant::now();
        assert!(!d.edge(now, true, true));
        assert!(d.edge(now + DWELL, true, true));
        d.reset();
        assert!(!d.edge(now, true, false));
        assert!(!d.edge(now + DWELL, true, true));
        assert!(!d.edge(now, false, true));
        assert!(!d.edge(now, true, true));
        assert!(d.edge(now + DWELL, true, true));
    }
}
