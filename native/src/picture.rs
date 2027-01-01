//! The window drawn into an image, to look at a page where there is no screen. `CHORASTRA_PICTURE` says what to do, one thing
//! per line: `size W H`, `sky N`, `page PROJECT`, `chat PROJECT SESSION`, `click X Y`, `move X Y`, `wheel X Y AMOUNT`,
//! `ear listening|writing|fetching|idle`, `wait MILLISECONDS` and `shot FILE`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::epaint::{Color32, ImageData, Mesh, Primitive};
use eframe::egui::{
    Context, Event, FullOutput, Modifiers, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, TextureId, Vec2, pos2, vec2,
};

use super::Window;
use crate::data::Reader;
use crate::ear;
use crate::kept::Kept;
use crate::look::{self, SKIES};
use crate::messages::Texts;
use crate::phone::Phones;

type Texture = ([usize; 2], Vec<Color32>);

struct Screen {
    ctx: Context,
    window: Window,
    size: Vec2,
    time: f64,
    textures: HashMap<TextureId, Texture>,
    last: Option<FullOutput>,
}

impl Screen {
    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let input = RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            focused: true,
            ..RawInput::default()
        };
        let shown = self.window.reader.shown();
        let out = self.ctx.run(input, |ctx| self.window.draw(ctx, &shown));
        for (id, change) in &out.textures_delta.set {
            let size = change.image.size();
            let pixels: Vec<Color32> = match &change.image {
                ImageData::Color(image) => image.pixels.clone(),
                ImageData::Font(image) => image.srgba_pixels(None).collect(),
            };
            let Some([left, top]) = change.pos else {
                self.textures.insert(*id, (size, pixels));
                continue;
            };
            let (whole, all) = self.textures.get_mut(id).unwrap();
            for (row, line) in pixels.chunks(size[0]).enumerate() {
                let start = (top + row) * whole[0] + left;
                all[start..start + size[0]].copy_from_slice(line);
            }
        }
        self.last = Some(out);
    }

    /// Let the animations end and what was asked arrive.
    fn settle(&mut self, time: u64) {
        for _ in 0..(time / 40).max(8) {
            self.frame(Vec::new());
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    fn save(&mut self, file: &str) {
        let (width, height) = (self.size.x as usize, self.size.y as usize);
        let mut pixels = vec![[0.0_f32; 3]; width * height];
        let shapes = self.last.take().unwrap().shapes;
        for part in self.ctx.tessellate(shapes, 1.0) {
            if let Primitive::Mesh(mesh) = &part.primitive {
                let texture = &self.textures[&mesh.texture_id];
                let clip = part.clip_rect.intersect(Rect::from_min_size(Pos2::ZERO, self.size));
                paint(mesh, texture, clip, &mut pixels, width);
            }
        }
        let bytes = pixels.iter().flatten().map(|part| part.round().clamp(0.0, 255.0) as u8).collect();
        image::RgbImage::from_raw(width as u32, height as u32, bytes).unwrap().save(file).unwrap();
    }
}

fn sample((size, pixels): &Texture, at: Pos2) -> [f32; 4] {
    let (x, y) = (at.x * size[0] as f32 - 0.5, at.y * size[1] as f32 - 0.5);
    let mut out = [0.0; 4];
    for (column, row) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let (near_x, near_y) = (x.floor() + column, y.floor() + row);
        let share = (1.0 - (x - near_x).abs()) * (1.0 - (y - near_y).abs());
        let place = (near_y.clamp(0.0, size[1] as f32 - 1.0) as usize) * size[0] + near_x.clamp(0.0, size[0] as f32 - 1.0) as usize;
        for (sum, part) in out.iter_mut().zip(pixels[place].to_array()) {
            *sum += share * f32::from(part) / 255.0;
        }
    }
    out
}

fn paint(mesh: &Mesh, texture: &Texture, clip: Rect, pixels: &mut [[f32; 3]], width: usize) {
    let across = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    for corners in mesh.indices.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|corner| mesh.vertices[corners[corner] as usize]);
        let whole = across(a.pos, b.pos, c.pos);
        let place = Rect::from_points(&[a.pos, b.pos, c.pos]).intersect(clip);
        if whole == 0.0 || !place.is_positive() {
            continue;
        }
        for y in place.top().floor() as usize..(place.bottom().ceil() as usize).min(pixels.len() / width) {
            for x in place.left().floor() as usize..(place.right().ceil() as usize).min(width) {
                let at = pos2(x as f32 + 0.5, y as f32 + 0.5);
                let share = [across(b.pos, c.pos, at) / whole, across(c.pos, a.pos, at) / whole, across(a.pos, b.pos, at) / whole];
                // A pixel in the line between two triangles belongs to one of them.
                let is_in =
                    [(share[0], b.pos, c.pos), (share[1], c.pos, a.pos), (share[2], a.pos, b.pos)].iter().all(|(share, from, to)| {
                        let line = (*to - *from) * whole.signum();
                        *share > 0.0 || (*share == 0.0 && (line.y < 0.0 || (line.y == 0.0 && line.x > 0.0)))
                    });
                if !is_in || !clip.contains(at) {
                    continue;
                }
                let mix = |part: fn(&eframe::egui::epaint::Vertex) -> f32| part(&a) * share[0] + part(&b) * share[1] + part(&c) * share[2];
                let ink = sample(texture, pos2(mix(|corner| corner.uv.x), mix(|corner| corner.uv.y)));
                let color = [
                    mix(|corner| f32::from(corner.color.r())) * ink[0],
                    mix(|corner| f32::from(corner.color.g())) * ink[1],
                    mix(|corner| f32::from(corner.color.b())) * ink[2],
                ];
                let cover = mix(|corner| f32::from(corner.color.a())) / 255.0 * ink[3];
                for (below, part) in pixels[y * width + x].iter_mut().zip(color) {
                    *below = part + *below * (1.0 - cover);
                }
            }
        }
    }
}

#[test]
#[ignore = "CHORASTRA_PICTURE has to say what to draw"]
fn draw() {
    let Ok(steps) = std::env::var("CHORASTRA_PICTURE") else { return };
    let home = crate::config::home();
    let kept = Kept::read(&home);
    let ctx = Context::default();
    look::letters(&ctx);
    let texts = Texts::of(crate::config::language(&home));
    SKIES[0].wear(&ctx);
    let reader = Reader::start(home, || {});
    let phones = Phones::start(reader.far(), || {});
    let mut screen = Screen {
        window: Window { phones: Some(phones), ..Window::new(reader, texts, SKIES[0], kept) },
        ctx,
        size: vec2(1300.0, 860.0),
        time: 0.0,
        textures: HashMap::new(),
        last: None,
    };
    screen.settle(1500);
    for step in steps.lines().map(str::trim).filter(|step| !step.is_empty()) {
        let words: Vec<&str> = step.split_whitespace().collect();
        let number = |at: usize| words[at].parse::<f32>().unwrap();
        let ctx = screen.ctx.clone();
        match words[0] {
            "size" => screen.size = vec2(number(1), number(2)),
            "sky" => {
                screen.window.sky = SKIES[number(1) as usize];
                screen.window.sky.wear(&ctx);
            }
            "page" => screen.window.open_page(words[1]),
            "chat" => screen.window.go(&ctx, words[1], words[2]),
            "move" => screen.frame(vec![Event::PointerMoved(pos2(number(1), number(2)))]),
            "click" => {
                let pos = pos2(number(1), number(2));
                screen.frame(vec![Event::PointerMoved(pos)]);
                screen.frame(Vec::new());
                let press = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                screen.frame(vec![press(true)]);
                screen.frame(vec![press(false)]);
            }
            "wheel" => {
                screen.frame(vec![Event::PointerMoved(pos2(number(1), number(2)))]);
                let delta = vec2(0.0, number(3));
                screen.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta, modifiers: Modifiers::NONE }]);
            }
            "ear" => ear::pretend(match words[1] {
                "listening" => ear::State::Listening(Instant::now() - Duration::from_secs(67), 0.4),
                "writing" => ear::State::Writing,
                "fetching" => ear::State::Fetching(0.37),
                _ => ear::State::Idle,
            }),
            "wait" => screen.settle(number(1) as u64),
            "shot" => {
                screen.settle(700);
                screen.save(words[1..].join(" ").as_str());
            }
            other => panic!("{other}"),
        }
        screen.settle(1);
    }
}
