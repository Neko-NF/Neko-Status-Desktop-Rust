//! Bell paths and ring/slide recipes adapted from PulsoIcon Core 7.0.0.
//! https://github.com/CityPulso/PulsoIcon-Package/tree/5179997995a71c227167196116367ece7c078b7e/packages/core/src
//! Keep assets/icons/PulsoIcon-LICENSE.txt with the app (CityPulso and Lucide).
use crate::design::{dp, ui_factor};
use gpui::{Div, Transformation, div, point, prelude::*, px, radians, rgb, size, svg};
use gpui_kit as gpui;
use std::time::Instant;

const CLAPPER: &[u8] = include_bytes!("../assets/icons/bell-clapper.svg");
const BODY: &[u8] = include_bytes!("../assets/icons/bell-body.svg");

// The time fraction is the x coordinate of the cubic, not its parameter.
fn ease(x: f32, [x1, y1, x2, y2]: [f32; 4]) -> f32 {
    if x <= 0.0 || x >= 1.0 {
        return x.clamp(0.0, 1.0);
    }
    let cubic = |t: f32, a, b| {
        let s = 1.0 - t;
        3.0 * s * t * (s * a + t * b) + t * t * t
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..18 {
        let t = (lo + hi) / 2.0;
        if cubic(t, x1, x2) < x {
            lo = t;
        } else {
            hi = t;
        }
    }
    cubic((lo + hi) / 2.0, y1, y2)
}

const EASE_IN_OUT: [f32; 4] = [0.42, 0.0, 0.58, 1.0];
const EASE_OUT: [f32; 4] = [0.0, 0.0, 0.58, 1.0];

fn keyframes(ms: f32, step: f32, values: &[f32]) -> f32 {
    let progress = (ms / step).clamp(0.0, (values.len() - 1) as f32);
    let i = (progress as usize).min(values.len() - 2);
    let weight = ease(progress - i as f32, EASE_IN_OUT);
    values[i] * (1.0 - weight) + values[i + 1] * weight
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Pose {
    degrees: f32,
    offset_x: f32,
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Ring(Instant, Pose),
    Return(Instant, Pose),
}

/// One instance per control. Hover and keyboard focus share a single trigger.
#[derive(Default)]
pub struct Bell {
    active: bool,
    stage: Stage,
    click: Option<Instant>,
}

impl Bell {
    pub fn set_active(&mut self, active: bool, now: Instant) {
        if self.active == active {
            return;
        }
        self.active = active;
        let pose = self.sample(now);
        if active {
            if !matches!(self.stage, Stage::Ring(..)) {
                self.stage = Stage::Ring(now, pose);
            }
        } else if pose == Pose::default() {
            self.stage = Stage::Idle;
        } else {
            self.stage = Stage::Return(now, pose);
        }
    }

    pub fn play(&mut self, now: Instant) {
        let pose = self.sample(now);
        if !matches!(self.stage, Stage::Ring(..)) {
            self.stage = Stage::Ring(now, pose);
        }
        // Neko's click feedback is separate from the unmodified hover recipe.
        if self
            .click
            .is_none_or(|start| now.duration_since(start).as_millis() >= 160)
        {
            self.click = Some(now);
        }
    }

    fn sample(&mut self, now: Instant) -> Pose {
        let elapsed = |start| now.duration_since(start).as_secs_f32() * 1000.0;
        match self.stage {
            Stage::Ring(start, from) if elapsed(start) < 700.0 => {
                let ms = elapsed(start);
                return Pose {
                    degrees: keyframes(ms, 140.0, &[from.degrees, -16.0, 13.6, -8.8, 4.8, 0.0]),
                    offset_x: keyframes(ms - 80.0, 250.0, &[from.offset_x, 1.5, 0.0]),
                };
            }
            Stage::Return(start, from) if elapsed(start) < 250.0 => {
                let weight = 1.0 - ease(elapsed(start) / 250.0, EASE_OUT);
                return Pose {
                    degrees: weight * from.degrees,
                    offset_x: weight * from.offset_x,
                };
            }
            _ => self.stage = Stage::Idle,
        }
        Pose::default()
    }

    fn frame(&mut self, now: Instant, still: bool) -> (Pose, f32, bool) {
        if still {
            self.stage = Stage::Idle;
            self.click = None;
        }
        let pose = self.sample(now);
        let mut pressure = 0.0;
        if let Some(start) = self.click {
            let ms = now.duration_since(start).as_secs_f32() * 1000.0;
            if ms < 160.0 {
                pressure = keyframes(ms, 80.0, &[0.0, 1.0, 0.0]);
            } else {
                self.click = None;
            }
        }
        let moving = !matches!(self.stage, Stage::Idle) || self.click.is_some();
        (pose, pressure, moving)
    }

    /// Request another frame only when the returned flag is true.
    pub fn render(&mut self, now: Instant, still: bool, color: u32, side: f32) -> (Div, bool) {
        let (pose, pressure, moving) = self.frame(now, still);
        let zoom = 1.0 - 0.08 * pressure;
        let unit = side / 24.0;
        let layer = |data: &[u8], pivot_y: f32, degrees: f32, dx: f32| {
            // GPUI rotates about the centre. Add (I - scale * R) * (pivot - centre)
            // in logical pixels to keep the node's own anchor fixed at every DPI.
            let angle = degrees.to_radians();
            let y = pivot_y - 12.0;
            let x_shift = dx + zoom * angle.sin() * y;
            let y_shift = (1.0 - zoom * angle.cos()) * y;
            let transform = Transformation::rotate(radians(angle))
                .with_scaling(size(zoom, zoom))
                .with_translation(point(px(unit * x_shift), px(unit * y_shift)))
                .with_alpha(1.0 - 0.14 * pressure);
            // Only two SVG byte sequences enter the atlas, even across repeated plays.
            svg()
                .data(data)
                .absolute()
                .inset_0()
                .size(px(side))
                .text_color(rgb(color))
                .with_transformation(transform)
        };
        let icon = div()
            .relative()
            .flex_none()
            .size(px(side))
            .child(layer(CLAPPER, 21.5, 0.0, pose.offset_x))
            .child(layer(BODY, 3.0, pose.degrees, 0.0));
        (icon, moving)
    }
}

// A single pulse follows the original SVG trace when a retry is accepted.
// The pulse signals an attempt only. Confirmation is always a separate receipt.
fn trace(ms: f32) -> (f32, f32) {
    const PATH: [(f32, f32, f32); 6] = [
        (0., 2., 13.),
        (55., 6., 13.),
        (145., 9., 4.),
        (275., 14., 20.),
        (355., 17., 13.),
        (420., 21., 13.),
    ];
    for [(from, x, y), (to, end_x, end_y)] in PATH.array_windows::<2>() {
        if ms <= *to {
            let t = ((ms - from) / (to - from)).clamp(0., 1.);
            return (x + t * (end_x - x), y + t * (end_y - y));
        }
    }
    (21., 13.)
}

pub fn activity(
    start: Option<Instant>,
    color: u32,
    line: u32,
    w: &mut gpui::Window,
    cx: &gpui::App,
) -> Div {
    let ms = start.map_or(421., |t| t.elapsed().as_secs_f32() * 1000.);
    let (x, y) = if ms < 420. && !cx.reduce_motion() && w.is_visible() {
        w.request_animation_frame();
        trace(ms)
    } else {
        (21., 13.)
    };
    let layer = |data: &[u8], color| {
        svg()
            .data(data)
            .absolute()
            .inset_0()
            .size(dp(24.))
            .text_color(rgb(color))
    };
    div()
        .size(dp(24.))
        .relative()
        .flex_none()
        .child(layer(
            include_bytes!("../assets/icons/activity-trace.svg"),
            line,
        ))
        .child(
            layer(include_bytes!("../assets/icons/activity-point.svg"), color).with_transformation(
                Transformation::translate(point(
                    px((x - 21.) * ui_factor(w)),
                    px((y - 13.) * ui_factor(w)),
                )),
            ),
        )
}

// Original two-layer lock. One short lift on verification and a damped
// closure on acceptance. Never animate the text or the hit target.
pub fn lock(
    start: Option<Instant>,
    closed: bool,
    color: u32,
    w: &mut gpui::Window,
    cx: &gpui::App,
) -> Div {
    let ms = start
        .map(|t| t.elapsed().as_secs_f32() * 1000.)
        .unwrap_or(600.);
    let motion = ms < 440. && !cx.reduce_motion() && w.is_visible();
    let dy = if motion {
        w.request_animation_frame();
        keyframes(
            ms,
            110.,
            if closed {
                &[-3., -1., 0.6, -0.2, 0.]
            } else {
                &[-3., -3.8, -3.4, -2.8, -3.]
            },
        )
    } else if closed {
        0.
    } else {
        -3.
    };
    let layer = |data: &[u8]| {
        svg()
            .data(data)
            .absolute()
            .inset_0()
            .size(dp(24.))
            .text_color(rgb(color))
    };
    div()
        .size(dp(24.))
        .relative()
        .flex_none()
        .child(
            layer(include_bytes!("../assets/icons/lock-shackle.svg")).with_transformation(
                Transformation::translate(point(px(0.), px(dy * ui_factor(w)))),
            ),
        )
        .child(layer(include_bytes!("../assets/icons/lock-body.svg")))
}

#[cfg(test)]
mod tests {
    use super::{Bell, Pose};
    use std::time::{Duration, Instant};

    #[test]
    fn retry_traces_each_vertex_then_settles() {
        for (ms, x, y) in [
            (0., 2., 13.),
            (55., 6., 13.),
            (145., 9., 4.),
            (275., 14., 20.),
            (355., 17., 13.),
            (420., 21., 13.),
            (500., 21., 13.),
        ] {
            assert_eq!(super::trace(ms), (x, y));
        }
    }

    #[test]
    fn ring_and_delayed_slide_are_independent() {
        let mut bell = Bell::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        bell.set_active(true, start);
        assert_eq!(bell.sample(at(80)).offset_x, 0.0);
        let first = bell.sample(at(140));
        assert_eq!(first.degrees, -16.0);
        assert!((first.offset_x - 0.178).abs() < 0.002);
        bell.set_active(true, at(180));
        let second = bell.sample(at(280));
        assert_eq!(second.degrees, 13.6);
        assert!((second.offset_x - 1.378).abs() < 0.002);
        assert_eq!(bell.sample(at(330)).offset_x, 1.5);
        assert_eq!(bell.sample(at(580)).offset_x, 0.0);
        assert_eq!(bell.frame(at(700), false), (Pose::default(), 0.0, false));
        bell.set_active(true, at(710));
        assert!(!bell.frame(at(720), false).2);
    }

    #[test]
    fn no_jump_on_interruption_or_reentry_and_no_hidden_replay() {
        let mut bell = Bell::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        bell.set_active(true, start);
        let mid = bell.sample(at(140));
        bell.set_active(false, at(140));
        assert_eq!(mid, bell.sample(at(140)));
        let returning = bell.sample(at(240));
        assert!(returning.degrees > mid.degrees && returning.degrees < 0.0);
        bell.set_active(true, at(240));
        assert_eq!(returning, bell.sample(at(240)));
        bell.set_active(false, at(300));
        assert!(!bell.frame(at(550), false).2);
        bell.play(at(600));
        assert_eq!(bell.frame(at(680), false).1, 1.0);
        assert_eq!(bell.frame(at(720), true), (Pose::default(), 0.0, false));
        assert!(!bell.frame(at(750), false).2);
    }
}
