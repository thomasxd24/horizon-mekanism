//! Shared pieces of the multiblock screens (`GuiDynamicTank`, `GuiInductionMatrix`, ...).
//!
//! A multiblock's blocks don't tick in this port unless someone has its screen open: Horizon
//! says when the number of players with a mod container open changes
//! (`mod_container_viewers`), and the blocks' ticks fill their menu data only while a player
//! is looking. What a screen shows goes in menu data slots, each an `i32` a Horizon client gets
//! whole: amounts split over two slots (low and high 32 bits, `machine::split_data`). Two older
//! layouts from when slots crossed as shorts still work and stay: [`split64`]'s four 16-bit
//! slots and a fluid's or chemical's id spelled out two characters a slot.

use mod_api::{ClientHost, DrawContext, ServerHost};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// Positions with a mod container open, by dimension.
static VIEWED: Mutex<Option<HashMap<String, HashSet<[i32; 3]>>>> = Mutex::new(None);

/// `mod_container_viewers`: keeps which containers someone has open.
pub fn viewers(dimension: &str, pos: [i32; 3], viewers: u32) {
    let mut guard = VIEWED.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    let set = map.entry(dimension.to_owned()).or_default();
    if viewers > 0 {
        set.insert(pos);
    } else {
        set.remove(&pos);
    }
}

/// Whether someone has the container at `pos` open.
pub fn viewed(dimension: &str, pos: [i32; 3]) -> bool {
    VIEWED.lock().unwrap().as_ref().and_then(|m| m.get(dimension)).is_some_and(|s| s.contains(&pos))
}

/// Slots an id takes: up to 48 characters.
pub const TEXT: usize = 24;

/// Spells `text` (ASCII) into `TEXT` slots, two 7-bit characters each, so every value fits a
/// signed short.
pub fn pack_text(text: &str) -> [i32; TEXT] {
    let bytes: Vec<u8> = text.bytes().filter(|b| b.is_ascii() && *b != 0).take(TEXT * 2).collect();
    let mut out = [0; TEXT];
    for (i, pair) in bytes.chunks(2).enumerate() {
        let hi = i32::from(pair[0]);
        let lo = pair.get(1).map_or(0, |b| i32::from(*b));
        out[i] = (hi << 7) | lo;
    }
    out
}

pub fn unpack_text(slots: &[i32]) -> String {
    let mut out = String::new();
    for v in slots {
        for c in [(v >> 7) & 0x7F, v & 0x7F] {
            if c != 0 {
                out.push(c as u8 as char);
            }
        }
    }
    out
}

/// What a tank gauge shows: its kind (0 empty, 1 fluid, 2 chemical), amount, capacity, tint and
/// what it holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tank {
    pub kind: i32,
    pub amount: u64,
    pub capacity: u64,
    pub tint: u32,
    pub id: String,
}

/// Slots a [`Tank`] takes.
pub const TANK: usize = 7 + TEXT;

impl Tank {
    pub fn write(&self) -> Vec<i32> {
        let split = |v: u64| crate::machine::split_data(v.min(i64::MAX as u64) as i64);
        let mut out = vec![self.kind];
        out.extend(split(self.amount));
        out.extend(split(self.capacity));
        out.extend(split(u64::from(self.tint)));
        out.extend(pack_text(&self.id));
        out
    }

    pub fn read(d: &[i32]) -> Option<Self> {
        if d.len() < TANK {
            return None;
        }
        let join = |at: usize| crate::machine::join_data(d[at], d[at + 1]) as u64;
        Some(Tank { kind: d[0], amount: join(1), capacity: join(3), tint: join(5) as u32, id: unpack_text(&d[7..TANK]) })
    }

    /// The gauge's fill, 0 to 1.
    pub fn fill(&self) -> f32 {
        if self.capacity == 0 { 0.0 } else { (self.amount as f64 / self.capacity as f64).min(1.0) as f32 }
    }

    /// What its gauge draws the fill with: the fluid's or chemical's texture.
    pub fn look(&self) -> crate::gui::Fill<'_> {
        match self.kind {
            1 if !self.id.is_empty() => crate::gui::Fill::Fluid(&self.id),
            2 if !self.id.is_empty() => crate::gui::Fill::Chemical(&self.id),
            _ => crate::gui::Fill::Plain,
        }
    }

    /// A gauge of this tank at `rect`, its contents drawn with their texture.
    pub fn gauge(&self, draw: &mut dyn mod_api::DrawContext, rect: [f32; 4], argb: u32) {
        crate::gui::gauge_of(draw, rect, self.fill(), argb, self.look());
    }

    /// Its contents' name: the fluid's block or the chemical's translation.
    pub fn name(&self, host: &dyn ClientHost) -> String {
        let key = match self.kind {
            1 => format!("fluid_type.{}", self.id.replacen(':', ".", 1)),
            2 => format!("chemical.{}", self.id.replacen(':', ".", 1)),
            _ => "gui.mekanism.empty".to_owned(),
        };
        host.translate(&key)
            .or_else(|| (self.kind == 1).then(|| host.translate(&format!("block.{}", self.id.replacen(':', ".", 1)))).flatten())
            .unwrap_or_else(|| if self.id.is_empty() { "Empty".to_owned() } else { self.id.clone() })
    }
}

/// A 64-bit value in four 16-bit slots, lowest first.
pub fn split64(v: u64) -> [i32; 4] {
    [0, 16, 32, 48].map(|s| ((v >> s) & 0xFFFF) as i32)
}

pub fn join64(d: &[i32]) -> u64 {
    d.iter().take(4).enumerate().fold(0, |acc, (i, v)| acc | (u64::from((*v as u32) & 0xFFFF) << (16 * i)))
}

/// `UnitDisplayUtils.getEnergyDisplay`: below `compactEnergyThreshold` (10,000) the whole number
/// with separators and ` FE`; above it cut (not rounded) to two decimals with an SI prefix
/// (`1.5 MFE`, `256 kFE`). `Long.MAX_VALUE` (a creative store) is `Infinite`.
pub fn joules(v: u64) -> String {
    const PREFIXES: [&str; 6] = ["k", "M", "G", "T", "P", "E"];
    if v >= i64::MAX as u64 {
        return "Infinite".to_owned();
    }
    if v < 10_000 {
        return format!("{} FE", format(v));
    }
    let mut i = 0;
    let mut scale = 1_000.0;
    while i + 1 < PREFIXES.len() && v as f64 >= scale * 1_000.0 {
        scale *= 1_000.0;
        i += 1;
    }
    let cut = ((v as f64 / scale) * 100.0).trunc() / 100.0;
    let mut n = format!("{cut}");
    if n.ends_with(".0") {
        n.truncate(n.len() - 2);
    }
    format!("{n} {}FE", PREFIXES[i])
}

/// `TextUtils.format`: a number with thousands separators.
pub fn format(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Mekanism's translation of `key` with `%s` / `%1$s` and `%2$s` filled in.
pub fn tr(host: &dyn ClientHost, key: &str, args: &[&str]) -> String {
    let mut s = host.translate(key).unwrap_or_else(|| key.to_owned());
    for (i, a) in args.iter().enumerate() {
        s = s.replace(&format!("%{}$s", i + 1), a);
    }
    for a in args {
        if let Some(at) = s.find("%s") {
            s.replace_range(at..at + 2, a);
        }
    }
    s.replace("%%", "%")
}

/// A panel in Mekanism's style (`base` nine-slice), grey where the sprite is missing.
pub fn panel(draw: &mut dyn DrawContext, r: [f32; 4]) {
    let mut ok = true;
    for (src, to) in crate::gui::nine_slice([16.0, 16.0], 4.0, r) {
        ok &= draw.sprite("mekanism:base", src, to, None);
    }
    if !ok {
        draw.fill(r, 0xFF_C6_C6_C6);
    }
}

/// A plain button: dark frame, light face (grey when disabled or pressed), centred label.
pub fn button(draw: &mut dyn DrawContext, r: [f32; 4], label: &str, enabled: bool, color: u32) {
    draw.fill(r, 0xFF_37_37_37);
    draw.fill([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], if enabled { 0xFF_C6_C6_C6 } else { 0xFF_8B_8B_8B });
    let scale = 0.8;
    let w = label.chars().count() as f32 * 6.0 * scale;
    draw.text_scaled(label, [r[0] + (r[2] - w) / 2.0, r[1] + (r[3] - 7.0) / 2.0], color, false, scale);
}

/// `GuiInnerScreen`: the dark green readout with its lines.
pub fn inner_screen(draw: &mut dyn DrawContext, r: [f32; 4], lines: &[String], scale: f32) {
    let mut ok = true;
    for (src, to) in crate::gui::nine_slice([32.0, 32.0], 4.0, r) {
        ok &= draw.sprite("mekanism:inner_screen", src, to, None);
    }
    if !ok {
        draw.fill(r, 0xFF_1A_2A_1A);
    }
    let step = 9.0 * scale + 1.0;
    for (i, line) in lines.iter().enumerate() {
        draw.text_scaled(line, [r[0] + 3.0, r[1] + 3.0 + step * i as f32], 0xFF_3C_FE_9A, false, scale);
    }
}

/// What happened to a fluid container in a slot this tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Moved {
    /// Nothing: no container, nothing to move, or no room in the output slot.
    Nothing,
    /// The container gave this much of this fluid and went to the output slot.
    Took(String, u64),
    /// The container took this much and went to the output slot.
    Gave(u64),
    /// It couldn't be used (not a fluid container, or done) and went to the output slot.
    Out,
}

/// Runs `f` on one item of `stack` held outside the world, with its fluid handler: what `f`
/// answers and the item after.
pub(crate) fn with_item<T>(
    host: &mut dyn ServerHost,
    stack: &mod_api::ItemStack,
    f: impl FnOnce(&mut dyn ServerHost, &mod_api::Transaction, &mod_api::Capability<dyn mod_api::ResourceHandler<mod_api::FluidResource>>) -> T,
) -> Option<(T, Option<mod_api::ItemStack>)> {
    with_item_cap(host, stack, &mod_api::ITEM_FLUIDS, f)
}

/// [`with_item`] for any item capability.
pub(crate) fn with_item_cap<C: ?Sized + 'static, T>(
    host: &mut dyn ServerHost,
    stack: &mod_api::ItemStack,
    key: &mod_api::ItemCapabilityKey<C>,
    f: impl FnOnce(&mut dyn ServerHost, &mod_api::Transaction, &mod_api::Capability<C>) -> T,
) -> Option<(T, Option<mod_api::ItemStack>)> {
    use crate::machine::Stack;
    use mod_api::HostTransaction;
    let one = stack.with_count(1);
    let out: Result<(T, Option<mod_api::ItemStack>), ()> = host.transaction(|h, tx| {
        let place = h.scratch_slots(tx, one).ok().flatten().ok_or(())?;
        let cap = place.capability(h, key).ok_or(())?;
        let answer = f(h, tx, &cap);
        Ok((answer, h.scratch_take_slots(tx, &place).and_then(|(first, caught)| first.or(caught))))
    });
    out.ok()
}

fn fits(host: &dyn mod_api::Host, out: Option<&mod_api::ItemStack>, stack: &mod_api::ItemStack) -> bool {
    use crate::machine::Stack;
    match out {
        None => true,
        Some(o) => o.stacks_with(stack) && o.count() + stack.count() <= host.max_stack_size(o.item()).unwrap_or(64),
    }
}

/// Moves one item of slot `input` to slot `output` as `after`, if it fits.
pub(crate) fn advance(host: &dyn mod_api::Host, items: &mut [Option<mod_api::ItemStack>], input: usize, output: usize, after: mod_api::ItemStack) -> bool {
    use crate::machine::Stack;
    if !fits(host, items[output].as_ref(), &after) {
        return false;
    }
    if let Some(s) = items[input].take() {
        items[input] = (s.count() > 1).then(|| s.with_count(s.count() - 1));
    }
    items[output] = Some(match items[output].take() {
        Some(o) => o.with_count(o.count() + after.count()),
        None => after,
    });
    true
}

/// Empties one fluid container in `input` into a tank (`fillTankFromSlot`): `room` says how
/// much of a fluid the tank takes. The emptied container goes to `output`; one holding nothing,
/// or not a fluid container at all, goes there as it is.
pub fn empty_item(host: &mut dyn ServerHost, items: &mut [Option<mod_api::ItemStack>], input: usize, output: usize, room: impl Fn(&dyn mod_api::Host, &str) -> u64) -> Moved {
    use crate::machine::Stack;
    let Some(stack) = items[input].clone() else { return Moved::Nothing };
    let run = with_item(host, &stack, |h, tx, cap| {
        let mut held = false;
        for i in 0..cap.size(h) {
            if cap.amount(h, i) == 0 {
                continue;
            }
            held = true;
            let Some(resource) = cap.resource(h, i) else { continue };
            let Some(key) = resource.fluid().key() else { continue };
            let id = key.id(&*h);
            let want = room(&*h, &id).min(u64::from(u32::MAX)) as u32;
            if want == 0 {
                continue;
            }
            let took = cap.extract(h, tx, i, &resource, want);
            if took > 0 {
                return (held, Some((id, u64::from(took))));
            }
        }
        (held, None)
    });
    match run {
        Some(((_, Some((id, took))), Some(after))) => {
            if advance(&*host, items, input, output, after) { Moved::Took(id, took) } else { Moved::Nothing }
        }
        Some(((true, _), _)) => Moved::Nothing,
        _ => {
            let one = stack.with_count(1);
            if advance(&*host, items, input, output, one) { Moved::Out } else { Moved::Nothing }
        }
    }
}

/// Fills one fluid container in `input` with up to `amount` of `fluid` (`drainTankIntoSlot`).
/// The filled container goes to `output`; one that takes none of it, or isn't a fluid
/// container, goes there as it is.
pub fn fill_item(host: &mut dyn ServerHost, items: &mut [Option<mod_api::ItemStack>], input: usize, output: usize, fluid: &str, amount: u64) -> Moved {
    use crate::machine::Stack;
    let Some(stack) = items[input].clone() else { return Moved::Nothing };
    if amount == 0 {
        return Moved::Nothing;
    }
    let Some(key) = host.fluid_key(fluid) else { return Moved::Nothing };
    let resource = mod_api::FluidResource::of(&mod_api::FluidStack::new(key, 1));
    let run = with_item(host, &stack, |h, tx, cap| cap.insert_any(h, tx, &resource, amount.min(u64::from(u32::MAX)) as u32));
    match run {
        Some((went, Some(after))) if went > 0 => {
            if advance(&*host, items, input, output, after) { Moved::Gave(u64::from(went)) } else { Moved::Nothing }
        }
        _ => {
            let one = stack.with_count(1);
            if advance(&*host, items, input, output, one) { Moved::Out } else { Moved::Nothing }
        }
    }
}

/// Whether `at` is inside `r`.
pub fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_tanks_survive_short_menu_data() {
        let packed = pack_text("minecraft:water");
        assert!(packed.iter().all(|v| (0..0x8000).contains(v)));
        assert_eq!(unpack_text(&packed), "minecraft:water");
        let tank = Tank { kind: 2, amount: 93_312_000, capacity: 9_331_200_000_000, tint: 0xFF_AA_BB_CC, id: "mekanism:hydrogen".into() };
        let data = tank.write();
        assert_eq!(data.len(), TANK);
        // Amounts are split into 32-bit halves (`machine::split_data`), each slot sent whole.
        assert_eq!(Tank::read(&data), Some(tank));
        assert_eq!(format(1_234_567), "1,234,567");
        assert_eq!(format(999), "999");
    }

    #[test]
    fn energy_reads_back_from_four_slots() {
        let v = 4_000_000_000_123u64;
        assert_eq!(join64(&split64(v)), v);
        assert!(split64(u64::MAX).iter().all(|s| (0..0x1_0000).contains(s)));
        assert_eq!(joules(999), "999 FE");
        assert_eq!(joules(9_999), "9,999 FE");
        assert_eq!(joules(8_000_000_000), "8 GFE");
        assert_eq!(joules(256_000), "256 kFE");
        assert_eq!(joules(1_234_567), "1.23 MFE");
        assert_eq!(joules(i64::MAX as u64), "Infinite");
    }

    #[test]
    fn only_open_containers_are_viewed() {
        viewers("minecraft:overworld", [1, 2, 3], 1);
        assert!(viewed("minecraft:overworld", [1, 2, 3]));
        assert!(!viewed("minecraft:the_nether", [1, 2, 3]));
        viewers("minecraft:overworld", [1, 2, 3], 0);
        assert!(!viewed("minecraft:overworld", [1, 2, 3]));
    }
}
