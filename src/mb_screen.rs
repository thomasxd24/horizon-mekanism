//! Shared pieces of the multiblock screens (`GuiDynamicTank`, `GuiInductionMatrix`, ...).
//!
//! A multiblock's blocks don't tick in this port unless someone has its screen open: Horizon
//! says when the number of players with a mod container open changes
//! (`mod_container_viewers`), and the blocks' ticks fill their menu data only while a player
//! is looking. What a screen shows goes in menu data slots, 16 bits each (API gap 4): amounts
//! split over two slots, and a fluid's or chemical's id spelled out two characters a slot.

use mod_api::{ClientHost, DrawContext};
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
        let split = |v: u64| crate::machine::split_data(v.min(u64::from(u32::MAX)) as i64);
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

/// `UnitDisplayUtils.getDisplayShort` for joules: three significant decimals with an SI prefix.
pub fn joules(v: u64) -> String {
    const PREFIXES: [&str; 7] = ["", "k", "M", "G", "T", "P", "E"];
    let mut value = v as f64;
    let mut i = 0;
    while value >= 1000.0 && i < PREFIXES.len() - 1 {
        value /= 1000.0;
        i += 1;
    }
    if i == 0 { format!("{v} J") } else { format!("{value:.2} {}J", PREFIXES[i]) }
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
    s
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
        let tank = Tank { kind: 2, amount: 93_312_000, capacity: 93_312_000, tint: 0xFF_AA_BB_CC, id: "mekanism:hydrogen".into() };
        let data = tank.write();
        assert_eq!(data.len(), TANK);
        // Amounts are split into 16-bit halves (`machine::split_data`), joined back masked.
        assert!(data.iter().all(|v| (0..0x1_0000).contains(v)));
        assert_eq!(Tank::read(&data), Some(tank));
        assert_eq!(format(1_234_567), "1,234,567");
        assert_eq!(format(999), "999");
    }

    #[test]
    fn energy_reads_back_from_four_slots() {
        let v = 4_000_000_000_123u64;
        assert_eq!(join64(&split64(v)), v);
        assert!(split64(u64::MAX).iter().all(|s| (0..0x1_0000).contains(s)));
        assert_eq!(joules(999), "999 J");
        assert_eq!(joules(8_000_000_000), "8.00 GJ");
        assert_eq!(joules(256_000), "256.00 kJ");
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
