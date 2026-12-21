//! The laser and the laser amplifier (`TileEntityBasicLaser`, `TileEntityLaser`,
//! `TileEntityLaserAmplifier`, `TileEntityLaserReceptor`).
//!
//! A laser takes energy (80, four ticks of its use) and fires 20 a tick out of its front, up to
//! 64 blocks, at the first block in the way. A laser amplifier takes what lasers fire into it
//! (up to 5,000,000) and fires all it holds the same way each tick its redstone control lets it;
//! a sneaking configurator click steps that control through ignored, normal, inverted and pulse
//! (Mekanism sets it in the amplifier's screen). Entities in the beam are set on fire and hurt,
//! half a heart for every 2,500 it carries, each taking from the beam what it took in damage.
//! What is left hits the block: an amplifier takes what fits, a fusion reactor's laser focus
//! matrix takes it all as heat, and any other block is dug once 100,000 per point of hardness
//! has hit it, dropping as to an atomic disassembler. No beam is drawn.
//!
//! The laser tractor beam (`TileEntityLaserTractorBeam`) takes beams as an amplifier does (up to
//! 5,000,000) and fires all it holds every tick; what its beam digs, and dropped items its beam
//! touches, go into its 27 slots, the rest dropping two blocks in front of it. With an
//! experience containment upgrade in its upgrade slot, the experience of what it digs is kept
//! (`storedExperience`) until a player takes it with the screen's button; without one, dug
//! blocks drop their experience as usual.

use mod_api::{BlockEntityEvent, BlockEntityTickEvent, BlockKey, Compound, Direction, Host, InteractionResult, LevelRef, LevelSide, ModEnergyBuffer, Registrar, ServerHost, Tag};
use crate::machine::Stack as _;
use std::sync::OnceLock;

/// `usage.laser`, and the storage machines get: four ticks of it (`AttributeEnergy`).
pub const LASER_USAGE: i64 = 20;
pub const LASER_STORAGE: i64 = LASER_USAGE * 4;
/// `storage.laserAmplifier`.
pub const AMPLIFIER_STORAGE: i64 = 5_000_000;
/// `storage.laserTractorBeam`.
pub const TRACTOR_STORAGE: i64 = 5_000_000;
/// The tractor beam's slots: three rows of nine from 8,16.
pub(crate) const TRACTOR_SLOTS: usize = 27;
/// The tractor beam's upgrade slot (`AttributeUpgradeSupport.XP_CONTAINMENT_ONLY`).
pub const UPGRADE_SLOT: usize = TRACTOR_SLOTS;
const XP_UPGRADE: &str = "mekanism:xp_containment";
/// The tractor beam's menu data: energy (4), whether the upgrade is in, stored experience (2).
pub(crate) const TRACTOR_DATA: usize = 7;
/// The screen's button that gives the stored experience (`GuiXpContainmentTab`).
const XP_BUTTON: [f32; 4] = [146.0, 3.0, 22.0, 11.0];
/// `general.laserRange`.
pub const RANGE: i32 = 64;
/// `general.laserEnergyPerHardness`, `general.laserEnergyPerDamage`.
pub const ENERGY_PER_HARDNESS: f64 = 100_000.0;
pub const ENERGY_PER_DAMAGE: f64 = 2_500.0;
/// `RedstoneControl`, in Mekanism's order.
const CONTROLS: [&str; 4] = ["disabled", "high", "low", "pulse"];

struct Keys {
    laser: BlockKey,
    amplifier: BlockKey,
    tractor: BlockKey,
    air: [BlockKey; 3],
    disassembler: mod_api::ItemKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

/// Whether `block` is the laser amplifier (its redstone control rides on configuration cards).
pub fn is_amplifier(block: mod_api::BlockKey) -> bool {
    KEYS.get().is_some_and(|k| k.amplifier == block)
}

/// Whether an amplifier with redstone control `control` may fire (`canFunction`).
pub fn can_fire(control: &str, powered: bool, was_powered: bool) -> bool {
    match control {
        "high" => powered,
        "low" => !powered,
        "pulse" => powered && !was_powered,
        _ => true,
    }
}

fn text(data: &Compound, key: &str) -> Option<String> {
    match data.get(&key.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// `getEnergyScale`: the beam's width, 0.1 to 0.6.
pub fn beam_width(energy: i64) -> f64 {
    (energy as f64 / LASER_USAGE as f64 / 10.0).min(0.6)
}

/// Whether a shield held up by something at `at` looking along `yaw` faces a beam from `from`
/// (`blocks_attacks`' default 90 degree horizontal angle).
pub fn shield_faces(yaw: f32, at: [f64; 3], from: [f64; 3]) -> bool {
    let r = f64::from(yaw).to_radians();
    let view = [-r.sin(), r.cos()];
    let to = [from[0] - at[0], from[2] - at[2]];
    view[0] * to[0] + view[1] * to[1] >= 0.0
}

/// A shield's wear for blocking `damage` (vanilla `item_damage`: nothing under 3, then one plus
/// the whole damage).
pub fn shield_wear(damage: f32) -> i32 {
    if damage < 3.0 { 0 } else { 1 + damage.floor().min(i32::MAX as f32) as i32 }
}

const BEAM_SPRITE: &str = "minecraft:block/white_concrete";
const BEAM_TINT: u32 = 0xFF_30_30;

/// The beam's box in texels of the laser's own block: from its front face out `length` blocks
/// along `normal`, `width` blocks thick.
pub fn beam_texels(normal: [i32; 3], length: f32, width: f32) -> ([f32; 3], [f32; 3]) {
    let mut from = [0.0; 3];
    let mut to = [0.0; 3];
    for i in 0..3 {
        let n = normal[i] as f32;
        if n == 0.0 {
            from[i] = 8.0 - width * 8.0;
            to[i] = 8.0 + width * 8.0;
        } else {
            let a = 8.0 + n * 8.0;
            let b = 8.0 + n * (8.0 + length * 16.0);
            from[i] = a.min(b);
            to[i] = a.max(b);
        }
    }
    (from, to)
}

/// The box the beam fills from `from` to `to` (`getLaserBox`).
fn beam_box(facing: Direction, from: [f64; 3], to: [f64; 3], width: f64) -> ([f64; 3], [f64; 3]) {
    let axis = facing.normal().iter().position(|v| *v != 0).unwrap_or(0);
    let mut min = [0.0; 3];
    let mut max = [0.0; 3];
    for i in 0..3 {
        let grow = if i == axis { 0.0 } else { width / 2.0 };
        min[i] = from[i].min(to[i]) - grow;
        max[i] = from[i].max(to[i]) + grow;
    }
    (min, max)
}

/// Puts as much of `stack` as fits into `items`, stacking first, then into empty slots
/// (`IMekanismResourceHandler.insert`). What didn't fit.
pub fn collect<S: crate::machine::Stack>(items: &mut [Option<S>], stack: &S, max: u32) -> u32 {
    let mut left = stack.count();
    for pass in 0..2 {
        for slot in items.iter_mut() {
            if left == 0 {
                return 0;
            }
            let room = match slot {
                Some(held) if pass == 0 && held.stacks_with(stack) => max.saturating_sub(held.count()),
                None if pass == 1 => max,
                _ => continue,
            };
            let n = room.min(left);
            if n > 0 {
                crate::machine::put(slot, &stack.with_count(n));
                left -= n;
            }
        }
    }
    left
}

/// A beam's catch for a tractor beam: its slots, and where what doesn't fit drops.
struct Catch<'a> {
    items: &'a mut Vec<Option<mod_api::ItemStack>>,
    drop_at: [i32; 3],
    /// Whether experience is contained, and how much is.
    contain: bool,
    experience: i64,
}

/// Experience kept after `got` more (`Integer.MAX_VALUE` at most).
pub fn contained(stored: i64, got: i64) -> i64 {
    (stored + got.max(0)).min(i64::from(i32::MAX))
}

fn experience_of(nbt: &Compound) -> i64 {
    match nbt.get(&"experience".into()) {
        Some(Tag::Int(v)) => i64::from(*v),
        _ => 0,
    }
}

impl Catch<'_> {
    fn take(&mut self, host: &dyn Host, stack: mod_api::ItemStack) -> u32 {
        self.items.resize(self.items.len().max(TRACTOR_SLOTS), None);
        let max = host.max_stack_size(stack.item()).unwrap_or(64).max(1);
        collect(&mut self.items[..TRACTOR_SLOTS], &stack, max)
    }
}

/// Fires `energy` out of the front of the laser at `pos` (`TileEntityBasicLaser.fireLaser`),
/// keeping its digging in `nbt`; a tractor beam's catch goes into `catch`.
fn fire(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], facing: Direction, energy: i64, nbt: &mut Compound, mut catch: Option<&mut Catch<'_>>) {
    let Some(keys) = KEYS.get() else { return };
    let n = facing.normal();
    let centre = |p: [i32; 3]| [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5];
    let along = |d: f64| {
        let c = centre(pos);
        [c[0] + f64::from(n[0]) * d, c[1] + f64::from(n[1]) * d, c[2] + f64::from(n[2]) * d]
    };
    let from = along(0.501);
    let mut hit = None;
    for i in 1..=RANGE {
        let at = [pos[0] + n[0] * i, pos[1] + n[1] * i, pos[2] + n[2] * i];
        let Some(block) = level.block(&*host, at) else { break };
        if !keys.air.contains(&block) {
            hit = Some((at, block, i));
            break;
        }
    }
    let to = hit.map_or_else(|| along(0.501 + f64::from(RANGE) - 0.002), |(_, _, i)| along(f64::from(i) - 0.5));
    // Entities in the beam, nearest first.
    let mut remaining = energy;
    let (min, max) = beam_box(facing, from, to, beam_width(energy));
    let mut entities: Vec<(f64, mod_api::EntityRef)> = level
        .entities_in(&*host, min, max)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| {
            let p = e.position(&*host)?;
            Some(((0..3).map(|i| (p[i] - from[i]).powi(2)).sum::<f64>(), e))
        })
        .collect();
    entities.sort_by(|a, b| a.0.total_cmp(&b.0));
    let full = (0..3).map(|i| (to[i] - from[i]).powi(2)).sum::<f64>().sqrt();
    let mut beam_end = full;
    for (d2, e) in entities {
        let here = d2.sqrt().min(full);
        // A tractor beam takes dropped items it touches (`handleHitItem`).
        if let (Some(c), Some(item)) = (catch.as_mut(), host.item_entity(e))
            && let Some(stack) = item.stack(&*host)
        {
            let left = c.take(&*host, stack.clone());
            if left == 0 {
                let _ = e.discard(host);
                continue;
            }
            let _ = item.set_stack(host, stack.with_count(left));
        }
        // Worn MekaSuit pieces with a laser dissipation unit soak up part of the beam and let part
        // through (`ILaserDissipation`).
        let living = host.living(e);
        // A raised shield facing the laser blocks the beam and wears for it (`damageShield`,
        // vanilla's `blocks_attacks`: everything within 90 degrees of where it looks).
        if let Some(l) = living
            && l.is_blocking(&*host) == Some(true)
            && let (Some(at), Some(rot)) = (e.position(&*host), e.rotation(&*host))
            && shield_faces(rot[0], at, from)
        {
            let blocked = remaining as f64 / ENERGY_PER_DAMAGE;
            if let Some(hand) = l.used_item_hand(&*host)
                && let Some(shield) = l.hand_item(&*host, hand)
            {
                let wear = shield_wear(blocked as f32);
                if wear > 0 {
                    let player = e.uuid(host).and_then(|u| host.player(u));
                    if let Ok(after) = shield.hurt_and_break(host, level, wear, player) {
                        let _ = l.set_hand_item(host, hand, after);
                    }
                }
            }
            if let Some(uuid) = e.uuid(host).filter(|u| host.player(*u).is_some()) {
                crate::advancements::fire(host, uuid, "mekanism:block_laser");
            }
            remaining = 0;
            beam_end = here;
            break;
        }
        let (dissipation, refraction) = living.map_or((0.0, 0.0), |l| crate::mekasuit::laser_shares(&*host, l));
        if dissipation > 0.0 {
            remaining = (remaining as f64 * (1.0 - dissipation.min(1.0))) as i64;
            if remaining == 0 {
                beam_end = here;
                break;
            }
        }
        let value = remaining as f64 / ENERGY_PER_DAMAGE;
        let mut damage = (remaining as f64 * (1.0 - refraction.min(1.0)) / ENERGY_PER_DAMAGE) as f32;
        if damage <= 0.0 {
            if refraction > 0.0 {
                continue;
            }
            beam_end = here;
            break;
        }
        if e.fire_immune(&*host) == Some(false) {
            let _ = e.set_remaining_fire_ticks(host, value as i32);
        }
        let health = living.and_then(|l| l.health(&*host));
        if e.hurt(host, "mekanism:laser", damage, None, None) == Some(true) {
            if let (Some(l), Some(before)) = (living, health) {
                let after = l.health(&*host).unwrap_or(0.0);
                damage = (before - after).clamp(0.0, damage);
                // A player hurt (or killed) by the laser: `mekanism:damage` (laser_death).
                if let Some(uuid) = e.uuid(host).filter(|u| host.player(*u).is_some()) {
                    let killed = after <= 0.0 || e.is_alive(&*host) == Some(false);
                    crate::advancements::fire_damage(host, uuid, "mekanism:laser", killed);
                }
            }
            remaining = (remaining - (ENERGY_PER_DAMAGE * f64::from(damage)) as i64).max(0);
            if remaining == 0 {
                beam_end = here;
                break;
            }
        }
    }
    // What the client draws (`LaserParticleData`): length and width, in thousandths.
    nbt.insert("beam".into(), Tag::IntArray(vec![(beam_end * 1000.0) as i32, (beam_width(energy) * 1000.0) as i32]));
    let Some((at, block, _)) = hit.filter(|_| remaining > 0) else {
        nbt.remove(&"digging".into());
        return;
    };
    let digging = match nbt.get(&"digging".into()) {
        Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    };
    let mut progress = match nbt.get(&"dig_progress".into()) {
        Some(Tag::Long(v)) if digging == Some(at) => *v,
        _ => 0,
    };
    if block == keys.amplifier || block == keys.tractor {
        let cap = if block == keys.amplifier { AMPLIFIER_STORAGE } else { TRACTOR_STORAGE };
        let Some(be) = host.block_entity(level, at) else { return };
        let data = be.data(&*host).unwrap_or_default();
        let now = crate::power::energy_of(&data);
        let went = remaining.min(cap - now).max(0);
        if went > 0 {
            let mut patch = Compound::new();
            crate::power::set_energy(&mut patch, now + went);
            let _ = be.merge_data(host, patch);
        }
    } else if crate::fusion::receive_laser(host, level, at, remaining as u64).is_none() {
        // Any other block is dug (`aestheticWorldDamage`, on by default).
        let hardness = level.block_state(&*host, at).and_then(|state| mod_api::HostBlockStates::block_states(&*host).destroy_speed(state)).unwrap_or(-1.0);
        if hardness >= 0.0 {
            progress += remaining;
            if progress as f64 >= f64::from(hardness) * ENERGY_PER_HARDNESS {
                let tool = mod_api::ItemStack::of(keys.disassembler);
                match catch.as_mut() {
                    // `handleBreakBlock`: the drops go into the slots, the rest out in front.
                    Some(c) => {
                        // The drops come back; the experience spawns as orbs, which a contained
                        // beam takes back at once.
                        let dim = host.dimension().to_owned();
                        let lo = [f64::from(at[0]) - 0.5, f64::from(at[1]) - 0.5, f64::from(at[2]) - 0.5];
                        let hi = [f64::from(at[0]) + 1.5, f64::from(at[1]) + 1.5, f64::from(at[2]) + 1.5];
                        let before: Vec<u32> = if c.contain { host.experience_orbs(&dim, lo, hi).iter().map(|o| o.id).collect() } else { Vec::new() };
                        let drops = level.destroy_block(host, at, true, Some(&tool), true).ok().flatten().unwrap_or_default();
                        if c.contain {
                            for orb in host.experience_orbs(&dim, lo, hi) {
                                if !before.contains(&orb.id) {
                                    c.experience = contained(c.experience, i64::from(orb.value) * i64::from(orb.count));
                                    host.set_experience_orb(&dim, orb.id, Some(0), None, Some(6000));
                                }
                            }
                        }
                        for d in drops {
                            let left = c.take(&*host, d.clone());
                            if left > 0 {
                                let _ = level.pop_resource(host, c.drop_at, d.with_count(left));
                            }
                        }
                    }
                    None => {
                        let _ = level.destroy_block(host, at, true, Some(&tool), false);
                    }
                }
                progress = 0;
            }
        }
    }
    nbt.insert("digging".into(), Tag::IntArray(vec![at[0], at[1], at[2]]));
    nbt.insert("dig_progress".into(), Tag::Long(progress));
}

struct Laser;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Laser {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Laser {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    /// A removed tractor beam's stored experience drops as orbs (`preRemoveSideEffects`), on the
    /// next server tick.
    fn pre_remove_side_effects(&self, _: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::PreRemoveSideEffectsEvent<'_>) {
        let xp = experience_of(&event.entity.nbt);
        if xp > 0 {
            DROP_XP.lock().unwrap().push(([event.pos.x, event.pos.y, event.pos.z], xp));
        }
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = matches!(event.block, "mekanism:laser" | "mekanism:laser_amplifier" | "mekanism:laser_tractor_beam");
    }

    /// A laser fires 20 a tick when it has it; an amplifier fires all it holds when its
    /// redstone control lets it (`TileEntityBasicLaser.onUpdateServer`).
    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        let Some(level) = host.level(host.dimension()) else { return };
        let Some(keys) = KEYS.get() else { return };
        let pos = event.pos;
        let Some(facing) = level.block_property(&*host, pos, "facing").and_then(|f| crate::transfer::direction(&f)) else { return };
        let stored = crate::power::energy_of(&event.entity.nbt);
        let block = level.block(&*host, pos);
        let amplifier = block == Some(keys.amplifier);
        let tractor = block == Some(keys.tractor);
        let firing = if tractor {
            stored.clamp(0, TRACTOR_STORAGE)
        } else if amplifier {
            let control = text(&event.entity.nbt, "redstone_control").unwrap_or_else(|| CONTROLS[0].into());
            let powered = level.has_neighbor_signal(&*host, pos);
            let was = matches!(event.entity.nbt.get(&"powered".into()), Some(Tag::Byte(1)));
            if was != powered {
                event.entity.nbt.insert("powered".into(), Tag::Byte(i8::from(powered)));
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
            if can_fire(&control, powered, was) { stored.clamp(0, AMPLIFIER_STORAGE) } else { 0 }
        } else if stored >= LASER_USAGE {
            LASER_USAGE
        } else {
            0
        };
        if firing > 0 {
            crate::power::set_energy(&mut event.entity.nbt, stored - firing);
            *event.reply = mod_api::BlockEntityTickReply::Changed;
            if tractor {
                let n = facing.normal();
                let mut fields = (*event.entity).clone();
                let mut data = std::mem::take(&mut fields.nbt);
                let contain = has_upgrade(&*host, &fields.items);
                let experience = experience_of(&data);
                let mut catch = Catch { items: &mut fields.items, drop_at: [pos[0] + 2 * n[0], pos[1] + 2 * n[1], pos[2] + 2 * n[2]], contain, experience };
                fire(host, level, pos, facing, firing, &mut data, Some(&mut catch));
                let kept = catch.experience;
                if kept != experience {
                    data.insert("experience".into(), Tag::Int(kept as i32));
                }
                fields.nbt = data;
                *event.entity = fields;
            } else {
                fire(host, level, pos, facing, firing, &mut event.entity.nbt, None);
            }
        } else {
            // Digging starts over once the laser stops, and the beam goes out.
            let dug = event.entity.nbt.remove(&"digging".into()).is_some();
            let lit = event.entity.nbt.remove(&"beam".into()).is_some();
            if dug || lit {
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
        if tractor {
            let e = crate::mb_screen::split64(crate::power::energy_of(&event.entity.nbt).max(0) as u64);
            let [x0, x1] = crate::machine::split_data(experience_of(&event.entity.nbt));
            let shown = [e[0], e[1], e[2], e[3], i32::from(has_upgrade(&*host, &event.entity.items)), x0, x1];
            if event.entity.data.len() < TRACTOR_DATA || event.entity.data[..TRACTOR_DATA] != shown {
                let mut fields = (*event.entity).clone();
                fields.data.resize(fields.data.len().max(TRACTOR_DATA), 0);
                fields.data[..TRACTOR_DATA].copy_from_slice(&shown);
                *event.entity = fields;
                *event.reply = mod_api::BlockEntityTickReply::Changed;
            }
        }
    }

    /// The client sees the beam (`LaserParticleData`).
    fn block_entity_update_tag(&self, event: &mut mod_api::BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        let mut tag = Compound::new();
        if let Some(beam) = event.entity.nbt.get(&"beam".into()) {
            tag.insert("beam".into(), beam.clone());
        }
        Some(tag)
    }

    /// The beam: a full-bright red box out of the front, as long as it reaches and as wide as
    /// its energy (`LaserParticle`, drawn here by the block entity, not as a particle).
    fn block_entity_submit(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockEntitySubmitEvent<'_>) {
        let Some(Tag::IntArray(b)) = event.entity.nbt.get(&"beam".into()) else { return };
        let [length, width] = [b.first(), b.get(1)].map(|v| v.copied().unwrap_or(0) as f32 / 1000.0);
        if length <= 0.0 {
            return;
        }
        let states = mod_api::HostBlockStates::block_states(host);
        let Some(facing) = event.state.property(&states, "facing").ok().flatten().and_then(crate::transfer::direction) else { return };
        let (from, to) = beam_texels(facing.normal(), length, width);
        let draw = &mut *event.draw;
        draw.unlit(true);
        draw.cube(from, to, [Some(mod_api::CubeFace::new(BEAM_SPRITE)); 6], BEAM_TINT);
        draw.unlit(false);
    }

    /// The experience button: the stored experience goes to the player (`popExperience`).
    fn menu_button(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        if event.context.id != 0 {
            return;
        }
        let stored = experience_of(&event.entity.nbt);
        let Some(player) = host.player(event.context.player) else { return };
        if stored <= 0 || !player.give_experience_points(host, stored as u32) {
            return;
        }
        let mut fields = (*event.entity).clone();
        fields.nbt.insert("experience".into(), Tag::Int(0));
        *event.entity = fields;
    }

    fn screen_click(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        (event.data.get(4) == Some(&1) && crate::mb_screen::inside(event.at, XP_BUTTON)).then_some(0)
    }

    fn screen(&self, _: &dyn Host, event: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        (event.block == "mekanism:laser_tractor_beam").then(|| mod_api::Screen {
            width: TRACTOR_SCREEN[0],
            height: TRACTOR_SCREEN[1],
            slots: crate::machine::screen_slots(tractor_slots()),
            inventory_x: 8.0,
            inventory_y: 84.0,
            own_background: true,
            ..Default::default()
        })
    }

    fn screen_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        if crate::mb_screen::inside(event.at, [165.0, 16.0, 6.0, 52.0]) && event.data.len() >= 4 {
            let e = crate::mb_screen::join64(&event.data[..4]);
            event.lines.push(format!("{} / {}", crate::mb_screen::joules(e), crate::mb_screen::joules(TRACTOR_STORAGE as u64)));
        }
        if event.data.get(4) == Some(&1) && crate::mb_screen::inside(event.at, XP_BUTTON) {
            let xp = event.data.get(5..7).map_or(0, |d| crate::machine::join_data(d[0], d[1]));
            event.lines.push(format!("{xp} XP"));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let [ox, oy] = event.origin;
        crate::gui::background(&mut *event.draw, event.origin, TRACTOR_SCREEN, &tractor_slots(), |_| crate::gui::SlotKind::Normal, [8.0, 84.0]);
        let draw = &mut *event.draw;
        if event.data.len() >= 4 {
            let e = crate::mb_screen::join64(&event.data[..4]);
            crate::gui::power_bar(draw, [ox + 165.0, oy + 16.0, 6.0, 52.0], (e as f64 / TRACTOR_STORAGE as f64) as f32);
        }
        let title = crate::mb_screen::tr(host, "block.mekanism.laser_tractor_beam", &[]);
        draw.text_scaled(&title, [ox + 8.0, oy + 5.0], 0xFF_40_40_40, false, 0.9);
        if event.data.get(4) == Some(&1) {
            let [x, y, w, h] = XP_BUTTON;
            draw.fill([ox + x, oy + y, w, h], 0xFF_3A_8F_2E);
            draw.text_scaled("XP", [ox + x + 6.0, oy + y + 2.0], 0xFF_FF_FF_FF, false, 0.8);
        }
    }
}

/// Experience of removed tractor beams to drop: where, and how much.
static DROP_XP: std::sync::Mutex<Vec<([i32; 3], i64)>> = std::sync::Mutex::new(Vec::new());

/// Drops `xp` at `pos` as orbs on the next server tick (a removed block's stored experience).
pub fn drop_experience_later(pos: [i32; 3], xp: i64) {
    if xp > 0 {
        DROP_XP.lock().unwrap().push((pos, xp));
    }
}

/// Drops the experience of tractor beams (and digital miners) removed since the last tick (`ExperienceOrb.award`),
/// in the overworld: the removal names no dimension.
pub fn tick(host: &mut dyn ServerHost) {
    let pending = std::mem::take(&mut *DROP_XP.lock().unwrap());
    for (pos, xp) in pending {
        let mut left = xp;
        while left > 0 {
            let orb = left.min(32_767);
            left -= orb;
            let _ = host.commands().run_command(&format!("summon minecraft:experience_orb {}.5 {}.5 {}.5 {{Value:{orb}s}}", pos[0], pos[1], pos[2]));
        }
    }
}

/// The tractor beam's screen: its slots and energy (`GuiLaserTractorBeam`).
const TRACTOR_SCREEN: [f32; 2] = [176.0, 166.0];

fn tractor_slots() -> Vec<Option<[f32; 2]>> {
    let mut slots: Vec<Option<[f32; 2]>> = (0..TRACTOR_SLOTS).map(|i| Some([8.0 + (i % 9) as f32 * 18.0, 16.0 + (i / 9) as f32 * 18.0])).collect();
    // The upgrade slot, outside the panel's right edge where Mekanism's upgrade tab is.
    slots.push(Some([180.0, 4.0]));
    slots
}

/// Whether an experience containment upgrade is in the tractor beam's upgrade slot.
fn has_upgrade(host: &dyn Host, items: &[Option<mod_api::ItemStack>]) -> bool {
    items.get(UPGRADE_SLOT).and_then(Option::as_ref).and_then(|s| crate::machines::upgrade_type(host, s)).is_some_and(|k| k == XP_UPGRADE)
}

/// Only the experience containment upgrade goes in the upgrade slot, nothing else in the catch.
struct TractorSlots;

#[mod_api::horizon_part]
impl mod_api::MenuPart for TractorSlots {
    fn menu_slot_rules(&self, host: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main && event.slot == UPGRADE_SLOT {
            event.may_place &= crate::machines::upgrade_type(host, event.stack).is_some_and(|k| k == XP_UPGRADE);
        }
    }
}

/// A sneaking configurator click in a configurating mode on an amplifier steps its redstone
/// control and says it.
pub fn configure(host: &mut dyn ServerHost, pos: [i32; 3], player: u128) -> Option<InteractionResult> {
    let keys = KEYS.get()?;
    let player = host.player(player)?;
    let level = player.level(&*host)?;
    if player.entity().is_shift_key_down(&*host) != Some(true) || level.block(&*host, pos) != Some(keys.amplifier) {
        return None;
    }
    let be = host.block_entity(level, pos)?;
    let data = be.data(&*host).unwrap_or_default();
    let now = text(&data, "redstone_control").unwrap_or_else(|| CONTROLS[0].into());
    let next = CONTROLS[(CONTROLS.iter().position(|c| *c == now).unwrap_or(0) + 1) % CONTROLS.len()];
    let mut patch = Compound::new();
    patch.insert("redstone_control".into(), Tag::String(next.into()));
    be.merge_data(host, patch).ok()?;
    crate::configurator::actionbar(host, player, &format!("{{\"translate\":\"redstone_control.mekanism.{next}\",\"color\":\"gray\"}}"));
    Some(InteractionResult::Success)
}

pub fn register(r: &mut dyn Registrar) {
    let keys = Keys {
        laser: r.block_key("mekanism:laser"),
        amplifier: r.block_key("mekanism:laser_amplifier"),
        tractor: r.block_key("mekanism:laser_tractor_beam"),
        air: [r.block_key("minecraft:air"), r.block_key("minecraft:cave_air"), r.block_key("minecraft:void_air")],
        // Mekanism digs with a charged atomic disassembler, which is right for every block; the
        // port's disassembler is a plain item, so a netherite pickaxe stands in.
        disassembler: r.item_key("minecraft:netherite_pickaxe"),
    };
    // Lasers take energy from any side (Mekanism: the back only); amplifiers take only beams
    // and give to cables on every side.
    r.block_energy(
        &keys.laser,
        ModEnergyBuffer { capacity: LASER_STORAGE as i32, max_insert: LASER_STORAGE as i32, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() },
    );
    r.block_energy(
        &keys.amplifier,
        ModEnergyBuffer {
            capacity: AMPLIFIER_STORAGE as i32,
            max_insert: 0,
            max_extract: AMPLIFIER_STORAGE as i32,
            insert_faces: [false; 6],
            extract_faces: [true; 6],
            ..Default::default()
        },
    );
    r.block_energy(
        &keys.tractor,
        ModEnergyBuffer { capacity: TRACTOR_STORAGE as i32, max_insert: 0, max_extract: 0, insert_faces: [false; 6], extract_faces: [false; 6], ..Default::default() },
    );
    let all: Vec<usize> = (0..TRACTOR_SLOTS).collect();
    r.block_container(
        &keys.tractor,
        mod_api::ModContainer {
            slots: TRACTOR_SLOTS + 1,
            faces: std::array::from_fn(|_| all.clone()),
            inputs: vec![],
            outputs: all.clone(),
            menu: Some("mekanism:laser_tractor_beam".to_owned()),
            ..Default::default()
        },
    );
    crate::use_prediction::open_menu(r, keys.tractor);
    r.menu_part("mekanism:laser_tractor_beam", TractorSlots);
    let _ = KEYS.set(keys);
    for name in ["laser", "laser_amplifier", "laser_tractor_beam"] {
        let id = format!("mekanism:{name}");
        let kind = r.block_entity_type(name).blocks(&[id.as_str()]).build();
        r.block_entity_part(&kind, Laser).expect("mekanism laser type");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct S(&'static str, u32);
    impl crate::machine::Stack for S {
        fn count(&self) -> u32 {
            self.1
        }
        fn with_count(&self, count: u32) -> Self {
            S(self.0, count)
        }
        fn stacks_with(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    #[test]
    fn a_shield_facing_the_laser_blocks_it_and_wears() {
        // Looking south (yaw 0) at a laser to the south: blocked; to the north: not.
        assert!(shield_faces(0.0, [0.0, 64.0, 0.0], [0.0, 64.0, 5.0]));
        assert!(!shield_faces(0.0, [0.0, 64.0, 0.0], [0.0, 64.0, -5.0]));
        // Yaw 90 looks west (-x).
        assert!(shield_faces(90.0, [0.0, 64.0, 0.0], [-5.0, 64.0, 0.0]));
        assert_eq!(shield_wear(2.0), 0);
        assert_eq!(shield_wear(8.4), 9);
        // A beam 2 blocks north (-z), 0.5 wide.
        assert_eq!(beam_texels([0, 0, -1], 2.0, 0.5), ([4.0, 4.0, -32.0], [12.0, 12.0, 0.0]));
        assert_eq!(beam_texels([0, 1, 0], 1.0, 0.1).1[1], 32.0);
    }

    #[test]
    fn contained_experience_stops_at_the_int_limit() {
        assert_eq!(contained(5, 7), 12);
        assert_eq!(contained(5, -3), 5);
        assert_eq!(contained(i64::from(i32::MAX) - 1, 10), i64::from(i32::MAX));
    }

    #[test]
    fn a_tractor_beam_stacks_its_catch_first_and_says_what_is_left() {
        let mut items: Vec<Option<S>> = vec![None, Some(S("dirt", 60)), Some(S("stone", 64))];
        // Tops up the dirt stack, then the empty slot.
        assert_eq!(collect(&mut items, &S("dirt", 10), 64), 0);
        assert_eq!(items, vec![Some(S("dirt", 6)), Some(S("dirt", 64)), Some(S("stone", 64))]);
        // No room for more than fits.
        assert_eq!(collect(&mut items, &S("stone", 70), 64), 70);
        assert_eq!(collect(&mut items, &S("dirt", 70), 64), 12);
        assert_eq!(tractor_slots()[26], Some([152.0, 52.0]));
    }

    #[test]
    fn amplifiers_fire_as_their_redstone_control_says() {
        assert!(can_fire("disabled", false, false));
        assert!(can_fire("high", true, true) && !can_fire("high", false, false));
        assert!(can_fire("low", false, true) && !can_fire("low", true, false));
        assert!(can_fire("pulse", true, false) && !can_fire("pulse", true, true));
        assert_eq!(LASER_STORAGE, 80);
    }

    #[test]
    fn the_beam_widens_with_its_energy_and_spans_its_length() {
        assert!((beam_width(20) - 0.1).abs() < 1e-9);
        assert!((beam_width(5_000_000) - 0.6).abs() < 1e-9);
        let (min, max) = beam_box(Direction::South, [0.5, 0.5, 1.001], [0.5, 0.5, 5.0], 0.2);
        assert_eq!((min, max), ([0.4, 0.4, 1.001], [0.6, 0.6, 5.0]));
    }
}
