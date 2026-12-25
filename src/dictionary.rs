//! The dictionary's screen (`GuiDictionary`, `DictionaryContainer`), opened by sneak-using the
//! item in the air: a target slot (`GuiDictionaryTarget`) that remembers the stack clicked into
//! it without taking it, the list of the target's tags of one kind (`GuiTextScrollList`), and
//! the dropdown of every kind of tag (`GuiDropdown`).
//!
//! The client works out the tags itself, as Mekanism's does. The API has no enchantment,
//! potion, mob effect or attribute tags, so the server reads those tag files as data packs load
//! and sends them with the screen.
//!
//! What another mod's container holds only the server can ask ([`Ask`], [`Held`]): its fluid and
//! chemical tags come a moment after the target. A mod potion's effects are read from the lines of
//! its tooltip, as the API has no other way to them.
//!
//! Adapted: only stacks can be a target, not a fluid or chemical dragged from a recipe viewer.

use crate::machine::Stack;
use crate::widgets::{self, inside, tr};
use mod_api::serde_json;
use mod_api::{
    ClientHost, EquipmentSlot, FileToIdConverter, Flow, Hand, Host, Identifier, ItemStack, MenuReplace, PayloadCodec, PayloadId, PlayerRef, Registrar, ReloadApply, ReloadResourceError,
    ServerHost, ServerReloadContext, ServerReloadListener, Tag, Text, ToClient, ToServer,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

pub const ID: &str = "mekanism:dictionary";
/// Horizon's menus have at least one slot; this one stays off the screen, empty.
pub const SLOTS: usize = 1;
const W: f32 = 176.0;
const H: f32 = 171.0;
const OFF: [f32; 2] = [-10_000.0, -10_000.0];
const INVENTORY: [f32; 2] = [8.0, 89.0];
const TARGET: [f32; 4] = [6.0, 6.0, 16.0, 16.0];
const LIST: [f32; 4] = [7.0, 29.0, 162.0, 42.0];
/// The scroll bar's track in the list (`barXShift`, `barYShift`, `maxBarHeight`).
const TRACK: [f32; 4] = [LIST[0] + LIST[2] - 6.0, LIST[1] + 2.0, 4.0, LIST[3] - 4.0];
/// How far the 4 × 4 bar moves.
const TRAVEL: f32 = TRACK[3] - 4.0;
/// `GuiTextScrollList`'s element height, and the rows that fit.
const ROW: f32 = 10.0;
const ROWS: usize = 4;
/// The closed dropdown.
const DROPDOWN: [f32; 4] = [113.0, 73.0, 56.0, 12.0];
/// `inventoryLabelY`.
const LABEL_Y: f32 = 75.0;

/// `DictionaryTagType`, in its order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    #[default]
    Item,
    Block,
    BlockEntityType,
    Fluid,
    EntityType,
    Attribute,
    Potion,
    MobEffect,
    Enchantment,
    Chemical,
}

impl Kind {
    const ALL: [Kind; 10] = [
        Kind::Item,
        Kind::Block,
        Kind::BlockEntityType,
        Kind::Fluid,
        Kind::EntityType,
        Kind::Attribute,
        Kind::Potion,
        Kind::MobEffect,
        Kind::Enchantment,
        Kind::Chemical,
    ];

    /// Its registry's name, which its tag folder and translation keys use.
    fn name(self) -> &'static str {
        match self {
            Kind::Item => "item",
            Kind::Block => "block",
            Kind::BlockEntityType => "block_entity_type",
            Kind::Fluid => "fluid",
            Kind::EntityType => "entity_type",
            Kind::Attribute => "attribute",
            Kind::Potion => "potion",
            Kind::MobEffect => "mob_effect",
            Kind::Enchantment => "enchantment",
            Kind::Chemical => "chemical",
        }
    }
}

/// The kinds the API has no tags of, read from the data packs.
const READ: [Kind; 4] = [Kind::Attribute, Kind::Potion, Kind::MobEffect, Kind::Enchantment];

/// Tags of one kind with the ids in each.
type Table = BTreeMap<String, BTreeSet<String>>;
/// The server's, by [`Kind::name`].
static LOADED: RwLock<BTreeMap<&'static str, Table>> = RwLock::new(BTreeMap::new());
/// What the server sent this client.
static SENT: RwLock<BTreeMap<String, Table>> = RwLock::new(BTreeMap::new());

struct Listener(&'static str);

impl ServerReloadListener for Listener {
    fn prepare(&self, context: &ServerReloadContext) -> Result<Box<dyn ReloadApply>, ReloadResourceError> {
        let read = |id: &str| serde_json::from_slice(context.read(&Identifier::parse(id).ok()?)?).ok();
        let table: Table = context
            .list()
            .map(|id| {
                let tag = id.to_string();
                let members = crate::effect_tags::members(&tag, &read);
                (tag, members)
            })
            .collect();
        let kind = self.0;
        Ok(<dyn ReloadApply>::new(move || {
            LOADED.write().unwrap().insert(kind, table);
        }))
    }
}

pub fn add_listeners(event: &mut mod_api::AddServerReloadListenersEvent<'_>) {
    for kind in READ {
        let name = kind.name();
        let (Ok(id), Ok(files)) = (Identifier::parse(&format!("mekanism:dictionary/{name}")), FileToIdConverter::json(&format!("tags/{name}"))) else { continue };
        let _ = event.listeners.add_listener(id, files, Arc::new(Listener(name)));
    }
}

/// [`LOADED`]'s tags with the ids every data pack puts in them: a listener is given only the
/// topmost pack's file of a tag.
fn merged(host: &dyn Host) -> BTreeMap<&'static str, Table> {
    let mut all = LOADED.read().unwrap().clone();
    for (kind, table) in &mut all {
        let registry = format!("minecraft:{kind}");
        let ids = host.registry_entries(&registry).unwrap_or_default();
        for entry in ids.iter().filter_map(|id| host.registry_entry(&registry, &id.to_string())) {
            for (tag, members) in table.iter_mut() {
                if host.registry_entry_in_tag(&entry, tag) == Some(true) {
                    members.insert(entry.id.to_string());
                }
            }
        }
    }
    all
}

/// The tags of the [`READ`] kinds, a `kind|tag|id,id` line each.
#[derive(PayloadCodec)]
pub struct Info {
    tags: Vec<String>,
}

fn pack(tables: &BTreeMap<&'static str, Table>) -> Vec<String> {
    let line = |kind: &str, tag: &str, ids: &BTreeSet<String>| format!("{kind}|{tag}|{}", ids.iter().map(String::as_str).collect::<Vec<_>>().join(","));
    tables.iter().flat_map(|(kind, table)| table.iter().map(move |(tag, ids)| line(kind, tag, ids))).collect()
}

fn unpack(lines: &[String]) -> BTreeMap<String, Table> {
    let mut out: BTreeMap<String, Table> = BTreeMap::new();
    for line in lines {
        let mut parts = line.splitn(3, '|');
        let (Some(kind), Some(tag), Some(ids)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let ids = ids.split(',').filter(|i| !i.is_empty()).map(str::to_owned).collect();
        out.entry(kind.to_owned()).or_default().insert(tag.to_owned(), ids);
    }
    out
}

/// The tags in `table` that any of `ids` is in.
fn tagged(table: Option<&Table>, ids: &BTreeSet<String>) -> Vec<String> {
    table.into_iter().flatten().filter(|(_, members)| !members.is_disjoint(ids)).map(|(tag, _)| tag.clone()).collect()
}

static INFO_TOKEN: OnceLock<ToClient<Info>> = OnceLock::new();

/// The client's target, for what the client can't read of it.
#[derive(PayloadCodec)]
pub struct Ask {
    /// Which target it is, to tell a late answer.
    target: i32,
    /// The stack as SNBT.
    item: String,
}

/// The fluids and chemicals in the target's tanks (`GuiDictionaryTarget.collectTags`), none
/// without a handler.
#[derive(PayloadCodec, Clone, Debug, PartialEq)]
pub struct Held {
    target: i32,
    fluids: Option<Vec<String>>,
    chemicals: Option<Vec<String>>,
}

/// The longest stack a client may send.
const MAX_ITEM: usize = 32_000;
static ASK_TOKEN: OnceLock<ToServer<Ask>> = OnceLock::new();
static HELD_TOKEN: OnceLock<ToClient<Held>> = OnceLock::new();
/// The server's answer, until the screen takes it.
static ANSWER: Mutex<Option<Held>> = Mutex::new(None);

/// Answers [`Ask`] with what the stack's own capabilities say.
fn asked(host: &mut dyn ServerHost, uuid: u128, ask: &Ask) -> Option<()> {
    if ask.item.len() > MAX_ITEM || !OPEN.lock().unwrap().contains_key(&uuid) {
        return None;
    }
    let stack = host.item_from_snbt(&ask.item)?;
    let fluids = crate::mb_screen::with_item(host, &stack, |h, _, cap| {
        let keys: Vec<_> = (0..cap.size(h)).filter_map(|i| cap.resource(h, i)?.fluid().key()).collect();
        keys.into_iter().map(|k| k.id(&*h)).collect()
    });
    let chemicals = crate::mb_screen::with_item_cap(host, &stack, &crate::item_chemicals::ITEM_CHEMICAL, |h, _, cap| (0..cap.tanks(h)).filter_map(|i| Some(cap.contents(h, i)?.id)).collect());
    if fluids.is_none() && chemicals.is_none() {
        return None;
    }
    let player = host.player(uuid)?;
    let held = Held { target: ask.target, fluids: fluids.map(|(f, _)| f), chemicals: chemicals.map(|(c, _)| c) };
    let _ = HELD_TOKEN.get()?.send(host, player, &held);
    Some(())
}
static MENU_KEY: OnceLock<mod_api::MenuKey> = OnceLock::new();
/// The players with the screen open: its window and the hand the item is in.
static OPEN: Mutex<BTreeMap<u128, (i32, Hand)>> = Mutex::new(BTreeMap::new());

/// `MekanismContainerTypes.DICTIONARY.tryOpenGui`.
pub fn open(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> Option<()> {
    let key = match MENU_KEY.get() {
        Some(k) => *k,
        None => {
            let k = host.menu_keys().into_iter().find(|k| k.id(&*host) == ID)?;
            *MENU_KEY.get_or_init(|| k)
        }
    };
    let title = Text::translate("item.mekanism.dictionary", vec![]);
    let window = player.open_mod_menu(host, key, title, Vec::new(), None, MenuReplace::CloseFirst).ok()??;
    OPEN.lock().unwrap().insert(player.uuid(), (window, hand));
    if let Some(token) = INFO_TOKEN.get() {
        let info = Info { tags: pack(&merged(&*host)) };
        let _ = token.send(host, player, &info);
    }
    Some(())
}

/// `MekanismItemContainer.stillValid`: the screen closes once the item left the hand.
pub fn tick(host: &mut dyn ServerHost) {
    let open: Vec<(u128, Hand)> = OPEN.lock().unwrap().iter().map(|(u, (_, hand))| (*u, *hand)).collect();
    for (uuid, hand) in open {
        let player = host.player(uuid);
        let held = player.and_then(|p| host.living(p.entity())).and_then(|l| l.hand_item(&*host, hand));
        if held.is_some_and(|s| s.item().id(&*host) == ID) {
            continue;
        }
        OPEN.lock().unwrap().remove(&uuid);
        if let Some(menu) = player.and_then(|p| p.container_menu(&*host)) {
            let _ = menu.close_container(host);
        }
    }
}

pub fn menu_closed(event: &mod_api::MenuClosedEvent) {
    let mut all = OPEN.lock().unwrap();
    if all.get(&event.uuid).is_some_and(|(window, _)| *window == event.window) {
        all.remove(&event.uuid);
    }
}

/// The stack's component `id`: its own, else its item's.
pub(crate) fn component(host: &dyn Host, stack: &ItemStack, id: &str) -> Option<Tag> {
    if let Some(patch) = stack.components().map(|c| c.as_nbt()) {
        if patch.contains_key(&format!("!{id}").as_str().into()) {
            return None;
        }
        if let Some(value) = patch.get(&id.into()) {
            return Some(value.clone());
        }
    }
    host.item_default_component(stack.item(), id)
}

/// An id with its namespace.
fn full(id: &str) -> String {
    if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") }
}

/// The `key` of a compound as an id.
fn id_in(tag: &Tag, key: &str) -> Option<String> {
    let Tag::Compound(c) = tag else { return None };
    match c.get(&key.into()) {
        Some(Tag::String(s)) => Some(full(&s.to_string_lossy())),
        _ => None,
    }
}

/// `Potion.getEffects` of vanilla's potions (the API lists none): most are named after theirs.
/// None for another mod's.
fn potion_effects(potion: &str) -> Option<Vec<String>> {
    let name = potion.strip_prefix("minecraft:")?;
    let name = name.strip_prefix("long_").or_else(|| name.strip_prefix("strong_")).unwrap_or(name);
    let effects: &[&str] = match name {
        "water" | "mundane" | "thick" | "awkward" => &[],
        "leaping" => &["jump_boost"],
        "swiftness" => &["speed"],
        "turtle_master" => &["slowness", "resistance"],
        "healing" => &["instant_health"],
        "harming" => &["instant_damage"],
        other => return Some(vec![full(other)]),
    };
    Some(effects.iter().map(|e| full(e)).collect())
}

/// `Potion.getEffects` of another mod's potion, from the tooltip of a bottle of it: the game
/// lists each effect there by name.
fn mod_potion_effects(host: &dyn ClientHost, potion: &str) -> Vec<String> {
    if Identifier::parse(potion).is_err() {
        return Vec::new();
    }
    let bottle = format!("{{id:\"minecraft:potion\",count:1,components:{{\"minecraft:potion_contents\":{{potion:\"{potion}\"}}}}}}");
    let Some(stack) = host.item_from_snbt(&bottle) else { return Vec::new() };
    let lines: Vec<String> = mod_api::ItemResource::of(&stack)
        .tooltip(host, false, false)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| match e {
            mod_api::TooltipElement::Text(text, _) => Some(text.plain()),
            _ => None,
        })
        .collect();
    let effects: Vec<(String, String)> = host
        .registry_entries("minecraft:mob_effect")
        .unwrap_or_default()
        .into_iter()
        .map(|id| {
            let id = id.to_string();
            let name = host.translate(&format!("effect.{}", id.replacen(':', ".", 1))).unwrap_or_else(|| id.clone());
            (id, name)
        })
        .collect();
    effects_in(&lines, &effects)
}

/// The effects a potion's tooltip `lines` name, of `effects` (id and name): "Name", "Name II" or
/// "Name (3:00)", between the potion's name and the blank line before "When Applied:".
fn effects_in(lines: &[String], effects: &[(String, String)]) -> Vec<String> {
    let names = |line: &str, name: &str| !name.is_empty() && line.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '));
    lines
        .iter()
        .skip(1)
        .take_while(|l| !l.is_empty())
        .filter_map(|line| effects.iter().filter(|(_, name)| names(line, name)).max_by_key(|(_, name)| name.len()))
        .map(|(id, _)| id.clone())
        .collect()
}

/// A `minecraft:potion_contents`' potion and effects (`PotionContents.getAllEffects`); `others`
/// gives those of another mod's potion.
fn potion_of(contents: &Tag, others: impl Fn(&str) -> Vec<String>) -> (Option<String>, BTreeSet<String>) {
    let potion = match contents {
        Tag::String(s) => Some(full(&s.to_string_lossy())),
        other => id_in(other, "potion"),
    };
    let mut effects: BTreeSet<String> = potion.as_deref().map(|p| potion_effects(p).unwrap_or_else(|| others(p))).unwrap_or_default().into_iter().collect();
    if let Tag::Compound(c) = contents
        && let Some(Tag::List(custom)) = c.get(&"custom_effects".into())
    {
        effects.extend(custom.iter().filter_map(|e| id_in(e, "id")));
    }
    (potion, effects)
}

/// The fluid an item holds, `Some(None)` for an empty container and `None` for no container.
fn fluid_in(host: &dyn Host, stack: &ItemStack) -> Option<Option<String>> {
    if let Some(key) = host.bucket_fluid(stack.item()) {
        return Some(Some(key.id(host)));
    }
    let id = stack.item().id(host);
    if id == "mekanism:gauge_dropper" {
        return Some(crate::dropper::fluid_held(stack).map(|(f, _)| f));
    }
    if crate::fluid_tank_item::tank_info(stack.item()).is_some() {
        let Some(Tag::Compound(saved)) = component(host, stack, crate::keep::COMPONENT) else { return Some(None) };
        return Some(crate::fluid_tank_item::saved_fluid(&saved).map(|(f, _)| f));
    }
    if holds_paste(&id, || crate::modules::Container::of(stack).get(INJECTION_UNIT).is_some()) {
        return Some((crate::liquifier::paste_in(stack) > 0).then(|| crate::liquifier::PASTE.to_owned()));
    }
    (id == "minecraft:bucket").then_some(None)
}

const INJECTION_UNIT: &str = "mekanism:nutritional_injection_unit";

/// Whether the item has a nutritional paste tank: the canteen, and a MekaSuit helmet with the
/// injection unit in (`injection`).
fn holds_paste(id: &str, injection: impl Fn() -> bool) -> bool {
    id == crate::liquifier::CANTEEN || (id == "mekanism:mekasuit_helmet" && injection())
}

/// `GuiDictionaryTarget.setTargetSlot`: the target's tags by kind, one entry for each kind the
/// target has (empty when nothing of it is tagged).
fn tags_of(host: &dyn ClientHost, stack: &ItemStack) -> BTreeMap<Kind, Vec<String>> {
    let sent = SENT.read().unwrap();
    let read = |kind: Kind, ids: &BTreeSet<String>| tagged(sent.get(kind.name()), ids);
    let mut out = BTreeMap::new();
    let item = stack.item();
    out.insert(Kind::Item, crate::readers::item_tags(host, item));
    if let Some(block) = host.item_block(item) {
        out.insert(Kind::Block, crate::readers::tags_of_block(host, block));
        let kind = host.block_state_default(block).and_then(|s| mod_api::HostBlockStates::block_states(host).block_entity_type(s));
        if let Some(kind) = kind {
            out.insert(Kind::BlockEntityType, crate::readers::tags_of_block_entity_type(host, &kind));
        }
    }
    if let Some(kind) = component(host, stack, "minecraft:entity_data").and_then(|d| id_in(&d, "id")) {
        out.insert(Kind::EntityType, crate::readers::entity_type_tags(host, &kind));
    }
    let enchantments: BTreeSet<String> = stack.enchantments().iter().map(|(id, _)| full(id)).collect();
    if !enchantments.is_empty() {
        out.insert(Kind::Enchantment, read(Kind::Enchantment, &enchantments));
    }
    if let Some(contents) = component(host, stack, "minecraft:potion_contents") {
        let (potion, effects) = potion_of(&contents, |p| mod_potion_effects(host, p));
        if let Some(potion) = potion {
            out.insert(Kind::Potion, read(Kind::Potion, &BTreeSet::from([potion])));
        }
        out.insert(Kind::MobEffect, read(Kind::MobEffect, &effects));
    }
    let mut attributes = BTreeSet::new();
    for slot in EquipmentSlot::ALL.iter().copied() {
        let modifiers = host.item_stack_attribute_modifiers(stack, slot).unwrap_or_default();
        attributes.extend(modifiers.iter().map(|m| m.attribute.to_string()));
    }
    if !attributes.is_empty() {
        out.insert(Kind::Attribute, read(Kind::Attribute, &attributes));
    }
    if let Some(fluid) = fluid_in(host, stack) {
        out.insert(Kind::Fluid, fluid.map(|f| crate::readers::tags_of_fluid(host, &f)).unwrap_or_default());
    }
    let chemical = crate::chem_items::contents(stack).map(|(id, _)| id);
    if chemical.is_some() || crate::chem_items::holds(stack).is_some() {
        out.insert(Kind::Chemical, chemical_tags(chemical.as_slice()));
    }
    out
}

/// The tags any of the chemicals `ids` is in.
fn chemical_tags(ids: &[String]) -> Vec<String> {
    crate::chemical::tags().iter().filter(|(_, members)| ids.iter().any(|c| members.contains(c))).map(|(tag, _)| tag.clone()).collect()
}

/// Asks the server for the kinds only it can read, when `tags` lacks one of them.
fn ask(host: &dyn ClientHost, stack: &ItemStack, tags: &BTreeMap<Kind, Vec<String>>, target: i32) {
    if tags.contains_key(&Kind::Fluid) && tags.contains_key(&Kind::Chemical) {
        return;
    }
    if let Some(item) = host.item_to_snbt(stack).filter(|i| i.len() <= MAX_ITEM) {
        *ASKING.lock().unwrap() = Some(Ask { target, item });
    }
}

/// The question to send at the next client tick: a click has no host to send with.
static ASKING: Mutex<Option<Ask>> = Mutex::new(None);

pub fn client_tick(host: &mut dyn ClientHost) {
    let asking = ASKING.lock().unwrap().take();
    if let (Some(ask), Some(token)) = (asking, ASK_TOKEN.get()) {
        let _ = token.send(host, &ask);
    }
}

/// Adds what the server answered to the target it was asked for.
fn take_answer(host: &dyn ClientHost) {
    let Some(held) = ANSWER.lock().unwrap().take() else { return };
    let mut fluids: Vec<String> = Vec::new();
    for tag in held.fluids.iter().flatten().flat_map(|f| crate::readers::tags_of_fluid(host, f)) {
        if !fluids.contains(&tag) {
            fluids.push(tag);
        }
    }
    let found = [(Kind::Fluid, held.fluids.is_some().then_some(fluids)), (Kind::Chemical, held.chemicals.as_deref().map(chemical_tags))];
    STATE.with_borrow_mut(|s| s.add_tags(held.target, found.into_iter().filter_map(|(k, t)| Some((k, t?)))));
}

/// What the open screen shows.
#[derive(Default)]
struct State {
    target: Option<ItemStack>,
    /// Counts the targets, so that an answer for an earlier one is told.
    count: i32,
    /// The kind shown before the target, which lacked it: an answer may still bring it.
    wanted: Option<Kind>,
    tags: BTreeMap<Kind, Vec<String>>,
    kind: Kind,
    selected: Option<usize>,
    /// 0 (top) to 1.
    scroll: f32,
    /// How far down the scroll bar the mouse holds it.
    hold: Option<i32>,
    /// Whether the dropdown is open.
    open: bool,
}

impl State {
    fn lines(&self) -> &[String] {
        self.tags.get(&self.kind).map_or(&[], Vec::as_slice)
    }

    /// The first row shown (`getCurrentSelection`).
    fn first(&self) -> usize {
        match self.lines().len().saturating_sub(ROWS) {
            0 => 0,
            over => ((over as f32 + 0.5) * self.scroll) as usize,
        }
    }

    /// `GuiTextScrollList.setText`, after the target or the kind changed.
    fn set_text(&mut self) {
        let count = self.lines().len();
        self.selected = self.selected.filter(|s| *s < count);
        if count <= ROWS {
            self.scroll = 0.0;
        }
    }

    /// The target's callback in `GuiDictionary.addGuiElements`: a kind the target doesn't have
    /// gives way to its first.
    fn set_target(&mut self, target: Option<ItemStack>, tags: BTreeMap<Kind, Vec<String>>) {
        self.target = target;
        self.count = self.count.wrapping_add(1);
        self.wanted = None;
        if !tags.contains_key(&self.kind)
            && let Some(first) = tags.keys().next()
        {
            self.wanted = Some(self.kind);
            self.kind = *first;
        }
        self.tags = tags;
        self.set_text();
    }

    /// The tags the server found for target number `count`; the kind shown before it comes back
    /// when it is among them.
    fn add_tags(&mut self, count: i32, found: impl Iterator<Item = (Kind, Vec<String>)>) {
        if count != self.count {
            return;
        }
        for (kind, tags) in found {
            self.tags.entry(kind).or_insert(tags);
        }
        if let Some(kind) = self.wanted.filter(|k| self.tags.contains_key(k)) {
            self.kind = kind;
            self.wanted = None;
        }
        self.set_text();
    }

    /// `GuiScrollList.onClick` at `at`, inside the list.
    fn press_list(&mut self, at: [f32; 2]) {
        let bar = TRACK[1] + (TRAVEL * self.scroll).floor();
        let count = self.lines().len();
        if inside(at, [TRACK[0], bar, 5.0, 5.0]) {
            if count > ROWS {
                self.hold = Some((at[1] - bar) as i32);
            }
        } else if inside(at, [LIST[0] + 1.0, LIST[1] + 1.0, LIST[2] - 8.0, LIST[3] - 2.0]) {
            let row = self.first() + ((at[1] - LIST[1] - 1.0) / ROW) as usize;
            self.selected = (row < count).then_some(row);
        }
    }

    /// `adjustScroll`: one row a wheel step; false when everything fits.
    fn wheel(&mut self, delta: f64) -> bool {
        let over = self.lines().len().saturating_sub(ROWS);
        if over == 0 || delta == 0.0 {
            return false;
        }
        self.scroll = (self.scroll - delta.signum() as f32 / over as f32).clamp(0.0, 1.0);
        true
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The open dropdown's options.
fn options() -> [f32; 4] {
    [DROPDOWN[0], DROPDOWN[1] + 11.0, DROPDOWN[2], Kind::ALL.len() as f32 * ROW + 2.0]
}

/// The option of the open dropdown under `at` (`GuiDropdown.update`).
fn option_at(at: [f32; 2]) -> Option<usize> {
    inside(at, options()).then(|| (((at[1] - DROPDOWN[1] - 11.0) / ROW) as usize).min(Kind::ALL.len() - 1))
}

/// `setTargetSlot`, with its click sound.
fn set_target(host: &dyn ClientHost, stack: Option<ItemStack>) {
    let stack = stack.map(|s| s.with_count(1));
    let tags = stack.as_ref().map(|s| tags_of(host, s)).unwrap_or_default();
    let count = STATE.with_borrow_mut(|s| {
        s.set_target(stack.clone(), tags.clone());
        s.count
    });
    if let Some(stack) = &stack {
        ask(host, stack, &tags, count);
    }
    let _ = host.play_local_sound(&mod_api::SoundPlay::ui("minecraft:ui.button.click").with_volume(0.25), 0);
}

/// The mouse relative to the screen when `screen` is the dictionary's.
fn mouse_in(screen: &mod_api::ScreenView<'_>) -> Option<[f32; 2]> {
    let at = [screen.mouse[0] - screen.rect[0], screen.mouse[1] - screen.rect[1]];
    (screen.menu == Some(ID)).then_some(at)
}

/// A left press: a shift-click on a slot fills an empty target; else the dropdown, the target
/// and the list take their own.
pub fn clicked(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    let Some(at) = mouse_in(event.screen) else { return Flow::Continue };
    if event.button != 0 {
        return Flow::Continue;
    }
    let shift = event.modifiers & 1 != 0;
    let (filled, open) = STATE.with_borrow(|s| (s.target.is_some(), s.open));
    if shift
        && !filled
        && let Some(stack) = host.screen_hovered_stack()
    {
        set_target(host, Some(stack));
        return Flow::Cancel;
    }
    let picked = if open { option_at(at) } else { None };
    if picked.is_some() || inside(at, DROPDOWN) {
        // `GuiDropdown.playDownSound`.
        let _ = host.play_local_sound(&mod_api::SoundPlay::ui("mekanism:gui.digital_beep_on"), 0);
        STATE.with_borrow_mut(|s| {
            s.open = !open;
            if let Some(i) = picked {
                s.kind = Kind::ALL[i];
                s.wanted = None;
                s.set_text();
            }
        });
        return Flow::Cancel;
    }
    // A press elsewhere takes the focus, which closes the dropdown.
    STATE.with_borrow_mut(|s| s.open = false);
    if inside(at, TARGET) {
        if shift {
            if filled {
                set_target(host, None);
            }
        } else if let Some(stack) = host.screen_menu().and_then(|m| m.carried(host)).flatten() {
            set_target(host, Some(stack));
        }
        return Flow::Cancel;
    }
    if inside(at, LIST) {
        STATE.with_borrow_mut(|s| s.press_list(at));
        return Flow::Cancel;
    }
    Flow::Continue
}

/// Dragging the scroll bar.
pub fn dragged(event: &mut mod_api::ScreenMouseDraggedPreEvent<'_>) -> Flow {
    let Some(at) = mouse_in(event.screen) else { return Flow::Continue };
    STATE.with_borrow_mut(|s| {
        let Some(hold) = s.hold else { return Flow::Continue };
        s.scroll = ((at[1] - TRACK[1] - hold as f32) / TRAVEL).clamp(0.0, 1.0);
        Flow::Cancel
    })
}

pub fn released() {
    STATE.with_borrow_mut(|s| s.hold = None);
}

/// The wheel over the list.
pub fn scrolled(event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
    let Some(at) = mouse_in(event.screen) else { return Flow::Continue };
    if inside(at, LIST) && STATE.with_borrow_mut(|s| s.wheel(event.scroll[1])) { Flow::Cancel } else { Flow::Continue }
}

/// The screen closed: the next one opens empty.
pub fn closed() {
    // The count goes on, so an answer still on its way stays a past target's.
    STATE.with_borrow_mut(|s| *s = State { count: s.count, ..State::default() });
}

/// `GuiDropdown.drawOptionName`, `y` down the screen.
fn option_name(host: &dyn ClientHost, draw: &mut dyn mod_api::DrawContext, origin: [f32; 2], kind: Kind, y: f32) {
    let name = tr(host, &format!("dictionary.mekanism.{}", kind.name()));
    widgets::scroll_text(draw, widgets::visible_ms(), &name, [origin[0] + DROPDOWN[0] + 3.0, origin[1] + y + 1.5, DROPDOWN[2] - 6.0], widgets::Align::Left, 0.8, widgets::SCREEN_TEXT);
}

/// What lies over the items and tooltips: the slot's hover, the open dropdown, and the tooltips
/// of the target and of the option under the mouse.
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
    let Some(at) = mouse_in(event.screen) else { return };
    take_answer(host);
    let mouse = event.screen.mouse;
    let origin = [event.screen.rect[0], event.screen.rect[1]];
    let [ox, oy] = origin;
    let draw = &mut *event.draw;
    let (target, kind, open) = STATE.with_borrow(|s| (s.target.clone(), s.kind, s.open));
    if inside(at, TARGET) {
        draw.fill([ox + TARGET[0], oy + TARGET[1], TARGET[2], TARGET[3]], 0x80_FF_FF_FF);
        if let Some(stack) = target {
            let lines: Vec<Text> = mod_api::ItemResource::of(&stack)
                .tooltip(host, false, false)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|e| match e {
                    mod_api::TooltipElement::Text(text, _) => Some(text),
                    _ => None,
                })
                .collect();
            let _ = draw.gui_tooltip(&lines, mouse);
        }
    }
    if !open {
        return;
    }
    let [x, y, w, h] = DROPDOWN;
    crate::mb_screen::inner_screen(draw, [ox + x, oy + y, w, h + Kind::ALL.len() as f32 * ROW + 1.0], &[], 1.0);
    option_name(host, draw, origin, kind, y + 2.0);
    for (i, option) in Kind::ALL.into_iter().enumerate() {
        option_name(host, draw, origin, option, y + h + 1.0 + ROW * i as f32);
    }
    if let Some(i) = option_at(at) {
        widgets::outline(draw, [ox + x + 1.0, oy + y + h + ROW * i as f32, w - 2.0, ROW], widgets::SCREEN_TEXT);
        let tip = tr(host, &format!("dictionary.mekanism.{}.desc", Kind::ALL[i].name()));
        let _ = draw.gui_tooltip(&[Text::literal(tip)], mouse);
    }
}

struct Screen;

#[mod_api::horizon_part]
impl mod_api::MenuPart for Screen {
    /// The hidden slot takes nothing (a shift-click would put a stack there).
    fn menu_slot_rules(&self, _: &dyn Host, event: &mut mod_api::MenuSlotRulesEvent<'_>) {
        if event.container == mod_api::MenuContainer::Main {
            event.may_place = false;
        }
    }

    fn menu_screen(&self, _: &dyn ClientHost, _: &mut mod_api::MenuScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: W,
            height: H,
            slots: crate::machine::screen_slots(vec![Some(OFF); SLOTS]),
            inventory_x: INVENTORY[0],
            inventory_y: INVENTORY[1],
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn menu_screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::MenuScreenDrawEvent<'_>) {
        let origin = event.origin;
        let [ox, oy] = origin;
        let at = |r: [f32; 4]| [ox + r[0], oy + r[1], r[2], r[3]];
        crate::gui::background(&mut *event.draw, origin, [W, H], &[], |_| crate::gui::SlotKind::Normal, INVENTORY);
        let draw = &mut *event.draw;
        crate::gui::slot_frame(draw, [ox + TARGET[0], oy + TARGET[1]], crate::gui::SlotKind::Normal);
        // `renderTitleTextWithOffset(target.getRelativeRight())`, a pixel higher than vanilla's.
        crate::gui::title(draw, origin, &tr(host, "item.mekanism.dictionary"), [TARGET[0] + TARGET[2], W], 5.0);
        // `renderInventoryTextAndOther`: "Tag Type:" ends 6 pixels short of 118.
        crate::gui::inventory_label(draw, origin, &tr(host, "container.inventory"), [8.0, LABEL_Y]);
        let label = tr(host, "dictionary.mekanism.tag_type");
        let width = draw.text_width(&label).min(48.0);
        widgets::scroll_text(draw, widgets::visible_ms(), &label, [ox + 112.0 - width, oy + LABEL_Y, 48.0], widgets::Align::Left, 1.0, crate::gui::TEXT);
        crate::mb_screen::inner_screen(draw, at(LIST), &[], 1.0);
        crate::mb_screen::inner_screen(draw, at(DROPDOWN), &[], 1.0);
        STATE.with_borrow(|s| {
            if let Some(stack) = &s.target {
                draw.item_stack(stack, [ox + TARGET[0], oy + TARGET[1]], 16.0);
            }
            crate::gui::scroll_bar(draw, at(TRACK), s.scroll);
            let first = s.first();
            for (i, line) in s.lines().iter().enumerate().skip(first).take(ROWS) {
                let y = oy + LIST[1] + ROW * (i - first) as f32;
                if s.selected == Some(i) {
                    crate::gui::whole(draw, "mekanism:scroll/list_selection", [ox + LIST[0] + 1.0, y + 1.0, LIST[2] - 8.0, ROW], None);
                }
                widgets::scroll_text(draw, widgets::visible_ms(), line, [ox + LIST[0] + 2.0, y + 3.0, LIST[2] - 10.0], widgets::Align::Left, 0.8, widgets::SCREEN_TEXT);
            }
            option_name(host, draw, origin, s.kind, DROPDOWN[1] + 2.0);
        });
    }
}

pub fn register(r: &mut dyn Registrar) {
    r.menu_part(ID, Screen);
    let info = r.payload_handlers().registrar("1").play_to_client_typed::<Info>(PayloadId("mekanism:dictionary_tags".into()), |info, _| {
        *SENT.write().unwrap() = unpack(&info.tags);
        Ok(())
    });
    let _ = INFO_TOKEN.set(info);
    let held = r.payload_handlers().registrar("1").play_to_client_typed::<Held>(PayloadId("mekanism:dictionary_held".into()), |held, _| {
        *ANSWER.lock().unwrap() = Some(held);
        Ok(())
    });
    let _ = HELD_TOKEN.set(held);
    let ask = r.payload_handlers().registrar("1").play_to_server_typed::<Ask>(PayloadId("mekanism:dictionary_ask".into()), |value, cx| {
        let uuid = cx.player().map_err(|e| format!("{e:?}"))?.uuid();
        let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
        let _ = asked(host, uuid, &value);
        Ok(())
    });
    let _ = ASK_TOKEN.set(ask);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_canteen_and_a_feeding_helmet_have_a_paste_tank() {
        assert!(holds_paste("mekanism:canteen", || false));
        assert!(holds_paste("mekanism:mekasuit_helmet", || true) && !holds_paste("mekanism:mekasuit_helmet", || false));
        assert!(!holds_paste("mekanism:mekasuit_boots", || true));
    }

    fn set(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|i| (*i).to_owned()).collect()
    }

    fn showing(count: usize) -> State {
        State { tags: BTreeMap::from([(Kind::Item, (0..count).map(|i| format!("c:tag_{i}")).collect())]), ..Default::default() }
    }

    #[test]
    fn tag_tables_survive_the_trip() {
        let table = Table::from([("minecraft:curse".to_owned(), set(&["minecraft:binding_curse", "minecraft:vanishing_curse"])), ("my:none".to_owned(), set(&[]))]);
        let sent = unpack(&pack(&BTreeMap::from([("enchantment", table.clone())])));
        assert_eq!(sent.get("enchantment"), Some(&table));
        assert_eq!(tagged(sent.get("enchantment"), &set(&["minecraft:binding_curse"])), ["minecraft:curse"]);
        assert!(tagged(sent.get("potion"), &set(&["minecraft:water"])).is_empty());
    }

    #[test]
    fn a_target_without_the_shown_kind_shows_its_first() {
        let mut s = State { kind: Kind::Potion, ..Default::default() };
        s.set_target(None, BTreeMap::new());
        assert_eq!(s.kind, Kind::Potion);
        s.set_target(None, BTreeMap::from([(Kind::Block, vec![]), (Kind::Item, vec!["c:dusts".to_owned()])]));
        assert_eq!((s.kind, s.lines().len()), (Kind::Item, 1));
    }

    #[test]
    fn the_list_selects_and_scrolls() {
        let mut s = showing(7);
        s.press_list([20.0, LIST[1] + 1.0 + 25.0]);
        assert_eq!(s.selected, Some(2));
        for _ in 0..3 {
            assert!(s.wheel(-1.0));
        }
        assert_eq!(s.first(), 3);
        s.press_list([20.0, LIST[1] + 1.0 + 35.0]);
        assert_eq!(s.selected, Some(6));
        // A shorter list drops the selection and the scroll.
        s.tags = showing(2).tags;
        s.set_text();
        assert_eq!((s.selected, s.first()), (None, 0));
        assert!(!s.wheel(-1.0));
        s.press_list([20.0, LIST[1] + 1.0 + 35.0]);
        assert_eq!(s.selected, None);
    }

    #[test]
    fn the_open_dropdown_lists_every_kind() {
        assert_eq!(option_at([120.0, 83.0]), None);
        assert_eq!(option_at([120.0, 85.0]), Some(0));
        assert_eq!(option_at([120.0, 180.0]), Some(9));
        assert_eq!(option_at([20.0, 85.0]), None);
    }

    #[test]
    fn an_answer_joins_only_the_target_it_is_for() {
        let mut s = State { kind: Kind::Fluid, ..Default::default() };
        s.set_target(None, BTreeMap::from([(Kind::Item, vec![])]));
        assert_eq!(s.kind, Kind::Item);
        let answer = || [(Kind::Fluid, vec!["c:oils".to_owned()])].into_iter();
        s.add_tags(s.count - 1, answer());
        assert!(!s.tags.contains_key(&Kind::Fluid));
        s.add_tags(s.count, answer());
        assert_eq!((s.kind, s.lines()), (Kind::Fluid, &["c:oils".to_owned()][..]), "the kind shown before is back");
    }

    #[test]
    fn a_mod_potions_tooltip_names_its_effects() {
        let own = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let effects: Vec<(String, String)> = [("my:rage", "Rage"), ("my:rage_quit", "Rage Quit"), ("minecraft:speed", "Speed")].iter().map(|(i, n)| ((*i).to_owned(), (*n).to_owned())).collect();
        let lines = own(&["Potion of Speed", "Rage Quit II (3:00)", "Rage", "Speedy", "", "When Applied:", "Speed"]);
        assert_eq!(effects_in(&lines, &effects), ["my:rage_quit", "my:rage"]);
        assert!(effects_in(&own(&["Potion", "No Effects"]), &effects).is_empty());
    }

    #[test]
    fn potions_name_their_effects() {
        let of = |p: &str| potion_effects(p).unwrap();
        assert_eq!(of("minecraft:long_swiftness"), ["minecraft:speed"]);
        assert_eq!(of("minecraft:strong_poison"), ["minecraft:poison"]);
        assert_eq!(of("minecraft:turtle_master").len(), 2);
        assert!(of("minecraft:awkward").is_empty());
        let (potion, effects) = potion_of(&Tag::String("minecraft:healing".into()), |_| panic!("vanilla's"));
        assert_eq!((potion.as_deref(), effects), (Some("minecraft:healing"), set(&["minecraft:instant_health"])));
        let (_, effects) = potion_of(&Tag::String("my:fury".into()), |p| vec![p.replace("fury", "rage")]);
        assert_eq!(effects, set(&["my:rage"]));
    }
}
