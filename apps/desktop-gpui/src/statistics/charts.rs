//! Native vector charts; no raster page layers or renderer-specific DOM.
use crate::controls::tint;
use gpui_kit::*;

pub fn hourly(counts: [u64; 24], ink: u32, panel: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let max = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
            let points: Vec<_> = counts
                .iter()
                .enumerate()
                .map(|(h, count)| (h as f32 / 23. * 240., 120. - *count as f32 / max * 104.))
                .collect();
            let point_at = |x: f32, y: f32| {
                point(
                    bounds.left() + bounds.size.width * x / 240.,
                    bounds.top() + bounds.size.height * y / 128.,
                )
            };
            for fill in [true, false] {
                let mut path = if fill {
                    PathBuilder::fill()
                } else {
                    PathBuilder::stroke(px(2.))
                };
                path.move_to(point_at(points[0].0, points[0].1));
                for i in 0_usize..23 {
                    let a = points[i.saturating_sub(1)];
                    let b = points[i];
                    let c = points[i + 1];
                    let d = points[(i + 2).min(23)];
                    path.cubic_bezier_to(
                        point_at(c.0, c.1),
                        point_at(
                            b.0 + (c.0 - a.0) / 6.,
                            (b.1 + (c.1 - a.1) / 6.).clamp(8., 120.),
                        ),
                        point_at(
                            c.0 - (d.0 - b.0) / 6.,
                            (c.1 - (d.1 - b.1) / 6.).clamp(8., 120.),
                        ),
                    );
                }
                if fill {
                    path.line_to(point_at(240., 124.));
                    path.line_to(point_at(0., 124.));
                    path.close();
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, tint(ink, if fill { 0.08 } else { 1. }));
                }
            }
            if let Some((hour, _)) = counts
                .iter()
                .enumerate()
                .max_by_key(|(hour, count)| (**count, std::cmp::Reverse(*hour)))
            {
                let center = point_at(points[hour].0, points[hour].1);
                window.paint_quad(
                    fill(
                        Bounds::new(center - point(px(6.), px(6.)), size(px(12.), px(12.))),
                        rgb(panel),
                    )
                    .corner_radii(px(6.)),
                );
                window.paint_quad(
                    fill(
                        Bounds::new(center - point(px(4.), px(4.)), size(px(8.), px(8.))),
                        rgb(ink),
                    )
                    .corner_radii(px(4.)),
                );
            }
        },
    )
    .size_full()
}

pub fn donut(counts: Vec<u64>, ink: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let total = counts.iter().sum::<u64>().max(1) as f32;
            let small = counts.iter().filter(|v| **v as f32 / total < 0.025).count() as f32;
            let flexible: f32 = counts
                .iter()
                .map(|v| *v as f32 / total)
                .filter(|v| *v >= 0.025)
                .sum();
            let mut offset = 0.;
            for (index, count) in counts.iter().enumerate() {
                let fraction = *count as f32 / total;
                let fraction = if fraction < 0.025 {
                    0.025
                } else {
                    fraction * (1. - small * 0.025) / flexible
                };
                let tau = std::f32::consts::TAU;
                let start = offset * tau + 1. / 46.;
                let end = (offset + fraction) * tau - 1. / 46.;
                let corner = 2.5_f32.min((end - start) * 38. * 0.45);
                let point_at = |r: f32, a: f32| {
                    point(
                        bounds.left() + px(64. + r * a.sin()),
                        bounds.top() + px(64. - r * a.cos()),
                    )
                };
                let mut path = PathBuilder::fill();
                path.move_to(point_at(54., start + corner / 54.));
                path.arc_to(
                    point(px(54.), px(54.)),
                    px(0.),
                    end - start - 2. * corner / 54. > std::f32::consts::PI,
                    true,
                    point_at(54., end - corner / 54.),
                );
                path.curve_to(point_at(54. - corner, end), point_at(54., end));
                path.line_to(point_at(38. + corner, end));
                path.curve_to(point_at(38., end - corner / 38.), point_at(38., end));
                path.arc_to(
                    point(px(38.), px(38.)),
                    px(0.),
                    end - start - 2. * corner / 38. > std::f32::consts::PI,
                    false,
                    point_at(38., start + corner / 38.),
                );
                path.curve_to(point_at(38. + corner, start), point_at(38., start));
                path.line_to(point_at(54. - corner, start));
                path.curve_to(point_at(54., start + corner / 54.), point_at(54., start));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, tint(ink, (0.92 - index as f32 * 0.14).max(0.24)));
                }
                offset += fraction;
            }
        },
    )
    .size(px(128.))
}
