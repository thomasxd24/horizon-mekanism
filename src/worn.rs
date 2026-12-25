//! What other players and mobs wear and hold, on the client.
//!
//! Horizon's client reads the equipment of its own player only; it keeps the others' as far as it
//! draws them. So the server tells the clients, as a synced attachment, which of Mekanism's pieces
//! an entity wears or holds, and the whole armour of the baby skeletons, whose models are ours.
//! A stack goes over with what its looks and sounds need, not its joules, so a suit in use isn't
//! sent again every tick.

use mod_api::{
    AttachmentCodec, AttachmentError, AttachmentHolder, AttachmentQueries, AttachmentType, ClientHost, Compound, EntityRef, EquipmentSlot, Hand, Holder, Host, ItemStack,
    PlayerRef, ServerHost, Tag,
};
use std::collections::HashMap;
use std::sync::{Mutex, RwLock};

const SLOTS: [(EquipmentSlot, &str); 6] = [
    (EquipmentSlot::Head, "head"),
    (EquipmentSlot::Chest, "chest"),
    (EquipmentSlot::Legs, "legs"),
    (EquipmentSlot::Feet, "feet"),
    (EquipmentSlot::MainHand, "mainhand"),
    (EquipmentSlot::OffHand, "offhand"),
];

/// The hand in use, 0 the main hand and 1 the off hand.
const USED: &str = "used";

/// Mekanism's worn items that are drawn or heard.
const WORN_ITEMS: [&str; 10] = [
    "mekanism:mekasuit_helmet",
    "mekanism:mekasuit_bodyarmor",
    "mekanism:mekasuit_pants",
    "mekanism:mekasuit_boots",
    "mekanism:jetpack",
    "mekanism:jetpack_armored",
    "mekanism:scuba_mask",
    "mekanism:scuba_tank",
    "mekanism:free_runners",
    "mekanism:free_runners_armored",
];
const HELD_ITEMS: [&str; 2] = ["mekanism:meka_tool", crate::weapons::FLAMETHROWER];

/// The components a piece's looks and sounds need.
const KEPT: [&str; 7] = [
    crate::modules::CONTAINER,
    crate::gear::CHEMICALS,
    crate::gear::SCUBA_TANK_MODE,
    "minecraft:enchantments",
    "minecraft:enchantment_glint_override",
    "minecraft:dyed_color",
    "minecraft:equippable",
];

fn copy(c: &Compound) -> Result<Compound, AttachmentError> {
    Ok(c.clone())
}

static WORN: AttachmentType<Compound> =
    AttachmentType { namespace: "mekanism", name: "worn", default: Compound::new, codec: Some(AttachmentCodec { encode: copy, decode: copy }), copy_on_death: false, sync: true };

/// Server: what the clients were last told of an entity.
static TOLD: Mutex<Option<HashMap<u32, Compound>>> = Mutex::new(None);

/// Whether the clients are told of an item worn (`held`: in a hand) by an entity of `kind`.
fn told_of(item: &str, held: bool, kind: &str) -> bool {
    if held { HELD_ITEMS.contains(&item) } else { WORN_ITEMS.contains(&item) || crate::baby_models::draws_armour(kind) }
}

/// A stack's NBT with only what is drawn or heard: one item, and one unit of a chemical it holds.
fn slim(mut nbt: Compound) -> Compound {
    nbt.insert("count".into(), Tag::Int(1));
    let Some(Tag::Compound(all)) = nbt.remove(&"components".into()) else { return nbt };
    let mut kept = Compound::new();
    for key in KEPT {
        let Some(value) = all.get(&key.into()) else { continue };
        let value = if key == crate::gear::CHEMICALS {
            match crate::dropper::parse(value) {
                Some((chemical, amount)) if amount > 0 => crate::gear::chemical_list(&chemical, 1),
                _ => continue,
            }
        } else {
            value.clone()
        };
        kept.insert(key.into(), value);
    }
    if !kept.is_empty() {
        nbt.insert("components".into(), Tag::Compound(kept));
    }
    nbt
}

fn seen(host: &dyn Host, entity: EntityRef, kind: &str) -> Compound {
    let mut out = Compound::new();
    let Some(living) = host.living(entity) else { return out };
    for (slot, name) in SLOTS {
        let held = matches!(slot, EquipmentSlot::MainHand | EquipmentSlot::OffHand);
        let Some(stack) = living.equipment(host, slot).filter(|s| told_of(&s.item().id(host), held, kind)) else { continue };
        if let Some(nbt) = stack.to_nbt(host) {
            out.insert(name.into(), Tag::Compound(slim(nbt)));
        }
    }
    // Only a flamethrower in use looks and sounds otherwise.
    if (out.contains_key(&"mainhand".into()) || out.contains_key(&"offhand".into()))
        && let Some(hand) = living.used_item_hand(host)
    {
        out.insert(USED.into(), Tag::Byte(i8::from(hand == Hand::Off)));
    }
    out
}

fn tell(host: &mut dyn ServerHost, entity: EntityRef, holder: Holder, kind: &str) {
    let now = seen(&*host, entity, kind);
    let id = entity.id();
    if TOLD.lock().unwrap().get_or_insert_default().get(&id) == Some(&now) {
        return;
    }
    let done = if now.is_empty() { WORN.remove(host.attachments(), holder).is_ok() } else { WORN.set(host.attachments(), holder, now.clone()).is_ok() };
    if done {
        TOLD.lock().unwrap().get_or_insert_default().insert(id, now);
    }
}

/// `player_tick_post` on the server.
pub fn player_tick(host: &mut dyn ServerHost, player: PlayerRef) {
    let entity = player.entity();
    if let Some(uuid) = entity.uuid(host) {
        tell(host, entity, Holder::Player(uuid), "minecraft:player");
    }
}

/// `living_equipment_change`, for the mobs.
pub fn equipment_change(host: &mut dyn ServerHost, event: &mod_api::LivingEquipmentChangeEvent<'_>) {
    if event.kind == "minecraft:player" {
        return;
    }
    let known = TOLD.lock().unwrap().get_or_insert_default().contains_key(&event.entity);
    let held = matches!(event.slot, "mainhand" | "offhand");
    if (known || event.to.is_some_and(|s| told_of(&s.item().id(&*host), held, event.kind)))
        && let Some(entity) = host.entity(event.entity)
    {
        tell(host, entity, Holder::Entity(event.entity), event.kind);
    }
}

/// `entity_leave_level`.
pub fn left(entity: u32) {
    if let Some(told) = TOLD.lock().unwrap().as_mut() {
        told.remove(&entity);
    }
}

/// Client: what an entity wears and holds, as last told.
struct Known {
    told: Compound,
    stacks: [Option<ItemStack>; 6],
    used: Option<Hand>,
}

static KNOWN: RwLock<Option<HashMap<u32, Known>>> = RwLock::new(None);

fn known(host: &dyn Host, told: &Compound) -> Known {
    let stacks = SLOTS.map(|(_, name)| match told.get(&name.into()) {
        Some(Tag::Compound(nbt)) => ItemStack::from_nbt(host, nbt),
        _ => None,
    });
    let used = match told.get(&USED.into()) {
        Some(Tag::Byte(0)) => Some(Hand::Main),
        Some(Tag::Byte(_)) => Some(Hand::Off),
        _ => None,
    };
    Known { told: told.clone(), stacks, used }
}

pub fn client_tick(host: &dyn ClientHost) {
    let mut now = HashMap::new();
    let mut last = KNOWN.write().unwrap().take().unwrap_or_default();
    if let Ok(rows) = host.query(&WORN) {
        for row in rows.iter().filter_map(Result::ok) {
            let id = match row.holder {
                AttachmentHolder::Entity(e) => e.id(),
                AttachmentHolder::Player(p) => p.entity().id(),
                _ => continue,
            };
            let kept = last.remove(&id).filter(|k| k.told == *row.value);
            now.insert(id, kept.unwrap_or_else(|| known(host, row.value)));
        }
    }
    *KNOWN.write().unwrap() = Some(now);
}

/// The stack `entity` has in `slot`: this client's player's own, else what the server told.
pub fn equipment(host: &dyn ClientHost, entity: EntityRef, slot: EquipmentSlot) -> Option<ItemStack> {
    if let Some(living) = host.living(entity)
        && host.local_player().is_some_and(|p| p.entity() == entity)
    {
        return living.equipment(host, slot);
    }
    let at = SLOTS.iter().position(|(s, _)| *s == slot)?;
    KNOWN.read().unwrap().as_ref()?.get(&entity.id())?.stacks[at].clone()
}

/// The hand `entity` uses an item in (`getUsedItemHand` while `isUsingItem`).
pub fn used_hand(host: &dyn ClientHost, entity: EntityRef) -> Option<Hand> {
    if host.local_player().is_some_and(|p| p.entity() == entity) {
        return host.living(entity)?.used_item_hand(host);
    }
    KNOWN.read().unwrap().as_ref()?.get(&entity.id())?.used
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_told_stack_keeps_its_looks_and_not_its_amounts() {
        let stack = |amount: u64, energy: i64| {
            let mut components = Compound::new();
            components.insert(crate::gear::CHEMICALS.into(), crate::gear::chemical_list("mekanism:hydrogen", amount));
            components.insert("mekanism:energy".into(), Tag::Long(energy));
            components.insert("minecraft:enchantment_glint_override".into(), Tag::Byte(1));
            let mut c = Compound::new();
            c.insert("id".into(), Tag::String(crate::weapons::FLAMETHROWER.into()));
            c.insert("count".into(), Tag::Int(1));
            c.insert("components".into(), Tag::Compound(components));
            c
        };
        assert_eq!(slim(stack(24_000, 5)), slim(stack(3, 9)), "burning fuel sends nothing");
        assert_ne!(slim(stack(3, 9)), slim(stack(0, 9)), "an empty one does");
        let Some(Tag::Compound(kept)) = slim(stack(3, 9)).remove(&"components".into()) else { panic!("no components") };
        assert!(kept.contains_key(&"minecraft:enchantment_glint_override".into()) && !kept.contains_key(&"mekanism:energy".into()));
    }

    #[test]
    fn clients_are_told_of_mekanisms_pieces_and_a_babys_armour() {
        assert!(told_of("mekanism:mekasuit_helmet", false, "minecraft:zombie") && told_of("mekanism:meka_tool", true, "minecraft:player"));
        assert!(!told_of("minecraft:iron_helmet", false, "minecraft:zombie") && !told_of("mekanism:mekasuit_helmet", true, "minecraft:player"));
        assert!(told_of("minecraft:iron_helmet", false, "mekanismadditions:baby_stray") && !told_of("minecraft:bow", true, "mekanismadditions:baby_stray"));
    }
}
