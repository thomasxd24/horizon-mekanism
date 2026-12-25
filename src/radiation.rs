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
//! - Other living things near a source take a dose the same way and are hurt by it
//!   (`PlayerExposure.onLivingTick`).
//! - Each client learns the rate and dose where its player stands, for the geiger crackle
//!   (`GeigerSound`: slow, medium, elevated or fast, looped by `gear_sound.rs`) and the MekaSuit
//!   helmet's HUD (`helmet_hud.rs`).
//!
//! Adapted: mobs are looked at once a second, only within reach of a source, and their effects
//! rolled then (Mekanism: every tick); no radiation command; the waste barrel doesn't decay.

use mod_api::{AttachmentCodec, AttachmentError, AttachmentType, Compound, EquipmentSlot, Holder, PlayerRef, ServerHost, Tag, Text};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// `RadiationManager.BASELINE`, `MIN_MAGNITUDE` (Sv/h).
pub const BASELINE: f64 = 0.000_000_1;
pub const MIN_MAGNITUDE: f64 = 0.000_01;
/// `radiationSourceDecayRate` (a setting, `server_config.rs`).
fn source_decay() -> f64 {
    crate::server_config::get().radiation_source_decay
}
/// `radiationTargetDecayRate`.
fn target_decay() -> f64 {
    crate::server_config::get().radiation_target_decay
}
/// `radiationChunkCheckRadius` (5) in blocks.
fn range() -> i32 {
    crate::server_config::get().radiation_chunk_radius * 16
}
/// `radiationNegativeEffectsMinSeverity`.
fn min_severity() -> f64 {
    crate::server_config::get().radiation_min_severity
}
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
        let range = range();
        for (p, m) in &self.0 {
            if (0..3).any(|i| (p[i] - pos[i]).abs() > range) {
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
        let decay = source_decay();
        for (_, m) in self.0.iter_mut() {
            *m *= decay;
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
    let min = min_severity();
    let chance = min + roll * (1.0 - min);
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
    let decay = source_decay();
    while m > MIN_MAGNITUDE && ticks < 20 * 60 * 60 * 24 * 365 {
        m *= decay;
        ticks += 20;
    }
    ticks
}

/// `UnitDisplayUtils.getRadiationDisplay` with three decimals, truncated: `12.345 mSv`.
pub fn display(value: f64, unit: &str) -> String {
    display_places(value, unit, 3)
}

/// `getRadiationDisplay` with `places` decimals.
pub fn display_places(value: f64, unit: &str, places: usize) -> String {
    if value == 0.0 {
        return format!("0 {unit}");
    }
    const PREFIXES: [(f64, &str); 9] = [(1e-12, "p"), (1e-9, "n"), (1e-6, "μ"), (1e-3, "m"), (1.0, ""), (1e3, "k"), (1e6, "M"), (1e9, "G"), (1e12, "T")];
    let (scale, prefix) = PREFIXES.iter().rev().find(|(s, _)| value >= *s).copied().unwrap_or(PREFIXES[0]);
    let f = 10f64.powi(places as i32);
    let shown = ((value / scale) * f).floor() / f;
    format!("{shown:.places$} {prefix}{unit}")
}

/// `RadiationScale.get` of a dose rate: 0 none, 1 low, 2 medium, 3 elevated, 4 high, 5 extreme.
pub fn scale(rate: f64) -> usize {
    [MIN_MAGNITUDE, 0.001, 0.1, 10.0, 100.0].iter().filter(|t| rate >= **t).count()
}

/// The geiger loop of a scale (`RadiationScale.getSoundEvent`), played by `gear_sound.rs`.
pub fn geiger(scale: usize) -> Option<&'static str> {
    match scale {
        1 => Some("mekanism:item.geiger_slow"),
        2 => Some("mekanism:item.geiger_medium"),
        3 | 4 => Some("mekanism:item.geiger_elevated"),
        5 => Some("mekanism:item.geiger_fast"),
        _ => None,
    }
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
    if magnitude <= 0.0 || !crate::settings::server_bool(&*host, crate::settings::RADIATION, true) {
        return;
    }
    let mut s = sources(host);
    s.radiate(pos, magnitude);
    set_sources(host, s);
}

/// `getRadiationLevel`: the dose rate at `pos` in the host's level.
pub fn level_at(host: &mut dyn ServerHost, pos: [i32; 3]) -> f64 {
    sources(host).level_at(pos).0
}

/// `clearSources`: every source in the host's level goes.
pub fn clear_sources(host: &mut dyn ServerHost) {
    set_sources(host, Sources::default());
}

/// A living entity's dose (`RADIATION_ENTITY`'s `getRadiation`): a player's or a mob's.
pub fn dose_of(host: &mut dyn ServerHost, e: mod_api::EntityRef) -> f64 {
    let holder = match e.uuid(host).filter(|u| host.player(*u).is_some()) {
        Some(u) => Holder::Player(u),
        None => Holder::Entity(e.id()),
    };
    DOSE.get_existing(host.attachments(), holder).ok().flatten().unwrap_or(BASELINE)
}

/// `RADIATION_ENTITY`'s `set`: a mob given a dose is tracked so it decays and hurts.
pub fn set_dose(host: &mut dyn ServerHost, e: mod_api::EntityRef, dose: f64) {
    let dose = dose.max(BASELINE);
    let holder = match e.uuid(host).filter(|u| host.player(*u).is_some()) {
        Some(u) => Holder::Player(u),
        None => {
            if dose > BASELINE {
                DOSED.lock().unwrap().entry(host.dimension().to_owned()).or_default().insert(e.id());
            }
            Holder::Entity(e.id())
        }
    };
    let _ = if dose <= BASELINE { DOSE.remove(host.attachments(), holder).map(|_| ()) } else { DOSE.set(host.attachments(), holder, dose) };
}

/// Empties what is radioactive in a saved `chemicals` list; the radiation it held.
pub fn take_radioactive(saved: &mut Compound) -> f64 {
    let Some(Tag::List(list)) = saved.get_mut(&"chemicals".into()) else { return 0.0 };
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
    total
}

/// `dumpRadiation` of a saved `chemicals` list: radiates what is radioactive and empties it.
pub fn dump_chemicals(host: &mut dyn ServerHost, pos: [i32; 3], saved: &mut Compound) {
    if saved.contains_key(&"chemicals".into()) {
        let total = take_radioactive(saved);
        radiate(host, pos, total);
    }
}

/// `ChemicalContainerType.dumpOrClearContents` on a saved `chemicals` list (the dump buttons,
/// `IHasDumpButton`): every tank is emptied, and what was radioactive radiates.
pub fn dump_or_clear(host: &mut dyn ServerHost, pos: [i32; 3], saved: &mut Compound) {
    let total = clear_chemicals(saved);
    radiate(host, pos, total);
}

/// Empties every tank of a saved `chemicals` list; answers the radiation they held.
fn clear_chemicals(saved: &mut Compound) -> f64 {
    let total = take_radioactive(saved);
    if let Some(Tag::List(list)) = saved.get_mut(&"chemicals".into()) {
        for tag in list.iter_mut() {
            let Tag::Compound(c) = tag else { continue };
            c.insert("id".into(), Tag::String(crate::tanks::EMPTY_CHEMICAL.into()));
            c.insert("amount".into(), Tag::Long(0));
        }
    }
    total
}

static RANDOM: Mutex<u64> = Mutex::new(0x2545_F491_4F6C_DD1D);
pub(crate) fn roll() -> f64 {
    let mut r = RANDOM.lock().unwrap();
    *r ^= *r << 13;
    *r ^= *r >> 7;
    *r ^= *r << 17;
    (*r >> 11) as f64 / (1u64 << 53) as f64
}

/// The game second each dimension last decayed its sources.
static DECAYED: Mutex<BTreeMap<String, i64>> = Mutex::new(BTreeMap::new());
/// The exposure last sent to each player.
static SENT: Mutex<BTreeMap<u128, (String, String)>> = Mutex::new(BTreeMap::new());

/// Mobs carrying a dose, by dimension, so they keep decaying and hurting once out of reach.
static DOSED: Mutex<BTreeMap<String, std::collections::BTreeSet<u32>>> = Mutex::new(BTreeMap::new());

/// Once a second for a dimension: living things other than players near a source take their
/// dose, and every dosed one decays and rolls its effects.
fn mobs_tick(host: &mut dyn ServerHost, level: mod_api::LevelRef, s: &Sources) {
    let dim = host.dimension().to_owned();
    let mut ids: std::collections::BTreeSet<u32> = DOSED.lock().unwrap().get(&dim).cloned().unwrap_or_default();
    for (p, _) in &s.0 {
        let min = p.map(|v| f64::from(v - range()));
        let max = p.map(|v| f64::from(v + range() + 1));
        for e in level.entities_in(&*host, min, max).unwrap_or_default() {
            if e.kind(&*host).is_some_and(|k| k.id(&*host) != "minecraft:player") && host.living(e).is_some() {
                ids.insert(e.id());
            }
        }
    }
    let mut keep = std::collections::BTreeSet::new();
    for id in ids {
        let Some(e) = host.entity(id) else { continue };
        if host.living(e).is_none() || !e.is_alive(&*host).unwrap_or(false) {
            continue;
        }
        // The same attachment as a player's dose (`MekanismAttachmentTypes.RADIATION`).
        let holder = Holder::Entity(id);
        let mut dose = DOSE.get_existing(host.attachments(), holder).ok().flatten().unwrap_or(BASELINE);
        if let Some(pos) = e.position(&*host) {
            let rate = s.level_at(pos.map(|v| v.floor() as i32)).0;
            if rate > BASELINE {
                dose += rate / 3_600.0;
            }
        }
        dose = (dose * target_decay()).max(BASELINE);
        let (damage, _) = effect(dose, roll(), roll() < 0.5);
        if damage > 0.0 {
            let _ = e.hurt(host, "mekanism:radiation", damage, None, None);
        }
        if dose > BASELINE {
            let _ = DOSE.set(host.attachments(), holder, dose);
            keep.insert(id);
        } else {
            let _ = DOSE.remove(host.attachments(), holder);
        }
    }
    DOSED.lock().unwrap().insert(dim, keep);
}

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
    // `radiationEnabled`: off, nothing radiates and no dose changes.
    if !crate::settings::server_bool(&*host, crate::settings::RADIATION, true) {
        return;
    }
    let Some(level) = player.level(&*host) else { return };
    let now = level.game_time(&*host).unwrap_or(0);
    let second = now / 20;
    let dim = host.dimension().to_owned();
    if now % 20 == 0 && DECAYED.lock().unwrap().insert(dim, second) != Some(second) {
        let mut s = sources(host);
        if s.decay() {
            set_sources(host, s);
        }
        let s = sources(host);
        if !s.0.is_empty() || DOSED.lock().unwrap().get(host.dimension()).is_some_and(|d| !d.is_empty()) {
            mobs_tick(host, level, &s);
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
        dose = dose.map(|d| (d * target_decay()).max(BASELINE));
        // What the player hears and their HUD shows.
        let (rate, max) = pos.map_or((BASELINE, BASELINE), |p| sources(host).level_at(p));
        let d = dose.unwrap_or(BASELINE);
        let shown = (display_places(rate, "Sv/h", 2), display_places(d, "Sv", 2));
        if SENT.lock().unwrap().get(&uuid) != Some(&shown) {
            SENT.lock().unwrap().insert(uuid, shown);
            crate::helmet_hud::send(host, player, crate::helmet_hud::Exposure { rate, max, dose: d });
        }
    }
    if let Some(d) = dose
        && playing
        && player.entity().is_alive(&*host).unwrap_or(false)
    {
        let (damage, exhaustion) = effect(d, roll(), roll() < 0.5);
        let totems = crate::hardcore::totems(&*host, uuid);
        if damage > 0.0 && player.entity().hurt(host, "mekanism:radiation", damage, None, None) == Some(true) {
            // `radiation_poisoning_death` asks for the hit that killed, or used a totem in a
            // hardcore world.
            let killed = player.entity().is_alive(&*host) == Some(false)
                || host.living(player.entity()).and_then(|l| l.health(&*host)).is_some_and(|h| h <= 0.0)
                || crate::hardcore::totem_used(&*host, uuid, totems);
            crate::advancements::fire_damage(host, uuid, "mekanism:radiation", killed);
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

/// `RadiationParticle`'s colour.
const PARTICLE_RGB: [f32; 3] = [0.2, 0.66, 0.32];

static PARTICLE: std::sync::OnceLock<mod_api::ParticleKey> = std::sync::OnceLock::new();
static CLIENT_RANDOM: Mutex<u64> = Mutex::new(0x9E37_79B9_7F4A_7C15);

fn client_random() -> u64 {
    let mut x = CLIENT_RANDOM.lock().unwrap();
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x
}

/// A block's most radiation motes a tick, saved and sent to clients while it isn't 0
/// (`TileEntityMekanism.radiationScale` in the reduced update tag).
pub const MOTES: &str = "radiation_motes";

/// `ITileRadioactive.calculateRadiationScale` × 10 (`getRadiationParticleCount`): how full the
/// tanks are of radioactive chemicals, averaged over all of them. A tank without room counts as
/// full.
fn motes(tanks: &[crate::chemical::ChemicalTank]) -> i32 {
    if tanks.is_empty() {
        return 0;
    }
    let full = |t: &crate::chemical::ChemicalTank| match &t.chemical {
        Some(id) if t.amount > 0 && radioactivity(id) > 0.0 => {
            if t.capacity == 0 { 1.0 } else { t.amount as f32 / t.capacity as f32 }
        }
        _ => 0.0,
    };
    (10.0 * tanks.iter().map(full).sum::<f32>() / tanks.len() as f32) as i32
}

/// Every tick of a block with chemical tanks: keeps [`MOTES`] and tells clients when it changes.
pub fn track(host: &mut dyn ServerHost, pos: [i32; 3], nbt: &mut Compound, tanks: &[crate::chemical::ChemicalTank]) {
    let mut now = motes(tanks);
    if now > 0 && !crate::settings::server_bool(&*host, crate::settings::RADIATION, true) {
        now = 0;
    }
    let was = match nbt.get(&MOTES.into()) {
        Some(Tag::Int(n)) => *n,
        _ => 0,
    };
    if now != was {
        // 0 stays for the update that tells clients, as they merge what they get.
        nbt.insert(MOTES.into(), Tag::Int(now));
        host.block_entity_sync(pos);
    }
}

/// `BlockMekanism.animateTick`: motes around a block that holds radioactive chemicals.
pub fn animate_tick(host: &mut dyn mod_api::ClientHost, event: &mut mod_api::BlockAnimateTickEvent<'_>) {
    use mod_api::RandomSource;
    let Some(&key) = PARTICLE.get() else { return };
    let count = || {
        let level = host.local_player()?.entity().level(&*host)?;
        let data = host.block_entity(level, event.pos)?.data(&*host)?;
        match data.get(&MOTES.into()) {
            Some(Tag::Int(n)) if *n > 0 => Some(*n as u64),
            _ => None,
        }
    };
    let Some(most) = count() else { return };
    let pos = event.pos;
    for _ in 0..client_random() % most {
        let at = std::array::from_fn(|i| f64::from(pos[i]) - 0.1 + f64::from(event.random.next_double() as f32) * 1.2);
        let _ = host.add_particle(&mod_api::ParticleOptions::simple(key), at, [0.0; 3]);
    }
}

/// `ClientRadiation.tickClient`: every other tick, up to the dose rate's scale × 100 green
/// motes drift around the player, within 30 blocks (`radiationParticleCount`, `...Radius`).
pub fn client_tick(host: &mut dyn mod_api::ClientHost) {
    let Some(player) = host.local_player().filter(|_| !host.is_paused()) else { return };
    let Some(&key) = PARTICLE.get() else { return };
    let level = scale(crate::helmet_hud::exposure().rate) as u64;
    let most = crate::config::client::RADIATION_PARTICLE_COUNT.get() as u64;
    if level == 0 || most == 0 || client_random().is_multiple_of(2) {
        return;
    }
    let Some(at) = player.entity().position(&*host) else { return };
    let count = client_random() % (level * most);
    let radius = crate::config::client::RADIATION_PARTICLE_RADIUS.get() as f64;
    let unit = |r: u64| (r >> 11) as f64 / (1u64 << 53) as f64;
    for _ in 0..count {
        let p = std::array::from_fn(|i| at[i] + unit(client_random()) * radius * 2.0 - radius);
        let _ = host.add_particle(&mod_api::ParticleOptions::simple(key), p, [0.0; 3]);
    }
}

/// `RadiationParticle`: vanilla smoke (`BaseAshSmokeParticle`) tinted green: it lives 8 to 40
/// ticks, drifts and rises a little (gravity −0.1, friction 0.96), grows to its size in its first
/// 32nd of life and walks its eight sprites by age.
struct RadiationMote;

impl RadiationMote {
    /// A number in [0, 1) from the particle's spawn point and `salt` (a tick has no random).
    fn roll(p: [f64; 3], salt: u64) -> f64 {
        let mut x = p.iter().fold(salt.wrapping_mul(0x9E37_79B9_7F4A_7C15), |h, v| (h ^ v.to_bits()).wrapping_mul(0x100_0000_01B3));
        x ^= x >> 33;
        x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        x ^= x >> 33;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl mod_api::ParticleProvider for RadiationMote {
    fn tick(&self, particle: &mut mod_api::ModParticle) {
        if particle.state[3] == 0.0 {
            // Spawn (`Particle` and `BaseAshSmokeParticle` constructors).
            let p = particle.position;
            let mut v: [f64; 3] = std::array::from_fn(|i| (Self::roll(p, i as u64) * 2.0 - 1.0) * 0.4);
            let speed = (Self::roll(p, 3) + Self::roll(p, 4) + 1.0) * 0.15;
            let length = v.iter().map(|c| c * c).sum::<f64>().sqrt().max(1e-6);
            v = v.map(|c| c / length * speed * 0.4);
            v[1] += 0.1;
            particle.state = [v[0] * 0.1, v[1] * 0.1, v[2] * 0.1, 1.0];
            particle.lifetime = ((8.0 / (Self::roll(p, 5) * 0.8 + 0.2)) as i32).max(1);
            particle.rgba = [PARTICLE_RGB[0], PARTICLE_RGB[1], PARTICLE_RGB[2], 1.0];
            particle.state[3] = 0.1 * (Self::roll(p, 6) * 0.5 + 0.5) * 2.0 * 0.75;
        }
        let full = particle.state[3] as f32;
        let mut v = [particle.state[0], particle.state[1] + 0.004, particle.state[2]];
        particle.position = std::array::from_fn(|i| particle.position[i] + v[i]);
        v = v.map(|c| c * 0.96);
        particle.state[0] = v[0];
        particle.state[1] = v[1];
        particle.state[2] = v[2];
        let life = particle.lifetime.max(1) as f32;
        particle.size = full * (particle.age as f32 / life * 32.0).clamp(0.0, 1.0);
        particle.frame = (particle.age * 7 / particle.lifetime.max(1)).clamp(0, 7) as u32;
    }
}

/// The `register_particle_providers` hook.
pub fn register_particle_providers(event: &mut mod_api::RegisterParticleProvidersEvent<'_>) {
    event.providers.register("mekanism:radiation".into(), std::sync::Arc::new(RadiationMote));
}

pub fn register(r: &mut dyn mod_api::Registrar) {
    let _ = PARTICLE.set(r.particle_key("mekanism:radiation"));
    let geiger = r.item_key("mekanism:geiger_counter");
    r.item_part(geiger, Gauge { dosimeter: false });
    let dosimeter = r.item_key("mekanism:dosimeter");
    r.item_part(dosimeter, Gauge { dosimeter: true });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dump button empties a tank whatever it holds, not only a radioactive one.
    #[test]
    fn motes_follow_how_full_the_tanks_are() {
        let tank = |id: &str, amount| {
            let mut t = crate::chemical::ChemicalTank::new(100);
            t.insert(id, amount, false);
            t
        };
        assert_eq!(motes(&[tank("mekanism:nuclear_waste", 100)]), 10);
        assert_eq!(motes(&[tank("mekanism:nuclear_waste", 50), tank("mekanism:oxygen", 100)]), 2);
        assert_eq!(motes(&[tank("mekanism:oxygen", 100)]), 0);
        assert_eq!(motes(&[]), 0);
    }

    #[test]
    fn dumping_empties_every_chemical() {
        let tank = |id: &str| crate::chemical::ChemicalTank { chemical: Some(id.into()), amount: 100, capacity: 1_000 };
        let mut saved = Compound::new();
        saved.insert("chemicals".into(), crate::tanks::chemicals_tag(&[tank("mekanism:redstone"), tank("mekanism:osmium")]));
        assert_eq!(clear_chemicals(&mut saved), 0.0);
        assert!(crate::tanks::read_chemicals(&saved, &[1_000, 1_000]).iter().all(|t| t.amount == 0));
    }

    #[test]
    fn the_geiger_crackles_by_scale() {
        assert_eq!([scale(BASELINE), scale(0.000_02), scale(0.01), scale(1.0), scale(50.0), scale(500.0)], [0, 1, 2, 3, 4, 5]);
        // Nothing at the baseline.
        assert_eq!(geiger(scale(BASELINE)), None);
        assert_eq!(geiger(scale(0.000_02)), Some("mekanism:item.geiger_slow"));
        assert_eq!(geiger(scale(0.01)), Some("mekanism:item.geiger_medium"));
        assert_eq!(display_places(0.012_345, "Sv/h", 2), "12.34 mSv/h");
    }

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
