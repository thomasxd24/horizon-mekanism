//! The contents drawn inside a multiblock (`MultiblockContentsRenderState`,
//! `RenderResizableCuboid`): the evaporation tower's input fluid
//! (`RenderThermalEvaporationPlant`), the boiler's water below its dispersers and steam above
//! them (`RenderThermoelectricBoiler`). The dynamic tank has its own (`dynamic_tank.rs`).
//!
//! The block keeping a multiblock's contents (its lowest corner) sends its clients up to two
//! layers and draws them: each a box from a spot inside, 0.01 in from the walls, as high as
//! `ModelRenderer.getMaxY` makes its fill (a gaseous chemical fills it all and fades in with
//! its fill, `getColorARGB`), eased towards it a tenth a tick (`prevScale`), and a stream from each valve
//! that moved fluid in the last second and a half down to it (`renderValves`).

use mod_api::{ClientHost, Compound, FluidStack, Host, LevelRef, Tag};
use std::collections::HashMap;
use std::sync::Mutex;

const KEY: &str = "mb_render";
const VALVES: &str = "mb_valves";
/// `IValveHandler.ValveData.onTransfer`: a valve shows its stream for a second and a half.
const VALVE_TICKS: i64 = 30;

/// When each valve last moved fluid, by level and position.
type UsedMap = HashMap<(LevelRef, [i32; 3]), i64>;
static USED: Mutex<Option<UsedMap>> = Mutex::new(None);

/// A valve at `pos` moved fluid in or out (`ValveFluidTankWrapper`).
pub fn valve_used(host: &dyn Host, level: LevelRef, pos: [i32; 3]) {
    let now = level.game_time(host).unwrap_or(0);
    let mut used = USED.lock().unwrap();
    let map = used.get_or_insert_with(HashMap::new);
    if map.len() > 1024 {
        map.retain(|_, t| now - *t < VALVE_TICKS);
    }
    map.insert((level, pos), now);
}

/// The valves of the structure `cuboid` that moved fluid in the last second and a half, each
/// `[x, y, z, side]` from `origin` (the block drawing them), the side the wall faces out to
/// (`Direction` as `Direction::ALL` orders it).
pub fn active_valves(host: &dyn Host, level: LevelRef, cuboid: &crate::cuboid::Cuboid, origin: [i32; 3]) -> Vec<[i32; 4]> {
    let now = level.game_time(host).unwrap_or(0);
    let used = USED.lock().unwrap();
    let Some(map) = used.as_ref() else { return Vec::new() };
    let mut out: Vec<[i32; 4]> = map
        .iter()
        .filter(|((l, _), t)| *l == level && now - **t < VALVE_TICKS && now >= **t)
        .filter_map(|((_, p), _)| {
            let side = cuboid.side(*p)?;
            let i = mod_api::Direction::ALL.iter().position(|d| *d == side)? as i32;
            Some([p[0] - origin[0], p[1] - origin[1], p[2] - origin[2], i])
        })
        .collect();
    out.sort_unstable();
    out
}

/// Keeps `valves` in `nbt` for its clients; whether they changed.
pub fn write_valves(nbt: &mut Compound, valves: &[[i32; 4]]) -> bool {
    if read_valves(nbt) == valves {
        return false;
    }
    if valves.is_empty() {
        nbt.remove(&VALVES.into());
    } else {
        nbt.insert(VALVES.into(), Tag::IntArray(valves.iter().flatten().copied().collect()));
    }
    true
}

pub fn read_valves(nbt: &Compound) -> Vec<[i32; 4]> {
    match nbt.get(&VALVES.into()) {
        Some(Tag::IntArray(v)) => v.as_chunks::<4>().0.to_vec(),
        _ => Vec::new(),
    }
}

/// `ValveRenderData.get` and `ModelRenderer.shouldSkipValveRender`: the stream of the valve
/// `[x, y, z, side]` (from the corner) falling into or rising out of `layer`, in blocks from the
/// corner; none when the fluid already covers the valve.
pub fn valve_box(layer: &Layer, valve: [i32; 4]) -> Option<[f32; 6]> {
    let main = layer.max_y();
    let valve_height = valve[1] - layer.from[1];
    let physical = layer.size[1];
    let side = *mod_api::Direction::ALL.get(valve[3] as usize)?;
    use mod_api::Direction as D;
    let skip = match side {
        D::Down => main >= 0.49,
        D::Up => main >= physical as f32,
        _ => main - valve_height as f32 >= 0.69,
    };
    if skip {
        return None;
    }
    let (mut x0, mut x1, mut y0, mut y1, mut z0, mut z1) = (0.3, 0.7, main - valve_height as f32 + 0.01, 0.7, 0.3, 0.7);
    match side {
        D::Down => (y0, y1) = (main + 1.01, 1.5),
        D::Up => (y0, y1) = (main - physical as f32 - 0.01, -0.01),
        D::North => (z0, z1) = (1.02, 1.4),
        D::South => (z0, z1) = (-0.4, -0.03),
        D::West => (x0, x1) = (1.02, 1.4),
        D::East => (x0, x1) = (-0.4, -0.03),
    }
    if y0 >= y1 {
        return None;
    }
    let [x, y, z] = [valve[0] as f32, valve[1] as f32, valve[2] as f32];
    Some([x + x0, y + y0, z + z0, x + x1, y + y1, z + z1])
}
const IDS: &str = "mb_render_ids";
/// The fluid whose plain look a chemical is drawn with, in its own colour.
const CHEMICAL_LOOK: &str = "mekanism:hydrogen";

/// One box of contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    /// Where its inside starts, in blocks from the corner (`renderLocation`).
    pub from: [i32; 3],
    /// Its inside's length (x), height and width (z), in blocks.
    pub size: [i32; 3],
    /// How full, in thousandths.
    pub fill: i32,
    pub id: String,
    pub chemical: bool,
    pub gaseous: bool,
    /// Drawn 0.02 in from the walls instead of 0.01, so it doesn't fight a layer filling the
    /// same space (the fission reactor's heated coolant over its coolant).
    pub shrunk: bool,
}

impl Layer {
    /// `amount` of `id` in a space of `capacity`, if any.
    pub fn of(from: [i32; 3], size: [i32; 3], id: Option<&str>, chemical: bool, amount: u64, capacity: u64) -> Option<Self> {
        let id = id.filter(|_| amount > 0 && size.iter().all(|s| *s > 0))?;
        let fill = (amount as f64 / capacity.max(1) as f64 * 1000.0).round().clamp(1.0, 1000.0) as i32;
        let tags = crate::chemical::tags();
        let gaseous = chemical && ["mekanism:gaseous", "c:gaseous"].iter().any(|t| tags.get(*t).is_some_and(|s| s.contains(id)));
        Some(Layer { from, size, fill, id: id.to_owned(), chemical, gaseous, shrunk: false })
    }

    /// The same layer drawn 0.02 in from the walls.
    pub fn shrunk(self) -> Self {
        Layer { shrunk: true, ..self }
    }

    /// `ModelRenderer.getMaxY`: the top of the contents above the inside's floor.
    pub fn max_y(&self) -> f32 {
        let height = self.size[1].max(0);
        let stages = (height * 1000).max(1);
        let stage = if height == 0 {
            1
        } else if self.gaseous {
            stages
        } else {
            (self.fill * height).min(stages)
        };
        (height as f32 * stage as f32 / stages as f32 - 0.02).max(0.02)
    }

    /// The box, in blocks from the corner.
    pub fn bounds(&self) -> [f32; 6] {
        let [x, y, z] = self.from.map(|v| v as f32);
        let i = if self.shrunk { 0.02 } else { 0.01 };
        [x + i, y + i, z + i, x + self.size[0] as f32 - i, y + self.max_y(), z + self.size[2] as f32 - i]
    }

    /// A chemical's colour; gaseous ones fade in with their fill.
    pub fn argb(&self) -> u32 {
        let tint = crate::chemical::tint(&self.id) & 0x00FF_FFFF;
        let alpha = if self.gaseous { (self.fill as f32 / 1000.0 + 0.2).min(1.0) } else { 1.0 };
        ((alpha * 255.0).round() as u32) << 24 | tint
    }
}

/// `MekanismUtils.getScale` in thousandths: a fill moves a tenth of the way to its target each
/// tick, and snaps when within 0.01 and full, or when it was empty.
pub fn ease(prev: i32, target: i32) -> i32 {
    let diff = (prev - target).abs();
    if diff > 10 {
        (9 * prev + target) / 10
    } else if (target >= 1000 && diff > 0) || prev == 0 {
        target
    } else {
        prev
    }
}

/// Writes `layers` into `nbt` (none: removes them), each fill eased from the one drawn before
/// (`prevScale`); whether it changed.
pub fn write(nbt: &mut Compound, layers: &[Layer]) -> bool {
    let before = read(nbt);
    let layers: Vec<Layer> = layers
        .iter()
        .enumerate()
        .map(|(i, l)| match before.get(i).filter(|b| b.id == l.id && b.from == l.from && b.size == l.size) {
            Some(b) => Layer { fill: ease(b.fill, l.fill).max(1), ..l.clone() },
            None => l.clone(),
        })
        .collect();
    let layers = layers.as_slice();
    if before == layers {
        return false;
    }
    if layers.is_empty() {
        nbt.remove(&KEY.into());
        nbt.remove(&IDS.into());
        return true;
    }
    let mut ints = Vec::new();
    for l in layers {
        ints.extend(l.from);
        ints.extend(l.size);
        ints.extend([l.fill, i32::from(l.chemical), i32::from(l.gaseous) | i32::from(l.shrunk) << 1]);
    }
    nbt.insert(KEY.into(), Tag::IntArray(ints));
    nbt.insert(IDS.into(), Tag::List(layers.iter().map(|l| Tag::String(l.id.as_str().into())).collect()));
    true
}

pub fn read(nbt: &Compound) -> Vec<Layer> {
    let (Some(Tag::IntArray(v)), Some(Tag::List(ids))) = (nbt.get(&KEY.into()), nbt.get(&IDS.into())) else { return Vec::new() };
    v.as_chunks::<9>().0.iter()
        .zip(ids)
        .filter_map(|(c, id)| match id {
            Tag::String(id) => Some(Layer {
                from: [c[0], c[1], c[2]],
                size: [c[3], c[4], c[5]],
                fill: c[6],
                id: id.to_string_lossy(),
                chemical: c[7] != 0,
                gaseous: c[8] & 1 != 0,
                shrunk: c[8] & 2 != 0,
            }),
            _ => None,
        })
        .collect()
}

/// Whether `nbt` holds layers.
pub fn has(nbt: &Compound) -> bool {
    nbt.contains_key(&KEY.into())
}

/// What clients get: the layers and the valves streaming.
pub fn update_tag(nbt: &Compound) -> Compound {
    let mut tag = Compound::new();
    if let Some(v) = nbt.get(&KEY.into()) {
        tag.insert(KEY.into(), v.clone());
    }
    if let Some(v) = nbt.get(&IDS.into()) {
        tag.insert(IDS.into(), v.clone());
    }
    write_valves(&mut tag, &read_valves(nbt));
    tag
}

/// The box round the layers kept in `nbt` and the `extra` boxes, in blocks from the corner,
/// grown to the corner block itself (`getRenderBoundingBox` covers the whole structure).
pub fn render_box(nbt: &Compound, extra: impl IntoIterator<Item = [f32; 6]>) -> Option<[f32; 6]> {
    let mut out: Option<[f32; 6]> = None;
    for b in read(nbt).iter().map(Layer::bounds).chain(extra) {
        let o = out.get_or_insert([0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
        for i in 0..3 {
            o[i] = o[i].min(b[i]);
            o[i + 3] = o[i + 3].max(b[i + 3]);
        }
    }
    out
}

/// Draws the layers kept in `nbt`.
pub fn submit(host: &dyn ClientHost, nbt: &Compound, draw: &mut dyn mod_api::BlockEntityDrawContext) {
    let layers = read(nbt);
    // The valves stream the first layer's fluid (`renderValves`; none for a chemical).
    if let Some(first) = layers.first().filter(|l| !l.chemical)
        && let Some(key) = host.fluid_key(&first.id)
    {
        for v in read_valves(nbt) {
            if let Some(b) = valve_box(first, v) {
                let _ = draw.fluid_box(&FluidStack::new(key, 1), b, mod_api::FluidBoxOptions::new(true, 0.0));
            }
        }
    }
    for l in layers {
        let look = if l.chemical { CHEMICAL_LOOK } else { l.id.as_str() };
        let Some(key) = host.fluid_key(look) else { continue };
        let mut options = mod_api::FluidBoxOptions::new(true, 0.0);
        if l.chemical {
            options = options.with_argb(l.argb());
        }
        let _ = draw.fluid_box(&FluidStack::new(key, 1), l.bounds(), options);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_round_trip_and_rise_with_their_fill() {
        let water = Layer { from: [1, 1, 1], size: [3, 4, 3], fill: 500, id: "minecraft:water".into(), chemical: false, gaseous: false, shrunk: false };
        let steam = Layer { from: [1, 6, 1], size: [3, 2, 3], fill: 100, id: "mekanism:steam".into(), chemical: true, gaseous: true, shrunk: true };
        let mut nbt = Compound::new();
        assert!(write(&mut nbt, &[water.clone(), steam.clone()]));
        assert!(!write(&mut nbt, &[water.clone(), steam.clone()]));
        assert_eq!(read(&nbt), vec![water.clone(), steam.clone()]);
        assert!((water.max_y() - 1.98).abs() < 1e-4, "half of four blocks");
        assert!((steam.max_y() - 1.98).abs() < 1e-4, "gaseous fills it all");
        assert_eq!(water.bounds(), [1.01, 1.01, 1.01, 3.99, 2.98, 3.99]);
        assert_eq!(steam.bounds()[0], 1.02, "shrunk");
        assert!(write(&mut nbt, &[]));
        assert!(read(&nbt).is_empty());
        // The fill eases a tenth of the way each tick, then snaps when full.
        assert!(write(&mut nbt, std::slice::from_ref(&water)));
        assert!(write(&mut nbt, &[Layer { fill: 1000, ..water.clone() }]));
        assert_eq!(read(&nbt)[0].fill, 550);
        assert_eq!(ease(995, 1000), 1000);
        assert_eq!(ease(500, 505), 500);
        // A valve in the west wall, two blocks up, streams down to a quarter-full tank.
        let low = Layer { fill: 250, ..water.clone() };
        let west = mod_api::Direction::ALL.iter().position(|d| *d == mod_api::Direction::West).unwrap() as i32;
        let b = valve_box(&low, [0, 3, 2, west]).unwrap();
        assert_eq!([b[0], b[3]], [1.02, 1.4]);
        assert!((b[1] - (3.0 + low.max_y() - 2.0 + 0.01)).abs() < 1e-5 && b[4] == 3.7);
        // Covered by the fluid: no stream.
        assert_eq!(valve_box(&Layer { fill: 1000, ..water.clone() }, [0, 2, 2, west]), None);
        let mut v = Compound::new();
        assert!(write_valves(&mut v, &[[0, 3, 2, west]]));
        assert_eq!(read_valves(&update_tag(&v)), vec![[0, 3, 2, west]]);
    }
}
