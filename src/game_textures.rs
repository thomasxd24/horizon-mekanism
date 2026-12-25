//! Textures made from the player's own Minecraft textures while the game loads.
//!
//! Some of Mekanism's textures are Minecraft's pictures in other colours, or have parts of them,
//! and this mod packages none of those. The atlases' `mekanism:game_texture` entries (written by
//! `tools/gen_game_textures.py`) say how to make each one from what the player has, so a resource
//! pack's horse armour gives a bronze one in its style:
//!
//! - `ramps`: the game's texture with its shades turned into the material's. A ramp is a list of
//!   `from>to` colours; a pixel takes the ramp with the shade closest to it, and a brightness
//!   between two shades becomes a colour between theirs;
//! - `size`: the sprite's own file, which has only Mekanism's pixels (an ore's specks), over the
//!   game's texture; or with `runs`, those parts of the game's (`x,y,length>to x,to y`, in a
//!   texture that is `of` this size) in the file, which is flat grey there (a spear's shaft).
//!
//! The file of a recoloured item is a plain dot. A resource pack's picture in a file's place wins.

use crate::baby_models::{Image, png};
use mod_api::{Identifier, ResourceReader, SpriteSourceOutput, Tag};

pub const SOURCE: &str = "mekanism:game_texture";

type Rgb = [u8; 3];

/// Shades of one ramp by brightness.
struct Ramp(Vec<(Rgb, Rgb)>);

fn rgb(hex: &str) -> Option<Rgb> {
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn brightness(c: Rgb) -> f32 {
    f32::from(c[0]) * 0.299 + f32::from(c[1]) * 0.587 + f32::from(c[2]) * 0.114
}

fn apart(a: Rgb, b: Rgb) -> i32 {
    (0..3).map(|i| (i32::from(a[i]) - i32::from(b[i])).pow(2)).sum()
}

impl Ramp {
    fn parse(text: &str) -> Option<Self> {
        let mut shades = text.split(' ').map(|s| s.split_once('>').and_then(|(a, b)| Some((rgb(a)?, rgb(b)?)))).collect::<Option<Vec<_>>>()?;
        shades.sort_by(|a, b| brightness(a.0).total_cmp(&brightness(b.0)));
        Some(Self(shades))
    }

    fn distance(&self, c: Rgb) -> i32 {
        self.0.iter().map(|s| apart(s.0, c)).min().unwrap_or(i32::MAX)
    }

    fn turn(&self, c: Rgb) -> Rgb {
        if let Some(shade) = self.0.iter().find(|s| s.0 == c) {
            return shade.1;
        }
        let at = brightness(c);
        let next = self.0.iter().position(|s| brightness(s.0) >= at);
        let (low, high) = match next {
            Some(0) => return self.0[0].1,
            None => return self.0.last().map_or(c, |s| s.1),
            Some(i) => (self.0[i - 1], self.0[i]),
        };
        let part = (at - brightness(low.0)) / (brightness(high.0) - brightness(low.0)).max(f32::EPSILON);
        std::array::from_fn(|i| (f32::from(low.1[i]) + (f32::from(high.1[i]) - f32::from(low.1[i])) * part).round() as u8)
    }
}

fn recolour(mut image: Image, ramps: &[Ramp]) -> Image {
    for p in image.rgba.as_chunks_mut::<4>().0 {
        let c = [p[0], p[1], p[2]];
        if p[3] > 0
            && let Some(ramp) = ramps.iter().min_by_key(|r| r.distance(c))
        {
            p[..3].copy_from_slice(&ramp.turn(c));
        }
    }
    image
}

/// The first frame of an animated strip.
fn still(mut image: Image) -> Image {
    if image.height > image.width && image.height.is_multiple_of(image.width) {
        image.height = image.width;
        image.rgba.truncate((image.width * image.height * 4) as usize);
    }
    image
}

/// `x,y,length>to x,to y`.
type Run = [u32; 5];

fn run(text: &str) -> Option<Run> {
    let mut numbers = text.split([',', '>']).map(|n| n.parse().ok());
    let run = [numbers.next()??, numbers.next()??, numbers.next()??, numbers.next()??, numbers.next()??];
    numbers.next().is_none().then_some(run)
}

/// `overlay` over `base`, at the finer of their scales (a pack may have more pixels a texel).
fn compose(base: &Image, of: [u32; 2], overlay: &Image, size: [u32; 2], runs: Option<&[Run]>) -> Image {
    let scale = [base.width / of[0], overlay.width / size[0], 1].into_iter().max().unwrap_or(1);
    let (width, height) = (size[0] * scale, size[1] * scale);
    let at = |image: &Image, size: [u32; 2], x: u32, y: u32| {
        let (x, y) = (x * image.width / (size[0] * scale), y * image.height / (size[1] * scale));
        let i = ((y * image.width + x) * 4) as usize;
        image.rgba.get(i..i + 4).map_or([0; 4], |p| [p[0], p[1], p[2], p[3]])
    };
    // The game's texel for each of ours.
    let under = runs.is_none();
    let mut from = vec![None; (size[0] * size[1]) as usize];
    match runs {
        None => from.iter_mut().zip(0u32..).for_each(|(f, i)| *f = Some([i % size[0], i / size[0]])),
        Some(runs) => {
            for [x, y, length, to_x, to_y] in runs {
                for i in 0..*length {
                    if let Some(f) = from.get_mut((to_y * size[0] + to_x + i) as usize) {
                        *f = Some([x + i, *y]);
                    }
                }
            }
        }
    }
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let over = at(overlay, size, x, y);
            rgba.extend(match from[(y / scale * size[0] + x / scale) as usize] {
                Some([u, v]) if !under || over[3] == 0 => at(base, of, u * scale + x % scale, v * scale + y % scale),
                _ => over,
            });
        }
    }
    Image { width, height, rgba }
}

/// Whether an item's file is a picture and not our dot.
fn drawn(image: &Image) -> bool {
    let mut colours = image.rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 0);
    colours.next().is_some_and(|first| colours.any(|p| p != first))
}

/// Whether the parts of `own` that the game's pixels would take are a picture and not our grey.
fn painted(own: &Image, size: [u32; 2], runs: &[Run]) -> bool {
    let scale = (own.width / size[0]).max(1);
    let mut colours = runs.iter().flat_map(|[_, _, length, x, y]| (0..*length).map(move |i| [x + i, *y])).map(|[x, y]| {
        let i = ((y * scale * own.width + x * scale) * 4) as usize;
        own.rgba.get(i..i + 4)
    });
    colours.next().is_some_and(|first| colours.any(|c| c != first))
}

fn texture(resources: &dyn ResourceReader, id: &str) -> Option<Image> {
    let (space, path) = id.split_once(':')?;
    png(&resources.read(&Identifier::parse(&format!("{space}:textures/{path}.png")).ok()?)?)
}

fn make(config: &Tag, resources: &dyn ResourceReader) -> Option<Image> {
    let text = |key: &str| if let Some(Tag::String(s)) = config.get(key) { Some(s.to_string_lossy()) } else { None };
    let base = still(texture(resources, &text("texture")?)?);
    let own = texture(resources, &text("sprite")?);
    if let Some(Tag::List(ramps)) = config.get("ramps") {
        if let Some(own) = own.filter(drawn) {
            return Some(still(own));
        }
        let ramps = ramps.iter().map(|r| if let Tag::String(s) = r { Ramp::parse(&s.to_string_lossy()) } else { None }).collect::<Option<Vec<_>>>()?;
        return Some(recolour(base, &ramps));
    }
    let sides = |text: String| {
        let (width, height) = text.split_once('x')?;
        Some([width.parse().ok().filter(|n| *n > 0)?, height.parse().ok().filter(|n| *n > 0)?])
    };
    let size = sides(text("size")?)?;
    let of = text("of").map_or(Some(size), sides)?;
    let runs = match text("runs") {
        Some(runs) => Some(runs.split(' ').map(run).collect::<Option<Vec<_>>>()?),
        None => None,
    };
    let own = own?;
    if runs.as_deref().is_some_and(|runs| painted(&own, size, runs)) {
        return Some(own);
    }
    Some(compose(&base, of, &own, size, runs.as_deref()))
}

/// `sprite_source_read`: the sprite of one entry, or the game's own texture in its place if it
/// can't be made.
pub fn source(event: &mut mod_api::SpriteSourceReadEvent<'_>) {
    if event.source != SOURCE {
        return;
    }
    let id = |key: &str| if let Some(Tag::String(s)) = event.config.get(key) { Identifier::parse(&s.to_string_lossy()).ok() } else { None };
    let (Some(sprite), Some(texture)) = (id("sprite"), id("texture")) else { return };
    event.output.push(match make(event.config, event.resources) {
        Some(Image { width, height, rgba }) => SpriteSourceOutput::Pixels { sprite, width, height, rgba },
        None => {
            eprintln!("[mekanism] can't make {sprite} from {texture}");
            SpriteSourceOutput::Texture { sprite, texture }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Files(HashMap<String, Vec<u8>>);

    impl ResourceReader for Files {
        fn read(&self, id: &Identifier) -> Option<Vec<u8>> {
            let (space, path) = (id.namespace(), id.path());
            let ours = std::fs::read(format!("{}/assets/{space}/{path}", env!("CARGO_MANIFEST_DIR"))).ok();
            self.0.get(&id.to_string()).cloned().or(ours)
        }
        fn read_stack(&self, _: &Identifier) -> Vec<Vec<u8>> {
            vec![]
        }
        fn list(&self, _: &str, _: &str) -> Vec<Identifier> {
            vec![]
        }
    }

    /// An uncompressed PNG.
    fn file(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let mut raw = Vec::new();
        for row in rgba.chunks(width as usize * 4) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut data = vec![0x78, 1];
        for (i, block) in raw.chunks(60_000).enumerate() {
            data.push(u8::from((i + 1) * 60_000 >= raw.len()));
            data.extend((block.len() as u16).to_le_bytes());
            data.extend((!(block.len() as u16)).to_le_bytes());
            data.extend_from_slice(block);
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut head = [width.to_be_bytes(), height.to_be_bytes()].concat();
        head.extend([8, 6, 0, 0, 0]);
        for (kind, body) in [(b"IHDR", head), (b"IDAT", data)] {
            out.extend((body.len() as u32).to_be_bytes());
            out.extend(kind);
            out.extend(body);
            out.extend([0; 4]);
        }
        out
    }

    fn entries() -> Vec<(String, mod_api::serde_json::Value)> {
        let made = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tools/overrides/game_textures.json")).unwrap();
        let made: mod_api::serde_json::Value = mod_api::serde_json::from_slice(&made).unwrap();
        let mut out = Vec::new();
        for atlas in ["blocks", "items"] {
            let file = std::fs::read(format!("{}/assets/minecraft/atlases/{atlas}.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
            let file: mod_api::serde_json::Value = mod_api::serde_json::from_slice(&file).unwrap();
            for entry in made[atlas].as_array().unwrap() {
                assert!(file["sources"].as_array().unwrap().contains(entry), "{atlas}: {entry}");
                out.push((entry["sprite"].as_str().unwrap().to_owned(), entry.clone()));
            }
        }
        out
    }

    fn tag(json: &mod_api::serde_json::Value) -> Tag {
        let text = |v: &mod_api::serde_json::Value| Tag::String(v.as_str().unwrap().into());
        Tag::Compound(json.as_object().unwrap().iter().map(|(k, v)| (k.as_str().into(), v.as_array().map_or_else(|| text(v), |l| Tag::List(l.iter().map(text).collect())))).collect())
    }

    /// Every entry reads, from a grey stand-in for the game's texture of its size and of twice it.
    #[test]
    fn every_texture_is_made() {
        let entries = entries();
        assert!(entries.len() > 50);
        for (sprite, entry) in entries {
            let sides = |key: &str| entry[key].as_str().map(|s| s.split_once('x').unwrap()).map(|(w, h)| [w.parse::<u32>().unwrap(), h.parse().unwrap()]);
            let size = sides("size").unwrap_or([16, 16]);
            let of = sides("of").unwrap_or(size);
            for scale in [1, 2] {
                let ([width, height], of) = (size.map(|n| n * scale), of.map(|n| n * scale));
                let grey: Vec<u8> = (0..of[0] * of[1]).flat_map(|i| [(i % 251) as u8, (i % 251) as u8, (i % 251) as u8, 255]).collect();
                let game = entry["texture"].as_str().unwrap().replacen(':', ":textures/", 1) + ".png";
                let image = make(&tag(&entry), &Files(HashMap::from([(game, file(of[0], of[1], &grey))]))).unwrap_or_else(|| panic!("{sprite}"));
                assert_eq!((image.width, image.height, image.rgba.len()), (width, height, (width * height * 4) as usize), "{sprite}");
                assert_ne!(image.rgba, grey, "{sprite}");
            }
        }
    }

    #[test]
    fn a_ramp_keeps_its_shades_and_mixes_between_them() {
        let ramp = Ramp::parse("000000>100000 646464>300000").unwrap();
        assert_eq!([ramp.turn([0; 3]), ramp.turn([100; 3]), ramp.turn([50; 3]), ramp.turn([255; 3])], [[16, 0, 0], [48, 0, 0], [32, 0, 0], [48, 0, 0]]);
        let ramps = [ramp, Ramp::parse("00ff00>0000ff").unwrap()];
        let made = recolour(Image { width: 3, height: 1, rgba: vec![0, 0, 0, 255, 10, 240, 10, 128, 9, 9, 9, 0] }, &ramps);
        assert_eq!(made.rgba, [16, 0, 0, 255, 0, 0, 255, 128, 9, 9, 9, 0]);
    }

    #[test]
    fn a_run_moves_the_games_pixels_under_ours() {
        let base = Image { width: 2, height: 1, rgba: vec![1, 1, 1, 255, 2, 2, 2, 255] };
        let over = Image { width: 2, height: 1, rgba: vec![7, 7, 7, 255, 0, 0, 0, 0] };
        assert_eq!(compose(&base, [2, 1], &over, [2, 1], None).rgba, [7, 7, 7, 255, 2, 2, 2, 255]);
        let run = run("0,0,1>1,0").unwrap();
        assert_eq!(compose(&base, [2, 1], &over, [2, 1], Some(&[run])).rgba, [7, 7, 7, 255, 1, 1, 1, 255]);
        assert!(!painted(&over, [2, 1], &[run]) && painted(&base, [2, 1], &[[0, 0, 2, 0, 0]]));
        let fine = Image { width: 4, height: 2, rgba: (0..8).flat_map(|i| [i, i, i, 255]).collect() };
        let made = compose(&fine, [2, 1], &over, [2, 1], Some(&[run]));
        assert_eq!((made.width, made.height, &made.rgba[8..12]), (4, 2, &[0, 0, 0, 255][..]));
    }
}
