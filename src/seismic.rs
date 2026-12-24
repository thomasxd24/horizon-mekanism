//! The seismic vibrator (`TileEntitySeismicVibrator`) and seismic reader (`ItemSeismicReader`,
//! `GuiSeismicReader`).
//!
//! A vibrator with energy uses 5 J a tick (`usage.seismicVibrator`) and makes its chunk
//! "vibrated" while it does (`Mekanism.activeVibrators`). Using a reader in a vibrated chunk
//! shows the column of blocks under the player, from the bottom of the world to their feet: a
//! scrollable strip of the blocks with the selected layer's height, name and how many of that
//! block the column holds (`Abundancy`). Elsewhere it says it can't find vibrations.
//!
//! The reader's screen is the mod's own client screen: the server reads the column and sends it
//! (`mekanism:seismic_column`), as Mekanism's client reads its own level.

use crate::energy;
use mod_api::{
    BlockEntityEvent, BlockEntityTickEvent, ClientHost, Compound, Flow, Host, HostSide, InteractionResult, LevelSide, ModContainer, ModEnergyBuffer, PayloadCodec,
    PayloadId, Registrar, ServerHost, ToClient,
};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const VIBRATOR: &str = "mekanism:seismic_vibrator";
pub const READER: &str = "mekanism:seismic_reader";
/// `usage.seismicVibrator`.
pub fn usage() -> i64 {
    crate::config::usage::SEISMIC_VIBRATOR.get()
}
const ENERGY_SLOT: usize = 0;
/// Menu data: active, energy (4), the redstone control ([`crate::redstone::data`]), the chunk's
/// x and z (2 each).
pub(crate) const DATA: usize = 10;
/// The redstone control's menu data slot.
const REDSTONE: usize = 5;
const POWER_BAR: [f32; 4] = [164.0, 15.0, 6.0, 54.0];
use crate::MOD_ID;

/// Vibrating chunks: (dimension, chunk x, chunk z) → the game tick a vibrator there last ran.
/// A chunk: dimension, x, z.
type ChunkAt = (String, i32, i32);

static VIBRATING: Mutex<Option<HashMap<ChunkAt, i64>>> = Mutex::new(None);

fn mark(dimension: &str, pos: [i32; 3], now: i64) {
    VIBRATING.lock().unwrap().get_or_insert_with(HashMap::new).insert((dimension.to_owned(), pos[0] >> 4, pos[2] >> 4), now);
}

/// `WorldUtils.isChunkVibrated`: a vibrator in the chunk ran in the last few ticks.
pub fn vibrated(dimension: &str, pos: [i32; 3], now: i64) -> bool {
    VIBRATING.lock().unwrap().as_ref().and_then(|m| m.get(&(dimension.to_owned(), pos[0] >> 4, pos[2] >> 4))).is_some_and(|t| now - *t <= 5)
}

struct Vibrator;

#[mod_api::horizon_part]
impl mod_api::BlockPart for Vibrator {}

#[mod_api::horizon_part]
impl mod_api::BlockEntityPart for Vibrator {
    fn block_entity(&self, _: LevelSide<'_>, _: &mut BlockEntityEvent<'_>) -> Option<Compound> {
        Some(Compound::new())
    }

    fn block_entity_ticks(&self, _: &dyn Host, event: &mut mod_api::BlockEntityTicksEvent<'_>) {
        event.ticks = true;
    }

    fn block_entity_tick(&self, host: &mut dyn ServerHost, event: &mut BlockEntityTickEvent<'_>) {
        let Some(level) = host.level(host.dimension()) else { return };
        let pos = event.pos;
        let before = (*event.entity).clone();
        let mut fields = before.clone();
        fields.items.resize(fields.items.len().max(1), None);
        fields.data.resize(fields.data.len().max(DATA), 0);
        let cap = usage() * energy::STORAGE_MULTIPLIER;
        let mut stored = crate::power::energy_of(&fields.nbt).clamp(0, cap);
        crate::machines::charge_from_slot(&*host, &mut fields.items, ENERGY_SLOT, &mut stored, cap);
        // `if (canFunction())`: held by redstone, it uses nothing and doesn't vibrate.
        let can_function = crate::redstone::check(&*host, level, pos, &mut fields.nbt);
        let active = can_function && stored >= usage();
        if active {
            stored -= usage();
            let now = level.game_time(&*host).unwrap_or(0);
            mark(host.dimension(), pos, now);
        }
        crate::power::set_energy(&mut fields.nbt, stored);
        let text = if active { "true" } else { "false" };
        if level.block_property(&*host, pos, "active").is_some_and(|v| v != text) {
            host.set_block_property(pos, "active", text);
        }
        let mut data = vec![i32::from(active)];
        data.extend(crate::mb_screen::split64(stored as u64));
        data.push(crate::redstone::data(&fields.nbt));
        for c in [pos[0].div_euclid(16), pos[2].div_euclid(16)] {
            data.extend(crate::machine::split_data(i64::from(c as u32)));
        }
        fields.data[..DATA].copy_from_slice(&data);
        if fields == before {
            *event.reply = mod_api::BlockEntityTickReply::Unchanged;
        } else {
            *event.entity = fields;
        }
    }

    fn screen(&self, _: &dyn Host, _: &mut mod_api::ScreenEvent<'_>) -> Option<mod_api::Screen> {
        Some(mod_api::Screen {
            width: 176.0,
            height: 166.0,
            slots: crate::machine::screen_slots(vec![Some([143.0, 35.0])]),
            inventory_x: 8.0,
            inventory_y: 84.0,
            own_background: true,
            own_labels: true,
            ..Default::default()
        })
    }

    fn menu_button(&self, _: &mut dyn ServerHost, event: &mut mod_api::MenuButtonEvent<'_>) {
        let mut fields = (*event.entity).clone();
        if crate::redstone::press(&mut fields.nbt, event.context.id) {
            *event.entity = fields;
        }
    }

    fn screen_click(&self, _: &dyn ClientHost, event: &mut mod_api::ScreenClickEvent<'_>) -> Option<i32> {
        crate::redstone::click(176.0, event.at, event.right)
    }

    fn screen_tooltip(&self, host: &dyn ClientHost, event: &mut mod_api::ScreenTooltipEvent<'_>) {
        let d = event.data;
        if let Some(v) = d.get(REDSTONE) {
            event.lines.extend(crate::redstone::tooltip(host, 176.0, event.at, crate::redstone::shown(*v)));
        }
        let cap = (usage() * energy::STORAGE_MULTIPLIER) as u64;
        if d.len() >= DATA && crate::mb_screen::inside(event.at, POWER_BAR) {
            event.lines.push(format!("{} / {}", crate::mb_screen::joules(crate::mb_screen::join64(&d[1..5])), crate::mb_screen::joules(cap)));
        }
        if d.len() >= DATA && crate::mb_screen::inside(event.at, crate::machine_screen::ENERGY_TAB) {
            // `GuiEnergyTab(energyContainer, getActive)`: using while it vibrates, and needed.
            let stored = crate::mb_screen::join64(&d[1..5]);
            let using = if d[0] != 0 { usage() as u64 } else { 0 };
            event.lines.push(crate::mb_screen::tr(host, "gui.mekanism.using", &[&crate::mb_screen::joules(using)]));
            event.lines.push(crate::mb_screen::tr(host, "gui.mekanism.needed", &[&crate::mb_screen::joules(cap.saturating_sub(stored))]));
        }
        if d.len() >= DATA {
            event.lines.extend(crate::gui::warning_tooltip(host, event.at, 176.0, &warnings(d)));
        }
        crate::gui::screen_tooltip(host, event);
    }

    fn screen_draw(&self, host: &dyn ClientHost, event: &mut mod_api::ScreenDrawEvent<'_>) {
        let d = event.data;
        if d.len() < DATA {
            return;
        }
        let [ox, oy] = event.origin;
        crate::gui::background(&mut *event.draw, event.origin, [176.0, 166.0], &[Some([143.0, 35.0])], |_| crate::gui::SlotKind::Power, [8.0, 84.0]);
        let draw = &mut *event.draw;
        let cap = (usage() * energy::STORAGE_MULTIPLIER) as f64;
        crate::gui::power_bar(draw, [ox + POWER_BAR[0], oy + POWER_BAR[1], POWER_BAR[2], POWER_BAR[3]], (crate::mb_screen::join64(&d[1..5]) as f64 / cap) as f32);
        let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
        let status = if d[0] != 0 { tr("seismic_vibrator.mekanism.vibrating", &[]) } else { tr("chemical_mode.mekanism.idle", &[]) };
        // `MekanismLang.CHUNK`: the chunk it stands in.
        let chunk = tr("seismic_vibrator.mekanism.chunk", &[&chunk_of(d, 6).to_string(), &chunk_of(d, 8).to_string()]);
        crate::mb_screen::inner_screen(draw, [ox + 16.0, oy + 23.0, 112.0, 40.0], &[status, chunk], 0.8);
        let title = tr("block.mekanism.seismic_vibrator", &[]);
        draw.text(&title, [ox + (176.0 - draw.text_width(&title)) / 2.0, oy + 6.0], crate::gui::TEXT, false);
        draw.text(&tr("container.inventory", &[]), [ox + 8.0, oy + 72.0], crate::gui::TEXT, false);
        crate::gui::energy_tab(draw, [ox + crate::machine_screen::ENERGY_TAB[0], oy + crate::machine_screen::ENERGY_TAB[1], 26.0, 26.0]);
        crate::gui::warning_tab(draw, event.origin, 176.0, &warnings(d));
        crate::redstone::draw_tab(draw, event.origin, 176.0, crate::redstone::shown(d[REDSTONE]));
    }
}

fn chunk_of(d: &[i32], at: usize) -> i32 {
    crate::machine::join_data(d[at], d[at + 1]) as u32 as i32
}

/// `NOT_ENOUGH_ENERGY` on its power bar: less stored than a tick takes.
fn warnings(d: &[i32]) -> Vec<&'static str> {
    if (crate::mb_screen::join64(&d[1..5]) as i64) < usage() { vec!["no_energy"] } else { Vec::new() }
}

/// A column as the reader shows it: the lowest height and each block's id, bottom first, as a
/// palette and an index a layer.
#[derive(PayloadCodec, Clone, Debug, Default, PartialEq)]
pub struct Column {
    pub min_y: i32,
    pub palette: Vec<String>,
    pub layers: Vec<i32>,
}

impl Column {
    pub fn from_ids(min_y: i32, ids: impl IntoIterator<Item = String>) -> Self {
        let mut c = Column { min_y, ..Default::default() };
        for id in ids {
            let i = match c.palette.iter().position(|p| *p == id) {
                Some(i) => i,
                None => {
                    c.palette.push(id);
                    c.palette.len() - 1
                }
            };
            c.layers.push(i as i32);
        }
        c
    }

    pub fn id(&self, layer: usize) -> Option<&str> {
        self.palette.get(*self.layers.get(layer)? as usize).map(String::as_str)
    }

    /// How many layers hold the block of `layer` (`blockFrequencies`).
    pub fn abundance(&self, layer: usize) -> usize {
        let Some(b) = self.layers.get(layer) else { return 0 };
        self.layers.iter().filter(|l| *l == b).count()
    }
}

static COLUMN_TOKEN: OnceLock<ToClient<Column>> = OnceLock::new();

/// The reader's client state: the column and the selected layer.
static SHOWN: Mutex<Option<(Column, usize)>> = Mutex::new(None);

struct Reader;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Reader {
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return Some(InteractionResult::Success) };
        let player = host.player(event.player)?;
        let level = player.level(&*host)?;
        let at = player.entity().position(&*host)?;
        let pos = [at[0].floor() as i32, at[1].floor() as i32, at[2].floor() as i32];
        let now = level.game_time(&*host).unwrap_or(0);
        let name = player.name(&*host).unwrap_or_default();
        if !vibrated(host.dimension(), pos, now) {
            let _ = host.commands().run_command(&format!("tellraw {name} {{\"translate\":\"seismic_reader.mekanism.no_vibrations\",\"color\":\"red\"}}"));
            return Some(InteractionResult::SuccessServer);
        }
        let min_y = level.dimension_type(&*host).map_or(-64, |t| t.min_y);
        let ids: Vec<String> = (min_y..=pos[1]).map(|y| level.block(&*host, [pos[0], y, pos[2]]).map(|b| b.id(&*host).to_string()).unwrap_or_else(|| "minecraft:air".to_owned())).collect();
        let column = Column::from_ids(min_y, ids.into_iter().map(|id| if id.ends_with("cave_air") || id.ends_with("void_air") { "minecraft:air".to_owned() } else { id }));
        crate::advancements::fire(host, event.player, "mekanism:view_vibrations");
        if let Some(token) = COLUMN_TOKEN.get() {
            let _ = token.send(host, player, &column);
        }
        Some(InteractionResult::SuccessServer)
    }
}

/// The panel: 150 × 182 in the middle of the screen.
const PANEL: [f32; 2] = [150.0, 182.0];
const UP: [f32; 4] = [129.0, 11.0, 14.0, 14.0];
const DOWN: [f32; 4] = [129.0, 157.0, 14.0, 14.0];

fn origin(screen: &mod_api::ScreenView<'_>) -> [f32; 2] {
    let r = screen.rect;
    [r[0] + ((r[2] - PANEL[0]) / 2.0).floor(), r[1] + ((r[3] - PANEL[1]) / 2.0).floor()]
}

/// Drops the reader's column, so another screen of the mod's own isn't drawn over by it.
pub fn forget() {
    *SHOWN.lock().unwrap() = None;
}

fn ours(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD_ID) && SHOWN.lock().unwrap().is_some()
}

/// Draws the reader (`screen_render_post`).
pub fn render(host: &dyn ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
    if !ours(host) {
        return;
    }
    let shown = SHOWN.lock().unwrap();
    let Some((column, layer)) = shown.as_ref() else { return };
    let [ox, oy] = origin(event.screen);
    let draw = &mut *event.draw;
    crate::mb_screen::panel(draw, [ox, oy, PANEL[0], PANEL[1]]);
    let tr = |k: &str, a: &[&str]| crate::mb_screen::tr(host, k, a);
    // Selected layer: name and abundance.
    let mut lines = Vec::new();
    if let Some(id) = column.id(*layer) {
        let key = id.replacen(':', ".", 1);
        lines.push(host.translate(&format!("block.{key}")).unwrap_or_else(|| id.to_owned()));
        lines.push(tr("seismic_reader.mekanism.abundancy", &[&column.abundance(*layer).to_string()]));
    }
    crate::mb_screen::inner_screen(draw, [ox + 5.0, oy + 11.0, 69.0, 50.0], &lines, 0.6);
    crate::mb_screen::inner_screen(draw, [ox + 77.0, oy + 11.0, 51.0, 160.0], &[], 1.0);
    // The strip: four layers above and below the selected one, top first.
    for i in 0..9i32 {
        let l = *layer as i32 + 4 - i;
        if l < 0 || l as usize >= column.layers.len() {
            continue;
        }
        let Some(id) = column.id(l as usize) else { continue };
        if id == "minecraft:air" {
            continue;
        }
        let y = oy + 18.0 + 16.0 * i as f32;
        let (size, x) = if i == 4 { (16.0, ox + 95.0) } else { (12.8, ox + 96.6) };
        if let Some(item) = mod_api::Identifier::parse(id).ok().and_then(|i| host.item_key(&i)) {
            draw.item(item, [x, y], size);
        } else {
            let fluid = if id.ends_with("lava") { "minecraft:lava" } else { "minecraft:water" };
            draw.fluid(fluid, [x, y], size);
        }
    }
    // The height of the selected layer, by the arrow.
    let height = (column.min_y + *layer as i32).to_string();
    draw.text_scaled(&height, [ox + 79.0, oy + 85.0], 0xFF_3C_FE_9A, false, 0.7);
    draw.text_scaled(">", [ox + 89.0, oy + 85.0], 0xFF_3C_FE_9A, false, 0.7);
    crate::mb_screen::button(draw, [ox + UP[0], oy + UP[1], UP[2], UP[3]], "^", *layer + 1 < column.layers.len(), 0xFF_40_40_40);
    crate::mb_screen::button(draw, [ox + DOWN[0], oy + DOWN[1], DOWN[2], DOWN[3]], "v", *layer > 0, 0xFF_40_40_40);
    let title = tr("item.mekanism.seismic_reader", &[]);
    draw.text_scaled(&title, [ox + 5.0, oy + 3.0], 0xFF_40_40_40, false, 0.7);
}

/// Moves the selected layer by `by`, within the column.
pub fn step(layer: usize, len: usize, by: i32) -> usize {
    (layer as i64 + i64::from(by)).clamp(0, len.saturating_sub(1) as i64) as usize
}

pub fn clicked(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    if !ours(host) || event.button != 0 {
        return Flow::Continue;
    }
    let [ox, oy] = origin(event.screen);
    let at = [event.screen.mouse[0] - ox, event.screen.mouse[1] - oy];
    let mut shown = SHOWN.lock().unwrap();
    let Some((column, layer)) = shown.as_mut() else { return Flow::Continue };
    if crate::mb_screen::inside(at, UP) {
        *layer = step(*layer, column.layers.len(), 1);
    } else if crate::mb_screen::inside(at, DOWN) {
        *layer = step(*layer, column.layers.len(), -1);
    } else {
        return Flow::Continue;
    }
    Flow::Cancel
}

pub fn scrolled(host: &dyn ClientHost, event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    let mut shown = SHOWN.lock().unwrap();
    let Some((column, layer)) = shown.as_mut() else { return Flow::Continue };
    let by = if event.scroll[1] > 0.0 { 1 } else if event.scroll[1] < 0.0 { -1 } else { 0 };
    *layer = step(*layer, column.layers.len(), by);
    Flow::Cancel
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(VIBRATOR);
    r.block_container(
        &block,
        ModContainer { slots: 1, faces: std::array::from_fn(|_| vec![ENERGY_SLOT]), inputs: vec![ENERGY_SLOT], menu: Some(VIBRATOR.to_owned()), ..Default::default() },
    );
    let cap = energy::clamp_i32(usage() * energy::STORAGE_MULTIPLIER);
    r.block_energy(&block, ModEnergyBuffer { capacity: cap, max_insert: cap, max_extract: 0, insert_faces: [true; 6], extract_faces: [false; 6], ..Default::default() });
    let be = r.block_entity_type(&crate::mek_id("seismic_vibrator")).blocks(&[VIBRATOR]).build();
    r.block_entity_part(&be, Vibrator).expect("mekanism seismic vibrator type");
    crate::sides::provide_back_energy(r, &be);
    r.block_entity_part(&be, crate::looks::VibratorLook).expect("mekanism seismic vibrator look");
    crate::use_prediction::open_menu(r, block);
    crate::security_tab::secured(&be);
    let reader = r.item_key(READER);
    r.item_part(reader, Reader);
    let token = r.payload_handlers().registrar("1").play_to_client_typed::<Column>(PayloadId("mekanism:seismic_column".into()), |column, cx| {
        let host = cx.client_host().map_err(|e| format!("{e:?}"))?;
        // The layer under the player's feet first.
        let top = column.layers.len().saturating_sub(1);
        *SHOWN.lock().unwrap() = Some((column, top));
        host.mod_screen_open(MOD_ID);
        Ok(())
    });
    let _ = COLUMN_TOKEN.set(token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_counts_each_block_and_steps_within_it() {
        let ids = ["minecraft:bedrock", "minecraft:deepslate", "minecraft:diamond_ore", "minecraft:deepslate", "minecraft:stone"];
        let c = Column::from_ids(-64, ids.iter().map(|s| s.to_string()));
        assert_eq!(c.palette.len(), 4);
        assert_eq!(c.id(2), Some("minecraft:diamond_ore"));
        assert_eq!(c.abundance(1), 2);
        assert_eq!(c.abundance(2), 1);
        assert_eq!(step(4, 5, 1), 4);
        assert_eq!(step(0, 5, -1), 0);
        assert_eq!(step(2, 5, -1), 1);
    }

    #[test]
    fn a_vibrator_vibrates_its_chunk_for_a_few_ticks() {
        mark("minecraft:overworld", [33, 70, -1], 100);
        assert!(vibrated("minecraft:overworld", [47, 10, -16], 103));
        assert!(!vibrated("minecraft:overworld", [48, 10, -16], 103));
        assert!(!vibrated("minecraft:the_nether", [33, 10, -1], 103));
        assert!(!vibrated("minecraft:overworld", [33, 10, -1], 120));
    }
}
