//! GPUI overflow masks are rectangular. Intersect circular button ripples before
//! painting so a press cannot fill the corners outside the button silhouette.
use gpui_kit::*;

pub(super) fn paint(
    bounds: Bounds<Pixels>,
    origin: Point<Pixels>,
    radius: f32,
    scale: f32,
    color: Hsla,
    window: &mut Window,
) {
    let center = bounds.center();
    let origin = bounds.origin + origin;
    let button_radius = f32::from(bounds.size.width.min(bounds.size.height)) * scale / 2.;
    let dx = f32::from(origin.x - center.x);
    let dy = f32::from(origin.y - center.y);
    let distance = dx.hypot(dy);
    if radius <= 0. || button_radius <= 0. || distance >= radius + button_radius {
        return;
    }
    // Containment includes the concentric case, avoiding division by zero.
    if distance + radius <= button_radius || distance + button_radius <= radius {
        let (center, radius) = if radius < button_radius {
            (origin, radius)
        } else {
            (center, button_radius)
        };
        window.paint_quad(
            fill(
                Bounds::new(
                    center - point(px(radius), px(radius)),
                    size(px(radius * 2.), px(radius * 2.)),
                ),
                color,
            )
            .corner_radii(px(radius)),
        );
        return;
    }
    let angle = dy.atan2(dx);
    let alpha = ((distance * distance + button_radius * button_radius - radius * radius)
        / (2. * distance * button_radius))
        .clamp(-1., 1.)
        .acos();
    let beta = ((distance * distance + radius * radius - button_radius * button_radius)
        / (2. * distance * radius))
        .clamp(-1., 1.)
        .acos();
    let at = |angle: f32| {
        center
            + point(
                px(button_radius * angle.cos()),
                px(button_radius * angle.sin()),
            )
    };
    let start = at(angle - alpha);
    let end = at(angle + alpha);
    let mut path = PathBuilder::fill();
    path.move_to(start);
    path.arc_to(
        point(px(button_radius), px(button_radius)),
        px(0.),
        alpha > std::f32::consts::FRAC_PI_2,
        true,
        end,
    );
    path.arc_to(
        point(px(radius), px(radius)),
        px(0.),
        beta > std::f32::consts::FRAC_PI_2,
        true,
        start,
    );
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
