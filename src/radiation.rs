//! Radiation (`RadiationManager`, `RadiationLevelData`, `RadiationSource`, `PlayerExposure`,
//! `RadiationEntity`, `RadiationScale`, `RadiationUtil`), the hazmat suit's shielding and the
//! geiger counter and dosimeter.
//!
//! - Radioactive chemicals (nuclear waste and spent nuclear waste 0.01 Sv/h per mB, plutonium
//!   0.02, polonium 0.05) released into the world become a radiation source at that block: a
//!   broken tank or machine holding them (its drop loses them), a fission reactor's waste that
//!   doesn't fit its tank, a fission meltdown (its waste ×50).
//! - A source gives magnitude / distance² (at least 1) to blocks within 80 of it (5 chunks), on top
//!   of a 100 nSv/h baseline, and decays by 0.05% a second until under 10 µSv/h.
//! - About once a second a player in survival or adventure takes the dose rate / 3,600 Sv, less
//!   the shielding of the hazmat suit worn (helmet 25%, gown 40%, pants 20%, boots 15%); their
//!   dose decays by 0.05% a second.
//! - A dose above 10 µSv hurts: every tick, when its severity (log scale from 10 µSv to 100 Sv)
//!   beats a roll between 0.1 and 1, half the time it deals max(1, ln(1 + dose)) radiation damage,
//!   and it always adds as much exhaustion.
//! - The geiger counter tells the dose rate where you stand, the dosimeter your dose, each with the
//!   time it will take to decay.
//!
//! Adapted: only players are irradiated (Mekanism: all living entities, and the fission reactor's
//! hot zone); no geiger sounds, HUD readout or radiation command; the waste barrel doesn't decay.

use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, EquipmentSlot, Holder, PlayerRef, ServerHost, Tag, Text};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// `RadiationManager.BASELINE`, `MIN_MAGNITUDE` (Sv/h).
pub const BASELINE: f64 = 0.000_000_1;
pub const MIN_MAGNITUDE: f64 = 0.000_01;
/// `radiationSourceDecayRate`, `radiationTargetDecayRate`.
pub const DECAY: f64 = 0.9995;
/// `radiationChunkCheckRadius` (5) in blocks.
pub const RANGE: i32 = 80;
/// `radiationNegativeEffectsMinSeverity`.
pub const MIN_SEVERITY: f64 = 0.1;
/// `fissionMeltdownRadiationMultiplier`.
pub const MELTDOWN_MULTIPLIER: f64 = 50.0;

/// `chemical_attribute_radioactivity`: Sv/h per mB.
pub fn radioactivity(chemical: &str) -> f64 {
    match chemical {
        "mekanism:nuclear_waste" | "mekanism:spent_nuclear_waste" => 0.01,
        "mekanism:plutonium" => 0.02,
        "mekanism:polonium" => 0.05,
        _ => 0.0,
    }
}

/// `ItemHazmatSuitArmor.getShieldingByArmor`.
pub fn shielding(item: &str) -> f64 {
    match item {
        "mekanism:hazmat_mask" => 0.25,
        "mekanism:hazmat_gown" => 0.4,
        "mekanism:hazmat_pants" => 0.2,
        "mekanism:hazmat_boots" => 0.15,
        _ => 0.0,
    }
}

/// A level's radiation sources (`RadiationLevelData`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sources(pub Vec<([i32; 3], f64)>);

impl Sources {
    pub fn radiate(&mut self, pos: [i32; 3], magnitude: f64) {
        match self.0.iter_mut().find(|(p, _)| *p == pos) {
            Some((_, m)) => *m += magnitude,
            None => self.0.push((pos, magnitude)),
        }
    }

    /// `getRadiationLevelAndMaxMagnitude`: the dose rate at `pos`, and the strongest source in reach.
    pub fn level_at(&self, pos: [i32; 3]) -> (f64, f64) {
        let mut level = BASELINE;
        let mut max = BASELINE;
        for (p, m) in &self.0 {
            if (0..3).any(|i| (p[i] - pos[i]).abs() > RANGE) {
                continue;
            }
            let d2: i64 = (0..3).map(|i| i64::from(p[i] - pos[i]).pow(2)).sum();
            level += m / (d2.max(1) as f64);
            max = max.max(*m);
        }
        (level, max)
    }

    /// `decay`: true when something changed.
    pub fn decay(&mut self) -> bool {
        if self.0.is_empty() {
            return false;
        }
        for (_, m) in self.0.iter_mut() {
            *m *= DECAY;
        }
        self.0.retain(|(_, m)| *m >= MIN_MAGNITUDE);
        true
    }
}

/// `RadiationScale.getScaledDoseSeverity`: 0 to 1, log scale from 10 µSv to 100 Sv.
pub fn severity(dose: f64) -> f64 {
    if dose < MIN_MAGNITUDE {
        return 0.0;
    }
    let low = MIN_MAGNITUDE.log10();
    ((dose.log10() - low) / (100f64.log10() - low)).clamp(0.0, 1.0)
}

/// `RadiationEntity.update`: with a roll in 0..1 for the chance and a coin, the damage and
/// exhaustion this tick (0 for none).
pub fn effect(dose: f64, roll: f64, coin: bool) -> (f32, f32) {
    let severity = severity(dose);
    if severity <= BASELINE {
        return (0.0, 0.0);
    }
    let chance = MIN_SEVERITY + roll * (1.0 - MIN_SEVERITY);
    if severity <= chance {
        return (0.0, 0.0);
    }
    let strength = (dose.ln_1p() as f32).max(1.0);
    (if coin { strength } else { 0.0 }, strength)
}

/// `RadiationUtil.getDecayTime`: ticks until `magnitude` decays under 10 µSv(/h).
pub fn decay_ticks(magnitude: f64) -> u64 {
    let mut m = magnitude;
    let mut ticks = 0;
    while m > MIN_MAGNITUDE && ticks < 20 * 60 * 60 * 24 * 365 {
        m *= DECAY;
        ticks += 20;
    }
    ticks
}

/// `UnitDisplayUtils.getRadiationDisplay` with three decimals, truncated: `12.345 mSv`.
pub fn display(value: f64, unit: &str) -> String {
    if value == 0.0 {
        return format!("0 {unit}");
    }
    const PREFIXES: [(f64, &str); 9] = [(1e-12, "p"), (1e-9, "n"), (1e-6, "μ"), (1e-3, "m"), (1.0, ""), (1e3, "k"), (1e6, "M"), (1e9, "G"), (1e12, "T")];
    let (scale, prefix) = PREFIXES.iter().rev().find(|(s, _)| value >= *s).copied().unwrap_or(PREFIXES[0]);
    let shown = ((value / scale) * 1000.0).floor() / 1000.0;
    format!("{shown:.3} {prefix}{unit}")
}

/// `TextUtils.getHoursMinutes` at 20 ticks a second.
pub fn hours_minutes(ticks: u64) -> (u64, u64) {
    let minutes = ticks.div_ceil(1200);
    (minutes / 60, minutes % 60)
}

fn encode_sources(s: &Sources) -> Result<Compound, AttachmentError> {
    let list = s
        .0
        .iter()
        .map(|(p, m)| {
            let mut c = Compound::new();
            c.insert("x".into(), Tag::Int(p[0]));
            c.insert("y".into(), Tag::Int(p[1]));
            c.insert("z".into(), Tag::Int(p[2]));
            c.insert("radiation".into(), Tag::Double(m.to_bits()));
            Tag::Compound(c)
        })
        .collect();
    let mut out = Compound::new();
    out.insert("sources".into(), Tag::List(list));
    Ok(out)
}

fn decode_sources(c: &Compound) -> Result<Sources, AttachmentError> {
    let Some(Tag::List(list)) = c.get(&"sources".into()) else { return Ok(Sources::default()) };
    let int = |c: &Compound, k: &str| match c.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    Ok(Sources(
        list.iter()
            .filter_map(|t| match t {
                Tag::Compound(s) => match s.get(&"radiation".into()) {
                    Some(Tag::Double(m)) => Some(([int(s, "x"), int(s, "y"), int(s, "z")], f64::from_bits(*m))),
                    _ => None,
                },
                _ => None,
            })
            .collect(),
    ))
}

fn encode_dose(d: &f64) -> Result<Compound, AttachmentError> {
    let mut out = Compound::new();
    out.insert("radiation".into(), Tag::Double(d.to_bits()));
    Ok(out)
}

fn decode_dose(c: &Compound) -> Result<f64, AttachmentError> {
    match c.get(&"radiation".into()) {
        Some(Tag::Double(d)) => Ok(f64::from_bits(*d)),
        _ => Err(AttachmentError::Decode),
    }
}

/// `MekanismAttachmentTypes.RADIATION_LEVEL_DATA`, on the level.
static SOURCES: AttachmentType<Sources> = AttachmentType {
    namespace: "mekanism",
    name: "radiation_sources",
    default: Sources::default,
    codec: Some(AttachmentCodec { encode: encode_sources, decode: decode_sources }),
    copy_on_death: false,
    sync: false,
};

/// `MekanismAttachmentTypes.RADIATION`, on the player (Sv).
static DOSE: AttachmentType<f64> = AttachmentType {
    namespace: "mekanism",
    name: "radiation",
    default: || BASELINE,
    codec: Some(AttachmentCodec { encode: encode_dose, decode: decode_dose }),
    copy_on_death: false,
    sync: false,
};

fn sources(host: &mut dyn ServerHost) -> Sources {
    SOURCES.get_existing(host.attachments(), Holder::Level).ok().flatten().unwrap_or_default()
}

fn set_sources(host: &mut dyn ServerHost, s: Sources) {
    let _ = if s.0.is_empty() { SOURCES.remove(host.attachments(), Holder::Level).map(|_| ()) } else { SOURCES.set(host.attachments(), Holder::Level, s) };
}

/// `IRadiationManager.radiate(level, pos, magnitude)`, in the host's level.
pub fn radiate(host: &mut dyn ServerHost, pos: [i32; 3], magnitude: f64) {
    if magnitude <= 0.0 {
        return;
    }
    let mut s = sources(host);
    s.radiate(pos, magnitude);
    set_sources(host, s);
}

/// `dumpRadiation` of a saved `chemicals` list: radiates what is radioactive and empties it.
pub fn dump_chemicals(host: &mut dyn ServerHost, pos: [i32; 3], saved: &mut Compound) {
    let Some(Tag::List(list)) = saved.get_mut(&"chemicals".into()) else { return };
    let mut total = 0.0;
    for tag in list.iter_mut() {
        let Tag::Compound(c) = tag else { continue };
        let id = match c.get(&"id".into()) {
            Some(Tag::String(s)) => s.to_string_lossy(),
            _ => continue,
        };
        let r = radioactivity(&id);
        if r <= 0.0 {
            continue;
        }
        let amount = match c.get(&"amount".into()) {
            Some(Tag::Int(v)) => f64::from(*v),
            Some(Tag::Long(v)) => *v as f64,
            _ => 0.0,
        };
        total += r * amount;
        c.insert("id".into(), Tag::String(crate::tanks::EMPTY_CHEMICAL.into()));
        c.insert("amount".into(), Tag::Int(0));
    }
    radiate(host, pos, total);
}

static RANDOM: Mutex<u64> = Mutex::new(0x2545_F491_4F6C_DD1D);
fn roll() -> f64 {
    let mut r = RANDOM.lock().unwrap();
    *r ^= *r << 13;
    *r ^= *r >> 7;
    *r ^= *r << 17;
    (*r >> 11) as f64 / (1u64 << 53) as f64
}

/// The game second each dimension last decayed its sources.
static DECAYED: Mutex<BTreeMap<String, i64>> = Mutex::new(BTreeMap::new());

fn resistance(host: &mut dyn ServerHost, player: PlayerRef) -> f64 {
    let Some(living) = host.living(player.entity()) else { return 0.0 };
    let mut total = 0.0;
    for slot in [EquipmentSlot::Head, EquipmentSlot::Chest, EquipmentSlot::Legs, EquipmentSlot::Feet] {
        if let Some(stack) = living.equipment(&*host, slot) {
            total += shielding(&stack.item().id(&*host)) + crate::mekasuit::shielding(&stack);
        }
    }
    total.min(1.0)
}

/// `PlayerExposure.tickServer` and `RadiationEntity.update`, once a tick for each player.
pub fn player_tick(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(level) = player.level(&*host) else { return };
    let now = level.game_time(&*host).unwrap_or(0);
    let second = now / 20;
    let dim = host.dimension().to_owned();
    if now % 20 == 0 && DECAYED.lock().unwrap().insert(dim, second) != Some(second) {
        let mut s = sources(host);
        if s.decay() {
            set_sources(host, s);
        }
    }
    let uuid = player.uuid();
    let playing = !matches!(player.game_mode(&*host), Some(mod_api::GameMode::Creative | mod_api::GameMode::Spectator));
    let mut dose = DOSE.get_existing(host.attachments(), Holder::Player(uuid)).ok().flatten();
    let before = dose;
    if (now + i64::from(player.entity().id())) % 20 == 0 {
        let pos = player.entity().position(&*host).map(|p| p.map(|v| v.floor() as i32));
        let rate = pos.map_or(BASELINE, |p| sources(host).level_at(p).0);
        if rate > BASELINE && playing {
            let taken = rate / 3_600.0 * (1.0 - resistance(host, player));
            dose = Some(dose.unwrap_or(BASELINE) + taken);
        }
        dose = dose.map(|d| (d * DECAY).max(BASELINE));
    }
    if let Some(d) = dose
        && playing
        && player.entity().is_alive(&*host).unwrap_or(false)
    {
        let (damage, exhaustion) = effect(d, roll(), roll() < 0.5);
        if damage > 0.0 && player.entity().hurt(host, "mekanism:radiation", damage, None, None) == Some(true) {
            crate::advancements::fire_damage(host, uuid, "mekanism:radiation", false);
        }
        if exhaustion > 0.0 {
            let _ = player.add_exhaustion(host, exhaustion);
        }
    }
    if dose != before
        && let Some(d) = dose
    {
        let _ = if d <= BASELINE { DOSE.remove(host.attachments(), Holder::Player(uuid)).map(|_| ()) } else { DOSE.set(host.attachments(), Holder::Player(uuid), d) };
    }
}

fn decay_line(ticks: u64) -> Text {
    let (h, m) = hours_minutes(ticks);
    let time = if h > 0 {
        Text::translate("generic.mekanism.hours_minutes", vec![Text::literal(h.to_string()), Text::literal(m.to_string())])
    } else {
        Text::translate("generic.mekanism.minutes", vec![Text::literal(m.to_string())])
    };
    Text::translate("gui.mekanism.radiation_decay_time", vec![time])
}

/// The geiger counter and dosimeter (`ItemGeigerCounter.use`, `ItemDosimeter.use`).
struct Gauge {
    dosimeter: bool,
}

#[mod_api::horizon_part]
impl mod_api::ItemPart for Gauge {
    fn use_item(&self, host: mod_api::HostSide, event: &mut mod_api::UseItemEvent<'_>) -> Option<mod_api::InteractionResult> {
        let mod_api::HostSide::Server(host) = host else { return Some(mod_api::InteractionResult::Success) };
        let player = host.player(event.player)?;
        if player.entity().is_shift_key_down(&*host).unwrap_or(false) {
            return None;
        }
        let (value, unit, decay) = if self.dosimeter {
            let dose = DOSE.get_existing(host.attachments(), Holder::Player(event.player)).ok().flatten().unwrap_or(BASELINE);
            (dose, "Sv", (dose > MIN_MAGNITUDE).then(|| decay_ticks(dose)))
        } else {
            let pos = player.entity().position(&*host).map(|p| p.map(|v| v.floor() as i32)).unwrap_or_default();
            let (level, max) = sources(host).level_at(pos);
            (level, "Sv/h", (level > BASELINE).then(|| decay_ticks(max)))
        };
        let _ = player.tell(host, Text::translate("gui.mekanism.radiation_exposure", vec![Text::literal(display(value, unit))]));
        if let Some(ticks) = decay {
            let _ = player.tell(host, decay_line(ticks));
        }
        Some(mod_api::InteractionResult::Success)
    }
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let geiger = r.item_key("mekanism:geiger_counter");
    r.item_part(geiger, Gauge { dosimeter: false });
    let dosimeter = r.item_key("mekanism:dosimeter");
    r.item_part(dosimeter, Gauge { dosimeter: true });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_fall_off_with_distance_squared_and_add_up() {
        let mut s = Sources::default();
        s.radiate([0, 64, 0], 1.0);
        s.radiate([0, 64, 0], 1.0);
        assert_eq!(s.0.len(), 1);
        assert!((s.level_at([0, 64, 0]).0 - (2.0 + BASELINE)).abs() < 1e-12);
        assert!((s.level_at([0, 64, 1]).0 - (2.0 + BASELINE)).abs() < 1e-12, "distance 1 counts as 1");
        assert!((s.level_at([0, 64, 10]).0 - (0.02 + BASELINE)).abs() < 1e-12);
        assert_eq!(s.level_at([0, 64, 81]).0, BASELINE, "out of reach");
        assert_eq!(s.level_at([0, 64, 10]).1, 2.0);
    }

    #[test]
    fn sources_decay_and_vanish_under_ten_microsieverts() {
        let mut s = Sources(vec![([0, 0, 0], 1.0), ([5, 0, 0], 0.000_010_001)]);
        assert!(s.decay());
        assert_eq!(s.0, vec![([0, 0, 0], 0.9995)]);
        assert!(!Sources::default().decay());
    }

    #[test]
    fn severity_is_a_log_scale_from_ten_microsieverts_to_a_hundred() {
        assert_eq!(severity(0.000_001), 0.0);
        assert!(severity(MIN_MAGNITUDE).abs() < 1e-12);
        assert!((severity(100.0) - 1.0).abs() < 1e-12);
        assert!((severity(1.0) - 5.0 / 7.0).abs() < 1e-12);
    }

    #[test]
    fn a_heavy_dose_hurts_by_its_log_and_a_light_one_never() {
        assert_eq!(effect(0.000_02, 0.0, true), (0.0, 0.0), "severity under the 0.1 floor");
        assert_eq!(effect(10.0, 0.5, true), ((10f64.ln_1p()) as f32, (10f64.ln_1p()) as f32));
        assert_eq!(effect(10.0, 0.5, false), (0.0, (10f64.ln_1p()) as f32));
        assert_eq!(effect(0.5, 0.0, true), (1.0, 1.0), "at least 1");
        assert_eq!(effect(10.0, 1.0, true), (0.0, 0.0), "the roll can beat it");
    }

    #[test]
    fn hazmat_shields_fully_and_chemicals_have_mekanisms_radioactivity() {
        let all: f64 = ["mekanism:hazmat_mask", "mekanism:hazmat_gown", "mekanism:hazmat_pants", "mekanism:hazmat_boots"].iter().map(|i| shielding(i)).sum();
        assert!((all - 1.0).abs() < 1e-12);
        assert_eq!(radioactivity("mekanism:polonium"), 0.05);
        assert_eq!(radioactivity("mekanism:hydrogen"), 0.0);
    }

    #[test]
    fn readouts_use_si_prefixes_and_hours() {
        // As Mekanism's own `d / value` and truncation give it.
        assert_eq!(display(BASELINE, "Sv/h"), "99.999 nSv/h");
        assert_eq!(display(0.0123456, "Sv"), "12.345 mSv");
        assert_eq!(display(2.0, "Sv"), "2.000 Sv");
        assert_eq!(hours_minutes(1_200), (0, 1));
        assert_eq!(hours_minutes(20 * 60 * 90 + 1), (1, 31));
        // 1 Sv/h takes about 6.3 hours to fall under 10 µSv/h at 0.05% a second.
        let t = decay_ticks(1.0);
        assert!((22_000 * 20..24_000 * 20).contains(&t), "{t}");
    }
}
