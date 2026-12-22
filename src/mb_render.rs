//! The contents drawn inside a multiblock (`MultiblockContentsRenderState`,
//! `RenderResizableCuboid`): the evaporation tower's input fluid
//! (`RenderThermalEvaporationPlant`), the boiler's water below its dispersers and steam above
//! them (`RenderThermoelectricBoiler`). The dynamic tank has its own (`dynamic_tank.rs`).
//!
//! The block keeping a multiblock's contents (its lowest corner) sends its clients up to two
//! layers and draws them: each a box from a spot inside, 0.01 in from the walls, as high as
//! `ModelRenderer.getMaxY` makes its fill (a gaseous chemical fills it all and fades in with
//! its fill, `getColorARGB`). Valve streams and the eased fill (`prevScale`) are not drawn.

use mod_api::{ClientHost, Compound, FluidStack, Tag};

const KEY: &str = "mb_render";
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

/// Writes `layers` into `nbt` (none: removes them); whether it changed.
pub fn write(nbt: &mut Compound, layers: &[Layer]) -> bool {
    if read(nbt) == layers {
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

/// What clients get: the layers alone.
pub fn update_tag(nbt: &Compound) -> Compound {
    let mut tag = Compound::new();
    write(&mut tag, &read(nbt));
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
    for l in read(nbt) {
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
    }
}
