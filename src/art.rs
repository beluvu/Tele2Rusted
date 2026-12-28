use eframe::egui::*;
pub const INK: Color32 = Color32::from_rgb(9, 9, 9);
pub const MILK: Color32 = Color32::from_rgb(245, 239, 228);
pub const SIDE: Color32 = Color32::from_rgb(243, 237, 226);
pub const ORANGE: Color32 = Color32::from_rgb(221, 127, 66);
pub const SUB: Color32 = Color32::from_rgb(105, 92, 79);
pub const LINE: Color32 = Color32::from_rgb(227, 216, 199);
pub const PAPER: Color32 = Color32::from_rgb(255, 253, 248);
pub const TINT: Color32 = Color32::from_rgb(250, 226, 202);
pub const RUST: Color32 = Color32::from_rgb(157, 69, 21);
pub const GREEN: Color32 = Color32::from_rgb(36, 113, 80);
pub fn box_at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
pub fn card(p: &Painter, r: Rect, rad: u8, color: Color32) {
    p.rect(r, rad, color, Stroke::new(1.0f32, LINE), StrokeKind::Inside);
}
pub fn font(sz: f32, bold: bool) -> FontId {
    FontId::new(
        sz,
        if bold {
            FontFamily::Name("Strong".into())
        } else {
            FontFamily::Proportional
        },
    )
}
pub fn txt(
    p: &Painter,
    x: f32,
    y: f32,
    text: impl AsRef<str>,
    sz: f32,
    bold: bool,
    color: Color32,
) -> Rect {
    p.text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        text.as_ref(),
        font(sz, bold),
        color,
    )
}
pub fn plane(p: &Painter, o: Pos2, r: f32, color: Color32) {
    p.circle_filled(o, r, color);
    let q = |x: f32, y: f32| o + vec2(x * r / 100., y * r / 100.);
    let poly = |v: Vec<Pos2>| {
        p.add(Shape::convex_polygon(v, Color32::WHITE, Stroke::NONE));
    };
    poly(vec![
        q(-69., -2.),
        q(-65., -7.),
        q(52., -54.),
        q(58., -53.),
        q(57., -46.),
        q(-29., 11.),
        q(-60., 2.),
    ]);
    poly(vec![
        q(-16., 19.),
        q(49., -42.),
        q(58., -51.),
        q(40., 54.),
        q(34., 59.),
        q(28., 57.),
        q(-15., 26.),
    ]);
    poly(vec![q(15., -32.), q(54., -53.), q(51., -32.), q(30., -29.)]);
}
pub fn glyph(p: &Painter, c: Pos2, kind: usize, col: Color32) {
    let q = |x: f32, y: f32| c + vec2(x, y);
    let s = Stroke::new(1.7f32, col);
    let path = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|(x, y)| q(*x, *y)).collect(), s));
    };
    let rect = |x, y, w, h| {
        p.rect_stroke(box_at(c.x + x, c.y + y, w, h), 3, s, StrokeKind::Middle);
    };
    match kind {
        0 => path(&[
            (-9., -1.),
            (0., -9.),
            (9., -1.),
            (8., -1.),
            (8., 8.),
            (2., 8.),
            (2., 2.),
            (-2., 2.),
            (-2., 8.),
            (-8., 8.),
            (-8., -1.),
            (-9., -1.),
        ]),
        1 => {
            rect(-10., 0., 20., 8.);
            path(&[(-10., 2.), (-7., -7.), (7., -7.), (10., 2.)]);
            path(&[(3., 4.), (7., 4.)])
        }
        2 => {
            p.circle_stroke(c, 8., s);
            path(&[(-10., -9.), (-10., -3.), (-4., -3.)]);
            path(&[(10., 9.), (10., 3.), (4., 3.)])
        }
        3 => {
            p.circle_stroke(c, 9., s);
            path(&[(0., -6.), (0., 0.), (4., 3.)])
        }
        4 => {
            for (y, x) in [(-6., -3.), (0., 4.), (6., -4.)] {
                path(&[(-9., y), (x - 2., y)]);
                path(&[(x + 2., y), (9., y)]);
                p.circle_stroke(q(x, y), 2., s);
            }
        }
        5 => {
            p.circle_stroke(c, 9., s);
            p.circle_filled(q(0., -4.), 1.2, col);
            path(&[(0., -1.), (0., 5.)])
        }
        6 => {
            path(&[
                (0., -10.),
                (8., -7.),
                (8., 0.),
                (6., 5.),
                (0., 10.),
                (-6., 5.),
                (-8., 0.),
                (-8., -7.),
                (0., -10.),
            ]);
            path(&[(-4., 0.), (-1., 3.), (4., -3.)]);
        }
        7 => {
            rect(-8., -1., 16., 11.);
            p.add(Shape::line(
                (0..=16)
                    .map(|i| {
                        let a = std::f32::consts::PI * i as f32 / 16.;
                        q(5. * a.cos(), -1. - 7. * a.sin())
                    })
                    .collect(),
                s,
            ));
            path(&[(0., 3.), (0., 6.)])
        }
        8 => path(&[(-7., 0.), (-2., 5.), (8., -6.)]),
        _ => path(&[(-3., -5.), (3., 0.), (-3., 5.)]),
    }
}
pub fn hero(p: &Painter, r: Rect) {
    let p = p.with_clip_rect(r.shrink(1.));
    let o = pos2(r.right() - 122., r.center().y);
    let small = r.width() < 735.;
    let scale = if small { 0.78 } else { 1. };
    let o = if small { o + vec2(23., 0.) } else { o };
    let q = |x: f32, y: f32| o + vec2(x, y) * scale;
    for i in 0..15 {
        let a = i as f32;
        let pts = (0..100)
            .map(|j| {
                let x = j as f32 * 4. - 245.;
                q(
                    x,
                    67. + a * 5. - (x + 90.) * 0.26 + 15. * (x / 50. + a * 0.1).sin(),
                )
            })
            .collect();
        p.add(Shape::line(
            pts,
            Stroke::new(1.0f32, Color32::from_rgb(237, 201, 163)),
        ));
    }
    let oval = |x, y, w, h, color| {
        p.add(Shape::ellipse_filled(q(x, y), vec2(w, h) * scale, color));
    };
    oval(0., 78., 90., 13., Color32::from_rgb(239, 217, 188));
    for i in 0..3 {
        let y = 45. - i as f32 * 24.;
        let edge = Color32::from_rgb(169, 79, 31);
        oval(0., y + 17., 69., 21., edge);
        p.rect_filled(Rect::from_two_pos(q(-69., y), q(69., y + 17.)), 0, edge);
        for j in -68..69 {
            let x = j as f32;
            let h = (1. - (x / 69.).powi(2)).sqrt() * 21.;
            let l = (0.5 + 0.5 * (x / 41. + 0.65).cos()) * 0.92;
            p.line_segment(
                [q(x, y + h - 1.), q(x, y + h + 15.)],
                Stroke::new(
                    1.6 * scale,
                    Color32::from_rgb(
                        (177. + 69. * l) as u8,
                        (81. + 75. * l) as u8,
                        (28. + 59. * l) as u8,
                    ),
                ),
            );
        }
        oval(0., y, 69., 21., Color32::from_rgb(255, 194, 136));
        oval(0., y, 66., 19., ORANGE);
        p.circle_filled(q(-38., y + 24.), 2.2, PAPER);
    }
    plane(&p, q(18., -45.), 46. * scale, INK);
    for (x, y, z) in [(-74., -57., 6.), (84., -20., 4.), (-92., -27., 3.)] {
        p.line_segment([q(x - z, y), q(x + z, y)], Stroke::new(2.0f32, ORANGE));
        p.line_segment([q(x, y - z), q(x, y + z)], Stroke::new(2.0f32, ORANGE));
    }
}
pub fn button(ui: &mut Ui, r: Rect, label: &str, primary: bool, enabled: bool) -> bool {
    let resp = ui.interact(
        r,
        ui.id().with((label, r.min.x.to_bits(), r.min.y.to_bits())),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hot = enabled && (resp.hovered() || resp.has_focus());
    let bg = if !enabled {
        SIDE
    } else if primary {
        if hot {
            Color32::from_rgb(249, 150, 84)
        } else {
            ORANGE
        }
    } else if hot {
        TINT
    } else {
        PAPER
    };
    let p = ui.painter();
    p.rect(
        r,
        11,
        bg,
        Stroke::new(
            1.0f32,
            if hot {
                RUST
            } else if primary && enabled {
                ORANGE
            } else {
                LINE
            },
        ),
        StrokeKind::Inside,
    );
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        label,
        font(15., true),
        if enabled { INK } else { SUB },
    );
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
    } else {
        false
    }
}
pub fn install(ctx: &Context) {
    let mut defs = FontDefinitions::default();
    let local = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join("Microsoft/Windows/Fonts");
    for (name, family, style, win) in [
        (
            "regular",
            FontFamily::Proportional,
            "Regular",
            "segoeui.ttf",
        ),
        (
            "bold",
            FontFamily::Name("Strong".into()),
            "Semibold",
            "seguisb.ttf",
        ),
    ] {
        let mut names = defs.families[&FontFamily::Proportional].clone();
        let system = std::path::Path::new("C:/Windows/Fonts");
        let mut candidates = vec![];
        for dir in [local.as_path(), system] {
            for prefix in [
                "SF-Pro-Text-",
                "SFProText-",
                "SF-Pro-Display-",
                "SFProDisplay-",
                "SFPro-",
            ] {
                for ext in ["otf", "ttf"] {
                    candidates.push(dir.join(format!("{prefix}{style}.{ext}")))
                }
            }
        }
        candidates.push(system.join(win));
        if let Some(data) = candidates.iter().find_map(|f| std::fs::read(f).ok()) {
            defs.font_data
                .insert(name.into(), FontData::from_owned(data).into());
            names.insert(0, name.into());
        }
        defs.families.insert(family, names);
    }
    ctx.set_fonts(defs);
    let mut v = Visuals::light();
    v.selection.bg_fill = TINT;
    v.selection.stroke = Stroke::new(1.0f32, INK);
    v.override_text_color = Some(INK);
    v.hyperlink_color = RUST;
    v.extreme_bg_color = PAPER;
    ctx.set_visuals(v);
}
pub fn app_icon() -> IconData {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for j in 0..64 {
        for i in 0..64 {
            let x = (i as f32 - 31.5) / 32.;
            let y = (j as f32 - 31.5) / 32.;
            let inside = x * x + y * y < 1.;
            let top = y > -0.42 * x - 0.31 && y < -0.66 * x - 0.08 && y < 0.24 * x + 0.18;
            let wing = y > -0.94 * x + 0.04 && y < 0.71 * x + 0.35 && x < 0.49 - y * 0.18;
            let pixel = if !inside {
                [0, 0, 0, 0]
            } else if top || wing {
                [255, 255, 255, 255]
            } else {
                ORANGE.to_array()
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    IconData {
        width: 64,
        height: 64,
        rgba,
    }
}
