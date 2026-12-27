//! A game draws in world units. The camera moves over the scene and
//! the same transform keeps the artwork and its agent bounds together.

use super::*;
use olo_kit::{Bounds, ContentMask, Hsla, Painter, PathBuilder, Pixels, Point, agent, size};

type Box2 = Bounds<Pixels>;

fn ink(rgb: u32) -> Hsla {
    style::c(((rgb << 8) | 255).to_be_bytes())
}

fn num(n: &Node, key: &str) -> f32 {
    n.props.get(key).and_then(Value::as_f64).unwrap_or_default().clamp(-1_000_000., 1_000_000.) as f32
}

struct Art<'a, 'p> {
    g: &'a mut Painter<'p>,
    ox: f32,
    oy: f32,
    sx: f32,
    sy: f32,
}

impl Art<'_, '_> {
    fn p(&self, x: f32, y: f32) -> Point<Pixels> {
        point(px(self.ox + x * self.sx), px(self.oy + y * self.sy))
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Box2 {
        let left = if self.sx < 0. { x + w } else { x };
        Bounds::new(self.p(left, y), size(px(w * self.sx.abs()), px(h * self.sy)))
    }
    fn block(&mut self, x: f32, y: f32, w: f32, h: f32, c: u32) {
        let b = self.rect(x, y, w, h);
        style::fill_rect(self.g, b, ink(c));
    }
    fn path(&mut self, c: u32, pts: &[(f32, f32)]) {
        let mut shape = PathBuilder::fill();
        for (i, &(x, y)) in pts.iter().enumerate() {
            let p = self.p(x, y);
            if i == 0 { shape.move_to(p) } else { shape.line_to(p) }
        }
        shape.close();
        if let Ok(path) = shape.build_for_frame() {
            self.g.paint_path(path, ink(c));
        }
    }
    fn line(&mut self, a: (f32, f32), b: (f32, f32), weight: f32, c: u32) {
        self.g.paint_segment(self.p(a.0, a.1), self.p(b.0, b.1), px(weight * self.sy), true, ink(c));
    }
    fn oval(&mut self, x: f32, y: f32, w: f32, h: f32, c: u32) {
        self.ellipse(x, y, w, h, c, 0.);
    }
    fn ellipse(&mut self, x: f32, y: f32, w: f32, h: f32, c: u32, weight: f32) {
        let mut path = if weight > 0. { PathBuilder::stroke(px(weight * self.sy)) } else { PathBuilder::fill() };
        let (u, v) = (w * 0.552285, h * 0.552285);
        path.move_to(self.p(x + w, y));
        for (a, b, t) in
            [((x + w, y + v), (x + u, y + h), (x, y + h)), ((x - u, y + h), (x - w, y + v), (x - w, y)), ((x - w, y - v), (x - u, y - h), (x, y - h)), ((x + u, y - h), (x + w, y - v), (x + w, y))]
        {
            path.cubic_bezier_to(self.p(t.0, t.1), self.p(a.0, a.1), self.p(b.0, b.1));
        }
        path.close();
        if let Ok(shape) = path.build_for_frame() {
            self.g.paint_path(shape, ink(c));
        }
    }

    fn landscape(&mut self, camera: f32) {
        let sky = self.rect(0., 0., 640., 360.);
        style::vgradient(self.g, sky, ink(0x4bbfec), ink(0xf6f4cf));
        self.oval(495., 77., 49., 49., 0xffedaf);
        self.oval(495., 77., 42., 42., 0xfff9d7);
        for (i, (base, y)) in [(72., 54.), (272., 117.), (540., 78.), (605., 135.)].into_iter().enumerate() {
            let x = (base + 65. - camera * 0.09).rem_euclid(770.) - 65.;
            let r = if i % 2 == 0 { 1. } else { 0.65 };
            for (dx, dy, rx, ry) in [(-19., 0., 18., 9.), (0., -6., 17., 15.), (18., -1., 18., 10.), (0., 4., 39., 6.)] {
                self.oval(x + dx * r, y + dy * r, rx * r, ry * r, 0xffffff);
            }
        }
        // Distant crests move more slowly than the foreground hills.
        for (speed, y, w, h, c, crest) in [(0.16, 210., 191., 49., 0x70c4c5, 0xc1e7d1), (0.32, 248., 156., 54., 0x479bab, 0x6ac6c1), (0.55, 290., 128., 44., 0xe6ae61, 0xffdb88)] {
            self.block(0., y, 640., 360. - y, c);
            for i in -1..=5 {
                let x = i as f32 * w - (camera * speed).rem_euclid(w);
                self.oval(x, y, w * 0.86, h, crest);
                self.oval(x - 8., y + 8., w * 0.86, h, c);
            }
        }
        // The low water line distinguishes a gap from the orange ledges.
        let water = self.rect(0., 324., 640., 36.);
        style::vgradient(self.g, water, ink(0x409ab3), ink(0x225678));
        self.block(0., 323., 640., 2., 0x92dbd0);
        for i in 0..24 {
            let x = (i as f32 * 37. - camera * 0.73).rem_euclid(670.) - 16.;
            self.block(x, 328. + (i * 7 % 19) as f32, 8. + (i % 3 * 4) as f32, 1.5, 0x75c6ce);
        }
    }

    fn ground(&mut self, w: f32, h: f32, shelf: bool) {
        let face = if shelf { 0xa3543c } else { 0xc87141 };
        self.block(0., 0., w, h, face);
        self.block(0., 2., w, (h - 5.).max(0.), 0xe99747);
        self.block(0., 2., w, 6., 0xffdd79);
        self.block(0., 0., w, 3., 0xfff5ac);
        for i in 0..((w / 24.).ceil() as usize).min(80) {
            let x = i as f32 * 24.;
            self.path(0xffc65e, &[(x, 8.), (x + 12., 13.), (x + 24., 8.)]);
            if !shelf {
                for j in 0..((h / 28.) as usize).min(14) {
                    let y = j as f32 * 28. + 19.;
                    let dx = (i * 79 + j * 13) % 14;
                    self.line((x + dx as f32 + 2., y), (x + dx as f32 + 7., y), 2., 0xd47b40);
                    self.block(x + dx as f32 + 9., y + 4., 2., 2., 0xffc062);
                }
            }
        }
    }
    fn sam(&mut self, frame: i64) {
        let outline = 0x543422;
        let coat = 0xffc64e;
        let gold = 0xe78e27;
        let cream = 0xffecaf;
        let (step, y, tail) = match frame {
            1 => (5., -1., -4.),
            2 => (-4., 0., 2.),
            3 => (7., -1., -1.),
            4 => (2., 4., 1.),
            5 => (0., 0., -6.),
            _ => (0., 0., 0.),
        };
        // Tail and far legs sit behind the body.
        let end = (2., 15. + tail);
        self.line((13., 24. + y), (6., 21. + tail), 6., outline);
        self.line((6., 21. + tail), end, 5., outline);
        self.line((13., 24. + y), (6., 21. + tail), 3.5, coat);
        self.line((6., 21. + tail), end, 2.5, cream);
        for (x, a, back) in [(18., step, true), (32., -step, true), (12., -step, false), (27., step, false)] {
            let paw = (
                x + a,
                if frame == 3 {
                    34.
                } else if a < 0. {
                    36.
                } else {
                    38.
                },
            );
            self.line((x, 26. + y), paw, 7., outline);
            self.oval(paw.0 + 1.5, paw.1, 4.7, 3.3, outline);
            self.line((x, 26. + y), paw, 4.5, if back { gold } else { coat });
            self.oval(paw.0 + 1.5, paw.1, 3.5, 2.1, if back { gold } else { cream });
        }
        self.oval(22., 24.5 + y, 16.5, 10., outline);
        self.oval(22., 24. + y, 15.3, 8.8, coat);
        self.oval(23., 29. + y, 9., 3.6, cream);
        self.oval(17., 18.6 + y, 6., 2., 0xffde78);
        self.line((28., 21. + y), (35., 25. + y), 5., 0x8f3823);
        self.line((28., 20.5 + y), (35., 24.5 + y), 3.2, 0xf34235);
        self.oval(34., 28. + y, 2.3, 2.5, 0x7c5223);
        self.oval(34., 27.6 + y, 1.6, 1.8, 0xffe15b);
        self.oval(36., 12. + y, 11.6, 11.7, outline);
        self.oval(36., 12. + y, 10.2, 10.4, coat);
        self.oval(36., 5.6 + y, 6., 2.4, 0xffdf81);
        self.oval(42.6, 17. + y, 8.8, 6., outline);
        self.oval(42.5, 16.9 + y, 7.7, 4.8, cream);
        self.oval(48.6, 14. + y, 3.1, 2.6, 0x362536);
        self.oval(47.5, 13.2 + y, 1., 0.6, 0xfff5e1);
        self.oval(39., 10. + y, 2.2, 2.8, 0x362536);
        self.oval(39.4, 9. + y, 0.85, 0.95, 0xffffff);
        self.line((42., 18.4 + y), (46., 19.5 + y), 1.3, outline);
        if frame != 4 {
            self.oval(44., 21. + y, 1.8, 2.5, 0xe45e6c);
        }
        let ear = if frame == 3 { (19., 9.) } else { (26., 17. + y) };
        self.line((29., 8. + y), ear, 11., outline);
        self.line((29., 8. + y), ear, 8.6, 0xc5772b);
        self.line((28., 7. + y), (ear.0 - 0.6, ear.1 - 1.), 4., 0xf39e35);
    }
    fn toaster(&mut self, frame: i64) {
        let dark = 0x343456;
        let lift = if frame % 2 == 0 { 0. } else { 8. };
        for x in [0., 52.] {
            let d = if x == 0. { 1. } else { -1. };
            for (i, y) in [12., 18., 24.].into_iter().enumerate() {
                let end = (x + d * (3. + i as f32 * 2.), y + lift);
                self.line((x + 16. * d, 24.), end, 7., dark);
                self.line((x + 16. * d, 24.), end, 5., 0xfffbdf);
            }
        }
        self.block(17., 6., 18., 10., 0x9b482b);
        self.oval(26., 6., 10., 5., 0xaf542d);
        self.oval(26., 7., 8., 4., 0xffd373);
        self.block(19., 7., 14., 6., 0xffdb80);
        for x in [17., 35.] {
            self.oval(x, 36., 3.6, 3.4, dark);
        }
        self.line((19., 23.), (33., 23.), 28., dark);
        self.line((19., 23.), (33., 23.), 24., 0xb2c8d7);
        self.line((18., 18.), (34., 18.), 10., 0xf2f6fa);
        self.line((17., 14.), (35., 14.), 2., dark);
        for x in [20., 32.] {
            self.oval(x, 23., 2., 2.5, dark);
        }
        self.line((17., 19.), (22., 21.), 1.6, dark);
        self.line((29., 21.), (34., 19.), 1.6, dark);
        self.line((23., 29.), (29., 29.), 1.8, dark);
    }
    fn draw(&mut self, image: &str, frame: i64, w: f32, h: f32) {
        match image {
            "sam" => self.sam(frame),
            "toaster" => self.toaster(frame),
            "dune" | "shelf" => self.ground(w, h, image == "shelf"),
            "ring" => {
                let width = [1., 0.76, 0.36, 0.76][frame.rem_euclid(4) as usize];
                for (rx, ry, color) in [(12., 12., 0x944410), (11., 11., 0xffce25), (9.8, 9.8, 0xffef72), (8.2, 8.2, 0xe38714)] {
                    self.ellipse(13., 13., rx * width, ry, color, if rx < 9. { 2.8 } else { 2. });
                }
                self.oval(9., 5., 2., 1.5, 0xffffff);
            }
            "spark" => self.path(0xfffff2, &[(11., 0.), (14., 8.), (22., 11.), (14., 14.), (11., 22.), (8., 14.), (0., 11.), (8., 8.)]),
            "toast" => {
                self.block(5., 7., 22., 23., 0x8a3d2d);
                self.oval(16., 9., 15., 8., 0x8a3d2d);
                self.block(7., 8., 18., 19., 0xffdf8a);
                self.oval(16., 9., 12., 6., 0xffdf8a);
                for x in [13., 19.] {
                    self.oval(x, 14., 4., 4., 0xe44356);
                }
                self.path(0xe44356, &[(9., 15.), (23., 15.), (16., 23.)]);
            }
            "flag" => {
                self.oval(7., 82., 7., 4., 0x654f51);
                self.line((7., 82.), (7., 4.), 4.5, 0x523c44);
                self.line((7., 80.), (7., 4.), 2., 0xffdd91);
                self.oval(7., 4., 4., 4., 0xffb92e);
                self.path(0xe74642, &[(9., 8.), (45., 15. + (frame % 2) as f32 * 2.), (9., 35.)]);
                self.oval(20., 20., 7., 7., 0xffffff);
                self.oval(20., 20., 3.8, 3.8, 0xe74642);
            }
            _ => {}
        }
    }
}

fn pixel_art(art: &mut Art<'_, '_>, sprite: &Node, w: f32, h: f32) {
    let (Some(rows), Some(palette)) = (sprite.props.get("pixels").and_then(Value::as_array), sprite.props.get("palette").and_then(Value::as_array)) else { return };
    let row_width = rows.first().and_then(Value::as_str).map_or(0, str::len);
    if !(1..=64).contains(&row_width) || rows.len() > 64 {
        return;
    }
    let colors: Vec<_> =
        palette.iter().take(16).map(|v| v.as_str()?.strip_prefix('#').and_then(|s| u32::from_str_radix(s, 16).ok().map(|c| if s.len() == 6 { ink(c) } else { style::c(c.to_be_bytes()) }))).collect();
    let unit_x = w / row_width as f32;
    let unit_y = h / rows.len() as f32;
    for (j, row) in rows.iter().enumerate() {
        let chars = row.as_str().unwrap_or_default().as_bytes();
        if chars.len() != row_width {
            continue;
        }
        let mut i = 0;
        while i < chars.len() {
            let ch = chars[i];
            let start = i;
            while i < chars.len() && chars[i] == ch {
                i += 1;
            }
            if let Some(Some(c)) = (ch as char).to_digit(16).and_then(|i| colors.get(i as usize)) {
                let block = art.rect(start as f32 * unit_x, j as f32 * unit_y, (i - start) as f32 * unit_x, unit_y);
                style::fill_rect(art.g, block, *c);
            }
        }
    }
}

fn draw_sprite(scene: &mut Art<'_, '_>, sprite: &Node, clip: Box2) {
    let (x, y, w, h) = (num(sprite, "x"), num(sprite, "y"), num(sprite, "w"), num(sprite, "h"));
    if w <= 0. || h <= 0. {
        return;
    }
    let b = scene.rect(x, y, w, h);
    if !b.intersects(&clip) {
        return;
    }
    let name = sprite.string("image");
    let custom = sprite.props.contains_key("pixels");
    let (sw, sh) = if custom {
        (w, h)
    } else {
        match name {
            "sam" => (52., 42.),
            "toaster" => (52., 40.),
            "flag" => (46., 86.),
            "ring" => (26., 26.),
            "toast" => (32., 32.),
            "spark" => (22., 22.),
            _ => (w, h),
        }
    };
    let flipped = sprite.flag("flipped");
    let limit = ContentMask { bounds: clip.intersect(&b) };
    scene.g.with_content_mask(Some(limit), |g| {
        let mut art = Art {
            g,
            ox: f32::from(if flipped { b.right() } else { b.left() }),
            oy: f32::from(b.top()),
            sx: f32::from(b.size.width) / sw * if flipped { -1. } else { 1. },
            sy: f32::from(b.size.height) / sh,
        };
        if custom {
            // A one-pixel run in a sprite is image data. Keep the kit's
            // line-spacing checks on the well and surrounding controls.
            olo_kit::review::unrecorded(art.g, |g| pixel_art(&mut Art { g, ..art }, sprite, w, h))
        } else {
            art.draw(name, sprite.props.get("frame").and_then(Value::as_i64).unwrap_or_default(), w, h);
        }
    });
    if !sprite.flag("hidden") {
        let label = if sprite.string("name").is_empty() { name } else { sprite.string("name") };
        scene.g.agent(agent::Node {
            role: "Image",
            name: Some(label.to_owned().into()),
            value: sprite.props.get("value").and_then(Value::as_str).map(|v| v.to_owned().into()),
            enabled: true,
            bounds: b,
            ..Default::default()
        });
    }
}

pub(super) fn playfield(n: &Node) -> Element {
    let vw = num(n, "world_width").clamp(1., 65536.);
    let vh = num(n, "world_height").clamp(1., 65536.);
    let camera = num(n, "camera");
    let framed = n.props.get("framed").and_then(Value::as_bool).unwrap_or(true);
    let landscape = n.props.get("landscape").and_then(Value::as_bool).unwrap_or(true);
    let sprites: Vec<_> = n.children.iter().filter(|s| s.kind == "Sprite" && !s.flag("away")).take(512).cloned().collect();
    let key = style::key((vw.to_bits(), vh.to_bits(), camera.to_bits(), landscape, framed, sprites.iter().map(|s| &s.props).collect::<Vec<_>>()));
    let scene = canvas(move |g, b| {
        let frame = if framed { olo_kit::widgets::charts::paint_well(g, b, &theme::palette()) } else { b };
        let scale = (f32::from(frame.size.width) / vw).min(f32::from(frame.size.height) / vh);
        if scale <= 0. {
            return;
        }
        if framed {
            style::fill_rect(g, frame, ink(0x142e4b));
        }
        let ox = f32::from(frame.center().x) - vw * scale / 2.;
        let oy = f32::from(frame.center().y) - vh * scale / 2.;
        let rect = Bounds::new(point(px(ox), px(oy)), size(px(scale * vw), px(scale * vh)));
        g.with_content_mask(Some(ContentMask { bounds: rect }), |g| {
            if landscape {
                let mut sky = Art { g, ox, oy, sx: scale * vw / 640., sy: scale * vh / 360. };
                sky.landscape(camera);
            }
            let mut scene = Art { g, ox: ox - camera * scale, oy, sx: scale, sy: scale };
            for sprite in &sprites {
                draw_sprite(&mut scene, sprite, rect);
            }
        });
    })
    .paint_key(key)
    .size_full();
    div().flex().min_w_0().min_h_0().child(scene).agent("Group", title(n)).agent_value(n.string("value").to_owned())
}
