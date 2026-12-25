//! Plot the two metrics on the same percentage and monotonic time axes.
use crate::{
    design::*,
    monitor::{History, Metric},
    palette::Ink,
};
use gpui_kit::{prelude::*, *};

pub fn plot(history: &History, now: u64, minutes: u8, ink: Ink, dense: bool) -> Div {
    let cpu = history.series(now, Metric::Cpu);
    let memory = history.series(now, Metric::Memory);
    let unavailable = !cpu
        .iter()
        .chain(&memory)
        .flatten()
        .any(|&(x, _)| (1. - x) * 5. <= f64::from(minutes) + 1e-6);
    let mut scale = col()
        .w(dp(if dense { 30. } else { 44. }))
        .h_full()
        .justify_between()
        .items_end();
    for label in if dense {
        &["100%", "50%", "0%"][..]
    } else {
        &["100%", "75%", "50%", "25%", "0%"][..]
    } {
        scale = scale.child(text(*label, if dense { 10. } else { 12. }, ink.quiet));
    }
    let axis = if dense { 2 } else { 4 };
    let canvas = canvas(
        move |_, _, _| {},
        move |rect, _, window, _| {
            let w = rect.size.width.as_f32();
            let h = rect.size.height.as_f32();
            let factor = ui_factor(window);
            let unit = |v| px(v * factor);
            let map = |x: f32, y: f32| rect.origin + point(px(x * w), px(y * h));
            for i in 0..=axis {
                window.paint_quad(fill(
                    Bounds::new(map(0., i as f32 / axis as f32), size(px(w), px(1.))),
                    rgb(ink.divider),
                ));
            }
            for (series, tint, square) in [(&memory, ink.memory, true), (&cpu, ink.accent, false)] {
                for segment in series {
                    let vertices: Vec<_> = segment
                        .iter()
                        .filter_map(|&(u, v)| {
                            let x = 1. - (1. - u) * 5. / f64::from(minutes);
                            (x >= -0.00001).then(|| map(x.max(0.) as f32, 1. - v as f32 / 100.))
                        })
                        .collect();
                    let (Some(&first), Some(&last)) = (vertices.first(), vertices.last()) else {
                        continue;
                    };
                    if vertices.len() > 1 {
                        let mut line = PathBuilder::stroke(unit(if dense { 1.75 } else { 2.25 }));
                        let mut area = PathBuilder::fill();
                        let bottom = rect.bottom();
                        area.move_to(point(first.x, bottom));
                        line.move_to(first);
                        for (index, &pt) in vertices.iter().enumerate() {
                            if index > 0 {
                                line.line_to(pt);
                            }
                            area.line_to(pt);
                        }
                        area.line_to(point(last.x, bottom));
                        area.close();
                        if !square && let Ok(fill) = area.build() {
                            window.paint_path(fill, rgba((tint << 8) | 16));
                        }
                        if let Ok(path) = line.build() {
                            window.paint_path(path, rgb(tint));
                        }
                    }
                    if square {
                        // Keep the memory line distinguishable even in grayscale.
                        for &pt in vertices
                            .iter()
                            .rev()
                            .step_by(if minutes == 1 { 3 } else { 10 })
                            .skip(1)
                        {
                            window.paint_quad(fill(
                                Bounds::centered_at(pt, size(unit(5.), unit(5.))),
                                rgb(tint),
                            ));
                        }
                    }
                    let dot = Bounds::centered_at(last, size(unit(7.), unit(7.)));
                    window.paint_quad(quad(
                        dot,
                        unit(if square { 1.5 } else { 4. }),
                        rgb(tint),
                        px(1.),
                        rgb(ink.surface),
                        Default::default(),
                    ));
                }
            }
        },
    )
    .size_full();
    let mut timeline = row()
        .justify_between()
        .ml(dp(if dense { 38. } else { 56. }));
    for i in (0..=minutes).rev() {
        if dense && i != 0 && i != minutes {
            continue;
        }
        let label = match i {
            0 => "现在".into(),
            _ => format!("{i} 分钟前"),
        };
        timeline = timeline.child(text(label, if dense { 11. } else { 12. }, ink.quiet));
    }
    col()
        .flex_1()
        .min_h_0()
        .gap(dp(5.))
        .child(
            row()
                .flex_1()
                .min_h_0()
                .gap(dp(if dense { 8. } else { 12. }))
                .child(scale)
                .child(
                    col()
                        .flex_1()
                        .relative()
                        .h_full()
                        .py(dp(9.))
                        .child(canvas)
                        .when(unavailable, |e| {
                            e.child(
                                row().absolute().inset_0().justify_center().child(
                                    text("等待有效读数", 13., ink.quiet)
                                        .bg(rgb(ink.surface))
                                        .px(dp(12.)),
                                ),
                            )
                        }),
                ),
        )
        .child(timeline)
}
