//! Mekanism for Horizon: the native half of the port.
//!
//! The data half (blocks, items, recipes, models, textures...) lives in `assets/` and `data/`,
//! generated from Mekanism's own files by `tools/convert.py`. This crate adds what the data can't
//! say: the recipe types and components Mekanism's data uses, which way blocks face when placed,
//! and the machines themselves (energy, processing, chemicals, upgrades, menus and screens).

// Struct literals of game types end with `..Default::default()` so a field a later game build
// adds doesn't break the mod (`cargo horizon-mod check` asks for it).
#![allow(clippy::needless_update)]

/// The mod's id, as `horizon-mod.toml` and the Horizon registry name it (`mekanism` there is another
/// author's port). Key mappings, settings and mod screens go by it. Content does not: every block,
/// item and data id stays in Mekanism's own namespaces (`mekanism:`, `mekanismgenerators:` ...),
/// which the manifest owns, so saved worlds and Mekanism's data keep working.
pub(crate) const MOD_ID: &str = "mekanism_horizon";

/// `id` with Mekanism's namespace when it has none. The game puts a bare id the mod declares in
/// the mod id's namespace, which is not Mekanism's.
pub(crate) fn mek_id(id: &str) -> std::borrow::Cow<'_, str> {
    if id.contains(':') {
        std::borrow::Cow::Borrowed(id)
    } else {
        std::borrow::Cow::Owned(format!("mekanism:{id}"))
    }
}

/// Attach `part` to `block` as a block Part under its own kind name (`<type> (block)`).
///
/// The game keeps one Part of a kind per id: a type attached both as a block Part and as the
/// Part of a block entity type with the same id (`mekanism:teleporter`) is refused at load
/// ("attached to ... twice") and the game stops. `block_part` names the kind after the type,
/// so a type that is both kinds of Part goes through here for its block side.
pub(crate) fn own_block_part<P: mod_api::BlockPart>(
    r: &mut dyn mod_api::Registrar,
    block: mod_api::BlockKey,
    part: P,
) {
    let kind: &'static str = Box::leak(format!("{} (block)", std::any::type_name::<P>()).into_boxed_str());
    mod_api::BlocksRegistrar::attach_block_part(r, block, kind, std::sync::Arc::new(part));
}

mod active;
mod armor;
pub mod chem_engine;
mod chem_fluid_slots;
pub mod chem_recipe;
pub mod chemical;
pub mod chemical_api;
pub mod config;
pub mod vein_placement;
mod ore_feature;
pub mod energy;
pub mod energy_blocks;
mod energy_items;
mod entity_data;
mod boiler;
mod chem_machines;
pub mod machine;
mod machine_screen;
mod upgrade_install;
mod tweaker;
mod sps_render;
mod farm_rules;
mod game_textures;
mod gear_model;
mod stand_model;
pub mod recipe;
pub mod tanks;
pub mod transfer;
pub mod use_prediction;
pub mod heat;
mod pump_screen;
mod holiday;
pub mod transporters;
mod turbine;
mod units;
mod generated {
    include!("generated/tables.rs");
}
mod advancements;
mod robit;
mod robit_menu;
mod robit_screen;
mod bins;
mod block_fx;
mod component_recipes;
mod facing;
mod factories;
mod factory_sort;
mod fuel_generators;
mod installers;
mod logistics;
mod machines;
pub mod power;
mod pump;
mod configurator;
mod cuboid;
mod dynamic_tank;
mod dictionary;
mod evaporation;
mod fission;
mod fusion;
mod gear;
mod bolts;
mod bounding;
mod bounding_ports;
mod miner;
mod miner_config;
mod teleporter;
mod obsidian_tnt;
mod shield_look;
mod radiation;
mod disassembler;
mod qio;
mod qio_dashboard;
mod qio_select;
mod qio_viewer;
mod alloys;
mod gui;
mod windows;
mod laser;
mod induction;
mod keep;
mod sides;
mod chargepad;
mod waste_barrel;
mod alarm;
mod light;
mod comparator;
mod mb_screen;
mod side_screen;
mod sps;
mod mek_build;
mod mek_command;
mod mekasuit;
mod mekasuit_model;
mod mekatool;
pub mod modules;
mod station;
mod config_card;
mod cardboard;
mod dropper;
mod hardcore;
mod personal;
mod plenisher;
mod stabilizer;
mod liquifier;
mod crumbs;
mod security;
mod sorter;
mod sorter_filters;
mod walkie;
mod status_overlay;
mod mob_gear;
mod fluid_tank_item;
mod machine_sound;
mod gear_sound;
mod mb_cache;
mod mb_slots;
mod matrix_stats;
mod mb_page;
mod mb_render;
mod net_fill;
mod settings;
mod server_config;
mod networks;
mod tank_valve;
mod portable_qio;
mod portable_teleporter;
mod portal_fx;
mod baby_mobs;
mod baby_models;
mod balloons;
mod flame;
mod readers;
mod redstone;
mod weapons;
mod worn;
mod xp_containment;
mod widgets;
mod assemblicator;
mod seismic;
mod entangloporter;
mod filters;
mod security_tab;
mod menu_types;
mod text_input;
mod world_data;
mod oredictionificator;
mod oredict_filter;
mod chem_items;
mod item_chemicals;
mod freq_select;
mod frequencies;
mod hud;
mod helmet_hud;
mod radial;
mod paxel;
mod transmitter_model;
mod transporter_paths;
mod visuals;
mod looks;
mod effect_tags;
mod lightning;
mod sparkle;
mod retrogen;
mod vibrations;
mod tooltips;
mod creative;
mod game_tests;
mod face_mounted;
mod plastic_road;

use mod_api::{BreakBlockEvent, ServerTickEvent, ServerTickPhase, ExplosionDetonateEvent, LootDropsEvent, PlayerLoggedInEvent, ComponentTypesEvent, Flow, Hooks, HostSide, LeftClickBlockEvent, Registrar, RegistrationContext, ServerHost, TagsUpdatedEvent};

#[derive(Default)]
struct Mekanism;

#[mod_api::horizon_mod]
impl Hooks for Mekanism {
    fn add_server_reload_listeners(&self, _: &dyn mod_api::Host, event: &mut mod_api::AddServerReloadListenersEvent<'_>) {
        dictionary::add_listeners(event);
    }

    fn register(&self, r: &mut dyn Registrar, ctx: &RegistrationContext) {
        game_tests::set_enabled(ctx.game_tests_enabled());
        // First: what's declared below is sized by the options.
        config::register(r, ctx);
        vein_placement::register(r);
        farm_rules::register(r);
        mekasuit_model::register(r);
        ore_feature::register(r);
        lightning::register(r);
        sparkle::register(r);
        // Mekanism's recipe types: registered so their recipes load; the machines read the
        // JSON themselves (`recipe.rs`). Each type is its own serializer, as in Mekanism.
        for kind in generated::RECIPE_TYPES {
            r.register_recipe_type(kind);
            r.register_raw_recipe_serializer(kind, kind);
        }
        component_recipes::register(r);
        facing::register(r);
        machines::register(r);
        chem_machines::register(r);
        energy_items::register(r);
        logistics::register(r);
        fluid_tank_item::register(r);
        fuel_generators::register(r);
        factories::register(r);
        bins::register(r);
        keep::register(r);
        pump::register(r);
        configurator::register(r);
        radial::register(r);
        dynamic_tank::register(r);
        induction::register(r);
        evaporation::register(r);
        sps::register(r);
        boiler::register(r);
        turbine::register(r);
        fission::register(r);
        fusion::register(r);
        laser::register(r);
        installers::register(r);
        power::register(r);
        heat::register(r);
        transporters::register(r);
        alloys::register(r);
        gear::register(r);
        armor::register(r);
        bounding::register(r);
        bounding_ports::register(r);
        miner::register(r);
        teleporter::register(r);
        radiation::register(r);
        helmet_hud::register(r);
        disassembler::register(r);
        qio::register(r);
        modules::register(r);
        creative::register(r);
        upgrade_install::register(r);
        mekatool::register(r);
        paxel::register(r);
        mekasuit::register(r);
        station::register(r);
        config_card::register(r);
        cardboard::register(r);
        dropper::register(r);
        chargepad::register(r);
        waste_barrel::register(r);
        personal::register(r);
        plenisher::register(r);
        stabilizer::register(r);
        liquifier::register(r);
        security::register(r);
        sorter::register(r);
        entangloporter::register(r);
        seismic::register(r);
        assemblicator::register(r);
        weapons::register(r);
        readers::register(r);
        dictionary::register(r);
        portable_qio::register(r);
        qio_dashboard::register(r);
        portable_teleporter::register(r);
        freq_select::register(r);
        qio_select::register(r);
        balloons::register(r);
        flame::register(r);
        walkie::register(r);
        status_overlay::register(r);
        oredictionificator::register(r);
        oredict_filter::register(r);
        plastic_road::register(r);
        tweaker::register(r);
        mb_page::register(r);
        text_input::register(
            r,
            &[
                (security::ID, security::add_trusted),
                (heat::RESISTIVE_ID, heat::set_usage),
                (laser::AMPLIFIER, laser::set_amp_text),
                (fission::ID, fission::set_rate_limit),
                (fusion::ID, fusion::set_injection),
                (entangloporter::ID, freq_select::typed),
                (oredictionificator::ID, oredictionificator::edit_filter),
                (miner_config::ID, miner_config::text),
                (portable_teleporter::ID, freq_select::typed),
                (teleporter::ID, freq_select::typed),
                (qio_select::TILE_MENU, freq_select::typed),
                (qio_select::ITEM_MENU, freq_select::typed),
                (qio::REDSTONE_ADAPTER, qio::typed),
            ],
        );
        alarm::register(r);
        face_mounted::register(r);
        security_tab::register(r);
        light::register(r);
        comparator::register(r);
        block_fx::register(r);
        portal_fx::register(r);
        tooltips::register(r);
        settings::register(r);
        server_config::register(r);
        baby_mobs::register(r, ctx);
        mob_gear::register(r);
        obsidian_tnt::register(r);
        robit::register(r);
        robit_menu::register(r);
        robit_screen::register(r);
        // Last: after every block entity type's own Parts (the first update tag wins).
        security_tab::attach_tags(r);
    }

    fn register_game_tests(&self, _: &dyn mod_api::Host, event: &mut mod_api::RegisterGameTestsEvent<'_>) {
        game_tests::register(event);
    }

    fn data_map_types(&self, _: &mut dyn ServerHost, event: &mut mod_api::DataMapTypesEvent<'_>) {
        mekasuit::data_map_types(event);
    }

    fn data_maps_updated(&self, host: HostSide<'_>, event: &mut mod_api::DataMapsUpdatedEvent<'_>) {
        mekasuit::data_maps_updated(host, event);
    }

    fn living_equipment_change(&self, host: &mut dyn ServerHost, event: &mut mod_api::LivingEquipmentChangeEvent<'_>) {
        mekasuit::equipment_change(host, event);
        worn::equipment_change(host, event);
    }

    fn entity_tick_listened(&self, _: &mut dyn ServerHost, event: &mut mod_api::EntityTickListenedEvent) {
        event.listened |= mekasuit::entity_ticks_wanted() || baby_mobs::ticks_wanted();
    }

    fn entity_tick_post(&self, host: &mut dyn ServerHost, event: &mut mod_api::EntityTickPostEvent<'_>) {
        mekasuit::entity_tick(host, event.entity);
        baby_mobs::ticked(host, event);
    }

    fn entity_leave_level(&self, _: &mut dyn ServerHost, event: &mut mod_api::EntityLeaveLevelEvent<'_>) {
        mekasuit::entity_left(event.entity);
        baby_mobs::left(event.entity);
        worn::left(event.entity);
        robit::left(event.entity);
    }

    fn item_tooltip(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ItemTooltipEvent<'_>) {
        tooltips::item_tooltip(host, event);
    }

    fn item_attribute_modifier(&self, event: &mut mod_api::ItemAttributeModifierEvent<'_>) {
        armor::attributes(event);
        disassembler::attributes(event);
    }

    fn living_entity_use_item_finish(&self, host: HostSide<'_>, event: &mut mod_api::LivingEntityUseItemFinishEvent<'_>) {
        liquifier::finish_using(host, event);
    }

    fn player_tick_pre(&self, host: HostSide<'_>, event: &mut mod_api::PlayerTickPreEvent) {
        gear::player_tick_pre(host, event.player);
    }

    fn player_tick_post(&self, host: HostSide<'_>, event: &mut mod_api::PlayerTickPostEvent) {
        if let HostSide::Server(server) = host {
            chem_fluid_slots::note_menu(server, event.player);
            radiation::player_tick(server, event.player);
            gear::player_tick_post(HostSide::Server(server), event.player);
            mekasuit::player_tick_post(HostSide::Server(&mut *server), event.player);
            worn::player_tick(server, event.player);
        } else if let HostSide::Client(client) = host {
            gear::player_tick_post(HostSide::Client(&mut *client), event.player);
            mekasuit::player_tick_post(HostSide::Client(client), event.player);
        }
    }

    fn living_jump_velocity(&self, context: &dyn mod_api::LoopContext, event: &mut mod_api::LivingJumpVelocityEvent<'_>) {
        mekasuit::jump_velocity(context, event);
    }

    fn living_visibility(&self, host: &dyn mod_api::Host, event: &mut mod_api::LivingVisibilityEvent) {
        mekasuit::visibility(host, event);
    }

    fn living_fluid_travel(&self, context: &dyn mod_api::LoopContext, event: &mut mod_api::LivingFluidTravelEvent<'_>) {
        mekasuit::fluid_travel(context, event);
    }

    fn use_item_on_block(&self, host: HostSide<'_>, event: &mut mod_api::UseItemOnBlockEvent<'_>) -> Flow {
        use_prediction::use_item_on_block(host, event)
    }

    fn living_incoming_damage(&self, level: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::LivingIncomingDamageEvent<'_>) -> Flow {
        if sps::struck(event.source.damage_type) {
            event.container.set_new_damage(0.0);
        }
        if robit::incoming_damage(event) == Flow::Cancel {
            return Flow::Cancel;
        }
        mekasuit::incoming_damage(&*level, event)
    }

    fn living_damage_pre(&self, level: &mut dyn mod_api::LevelRandomHost, event: &mut mod_api::LivingDamagePreEvent<'_>) {
        mekasuit::damage_pre(&*level, event);
        robit::damage_pre(event);
    }

    fn living_change_target(&self, host: &dyn mod_api::Host, event: &mut mod_api::LivingChangeTargetEvent<'_>) -> Flow {
        robit::change_target(host, event)
    }

    fn register_entity_renderers(&self, _: &RegistrationContext, event: &mut mod_api::RegisterEntityRenderersEvent<'_>) {
        robit_screen::register_renderer(event);
    }

    fn get_enchantment_level(&self, event: &mut mod_api::GetEnchantmentLevelEvent<'_>) {
        modules::get_enchantment_level(event);
        weapons::get_enchantment_level(event);
    }

    fn living_fall(&self, context: &dyn mod_api::LoopContext, event: &mut mod_api::LivingFallEvent<'_>) -> Flow {
        gear::living_fall(context, event)
    }

    fn mod_container_viewers(&self, host: &mut dyn ServerHost, event: &mut mod_api::ModContainerViewersEvent<'_>) {
        mb_screen::viewers(event.dimension, event.pos, event.viewers);
        personal::viewers(host, event.dimension, event.pos, event.viewers, event.previous);
    }

    fn level_load(&self, host: &mut dyn ServerHost, event: &mut mod_api::LevelLoadEvent<'_>) {
        world_data::level_load(host, event.dimension);
    }

    fn validate_tickets(&self, host: &mut dyn ServerHost, event: &mut mod_api::ValidateTicketsEvent<'_>) {
        stabilizer::validate(host, event);
    }

    fn level_save(&self, host: &mut dyn ServerHost, event: &mut mod_api::LevelSaveEvent<'_>) {
        world_data::level_save(host, event.dimension);
    }

    fn server_stopping(&self, host: &mut dyn ServerHost, _: &mut mod_api::ServerStoppingEvent) {
        flame::settle_resets(host);
    }

    fn server_stopped(&self, _: &mut dyn ServerHost, _: &mut mod_api::ServerStoppedEvent) {
        world_data::clear();
        active::clear();
        retrogen::clear();
        transporter_paths::clear();
        sparkle::clear();
    }

    fn block_changed(&self, _: &dyn mod_api::LevelHost, event: &mut mod_api::BlockChangedEvent) {
        transporters::block_changed(event);
        sparkle::block_changed(event);
        bounding::block_changed(event);
    }

    fn chunk_load(&self, host: &mut dyn ServerHost, event: &mut mod_api::ChunkLoadEvent<'_>) {
        retrogen::chunk_load(event);
        mek_command::chunk_event(host, event.dimension, event.chunk, "command.mekanism.chunk.loaded", vec![]);
    }

    fn chunk_unload(&self, host: &mut dyn ServerHost, event: &mut mod_api::ChunkUnloadEvent<'_>) {
        mek_command::chunk_event(host, event.dimension, event.chunk, "command.mekanism.chunk.unloaded", vec![]);
    }

    fn chunk_ticket_level_updated(&self, host: &mut dyn ServerHost, event: &mut mod_api::ChunkTicketLevelUpdatedEvent) {
        let Some(dimension) = event.chunk.level().dimension().id(&*host) else { return };
        let levels = vec![
            mod_api::Text::literal(mek_command::ticket_level(event.old).to_string()),
            mod_api::Text::literal(mek_command::ticket_level(event.new).to_string()),
        ];
        mek_command::chunk_event(host, &dimension, event.chunk.pos(), "command.mekanism.chunk.ticket_level_changed", levels);
    }

    fn level_tick_post(&self, host: mod_api::HostSide, event: &mut mod_api::LevelTickPostEvent) {
        if let mod_api::HostSide::Server(host) = host {
            keep::tick(host);
            retrogen::tick(host, event.level);
            heat::tick_networks(host, event.level);
            active::tick(host, event.level);
            mek_command::tick(host, event.level);
            flame::tick_resets(host, event.level);
        }
    }

    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut ServerTickEvent<'_>) {
        if let ServerTickPhase::ServerTickEnd { world_running: true } = event.phase {
            server_config::refresh(&*host);
            config::refresh(&*host);
            fission::tick_meltdowns(host);
            stabilizer::tick(host);
            plastic_road::tick(&*host);
            plastic_road::suffocate(host);
            laser::tick(host);
            farm_rules::server_tick(host);
            obsidian_tnt::tick(host);
            qio_dashboard::tick(host);
            dropper::tick(host);
            bounding::tick(host);
            portable_teleporter::tick(host);
            dictionary::tick(host);
            sparkle::server_tick();
            frequencies::tick();
            freq_select::tick(host);
            qio_select::tick(host);
            robit_menu::tick(host);
            item_chemicals::tick();
        }
    }

    fn menu_clicked(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuClickedEvent) {
        qio_dashboard::clicked(host, event);
        personal::clicked(host, event);
        miner_config::clicked(host, event);
    }

    fn menu_closed(&self, _: &mut dyn ServerHost, event: &mut mod_api::MenuClosedEvent) {
        qio_dashboard::closed(event);
        portable_teleporter::closed(event);
        robit_menu::closed(event);
        dictionary::menu_closed(event);
        freq_select::closed_menu(event);
        personal::closed(event);
        miner_config::closed(event);
        matrix_stats::closed(event);
        mb_page::closed(event);
    }

    fn component_types(&self, _: &RegistrationContext, event: &mut ComponentTypesEvent<'_>) {
        for id in generated::COMPONENT_TYPES.iter().chain(&[robit::NAME, robit::MANUAL, energy_items::COMPONENT, bins::CONTENTS, fusion::COMPONENT, keep::COMPONENT, gear::JETPACK_MODE, gear::FREE_RUNNER_MODE, gear::SCUBA_TANK_MODE, disassembler::MODE, qio::CONTENTS, teleporter::LINK, modules::CONTAINER, modules::MODULE_TYPE, config_card::COMPONENT, cardboard::COMPONENT, liquifier::COMPONENT, assemblicator::COMPONENT, portable_qio::LINK, portable_qio::GRIDS, weapons::BOW_MODE, weapons::FLAMETHROWER_MODE, dropper::FLUID, fluid_tank_item::BUCKET_MODE]) {
            if !event.types.iter().any(|t| t == id) {
                event.types.push(id.to_string());
            }
        }
    }

    fn explosion_detonate(&self, host: &mut dyn ServerHost, event: &mut ExplosionDetonateEvent<'_>) {
        balloons::blown(host, event);
        // Bins blown up keep their contents in their drop, as broken ones do.
        for pos in event.blocks.iter() {
            obsidian_tnt::exploded(host, *pos);
            mb_slots::break_block(host, *pos);
            mb_cache::break_block(host, *pos);
            bins::break_block(host, *pos);
            keep::break_block(host, *pos);
            transporters::break_block(host, *pos);
        }
        cuboid::forget();
        induction::forget();
    }

    fn player_break_speed(&self, host: HostSide<'_>, event: &mut mod_api::PlayerBreakSpeedEvent) -> Flow {
        match host {
            HostSide::Server(h) => {
                security_tab::break_speed(HostSide::Server(&mut *h), event);
                disassembler::break_speed(HostSide::Server(&mut *h), event);
                mekatool::break_speed(HostSide::Server(h), event);
            }
            HostSide::Client(h) => {
                security_tab::break_speed(HostSide::Client(&mut *h), event);
                disassembler::break_speed(HostSide::Client(&mut *h), event);
                mekatool::break_speed(HostSide::Client(h), event);
            }
        }
        if event.cancelled { Flow::Cancel } else { Flow::Continue }
    }

    fn player_destroyed_block(&self, host: &mut dyn ServerHost, event: &mut mod_api::PlayerDestroyedBlockEvent) {
        let hardness = mod_api::HostBlockStates::block_states(&*host).destroy_speed(event.state).unwrap_or(1.0);
        disassembler::destroyed(host, event.pos, hardness);
        mekatool::destroyed(host, event.pos, hardness);
    }

    fn tnt_primed(&self, host: &mut dyn ServerHost, event: &mut mod_api::TntPrimedEvent) -> Flow {
        obsidian_tnt::primed(host, event.pos);
        Flow::Continue
    }

    fn player_shear_entity(&self, host: &mut dyn ServerHost, event: &mut mod_api::PlayerShearEntityEvent<'_>) -> Flow {
        mekatool::shearing_entity(host, event);
        if event.cancelled { Flow::Cancel } else { Flow::Continue }
    }

    fn entity_join_level(&self, host: &mut dyn ServerHost, event: &mut mod_api::EntityJoinLevelEvent<'_>) -> Flow {
        baby_mobs::joined(host, event);
        if !event.loaded_from_disk {
            mob_gear::joined(host, event);
        }
        Flow::Continue
    }

    fn hears_projectile_impacts(&self, _: &dyn mod_api::Host, event: &mut mod_api::HearsProjectileImpactsEvent) {
        event.hears |= mekasuit::hears_impacts();
    }

    fn projectile_impact(&self, host: &mut dyn ServerHost, event: &mut mod_api::ProjectileImpactEvent<'_>) -> Flow {
        mekasuit::impact(host, event);
        Flow::Continue
    }

    fn projectile_launch(&self, host: &mut dyn ServerHost, event: &mut mod_api::ProjectileLaunchEvent<'_>) {
        baby_mobs::launched(host, event);
    }

    fn potential_spawns(&self, host: &dyn mod_api::Host, event: &mut mod_api::PotentialSpawnsEvent<'_>) -> Flow {
        baby_mobs::potential_spawns(host, event);
        Flow::Continue
    }

    fn living_conversion_pre(&self, host: &mut dyn ServerHost, event: &mut mod_api::LivingConversionPreEvent<'_>) -> Flow {
        if baby_mobs::converting(host, event) { Flow::Cancel } else { Flow::Continue }
    }

    fn explosion_start(&self, host: &mut dyn ServerHost, event: &mut mod_api::ExplosionStartEvent<'_>) -> Flow {
        if baby_mobs::exploded(host, event.explosion) {
            return Flow::Cancel;
        }
        if obsidian_tnt::explosion(event.explosion.source, event.explosion.center) {
            return Flow::Cancel;
        }
        balloons::blast(host, event.explosion);
        Flow::Continue
    }

    fn loot_drops(&self, _: &mut dyn ServerHost, event: &mut LootDropsEvent<'_>) {
        bins::loot_drops(event);
        keep::loot_drops(event);
        cardboard::loot_drops(event);
    }

    fn block_drops(&self, level: &dyn mod_api::LevelHost, event: &mut mod_api::BlockDropsEvent<'_>) -> Flow {
        keep::level_drops(level, event);
        bins::level_drops(level, event);
        cardboard::level_drops(level, event);
        Flow::Continue
    }

    fn enchanted_block_loot(&self, level: &dyn mod_api::LevelHost, event: &mut mod_api::EnchantedBlockLootEvent<'_>) {
        keep::enchanted_block_loot(level, event);
    }

    fn loot_function(&self, event: &mut mod_api::LootFunctionEvent<'_>) {
        keep::loot_function(event);
    }

    fn finalize_spawn(&self, host: &dyn mod_api::Host, event: &mut mod_api::FinalizeSpawnEvent<'_>) -> Flow {
        mob_gear::finalize_spawn(host, event);
        Flow::Continue
    }

    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        holiday::alpha_warning(host, event.player);
        advancements::fire(host, event.player, "mekanism:logged_in");
        mekasuit::logged_in(&*host, event.player);
        holiday::logged_in(host, event.player);
        security_tab::send_frequencies(host, Some(event.player));
        farm_rules::send(host, Some(event.player));
    }

    fn break_block(&self, host: &mut dyn ServerHost, event: &mut BreakBlockEvent<'_>) -> Flow {
        if !security_tab::may_break(host, event.pos) {
            return Flow::Cancel;
        }
        if cardboard::asking() {
            return Flow::Continue;
        }
        mekatool::breaking(host, event.pos);
        cardboard::break_block(host, event.pos);
        // A broken bounding block breaks its machine.
        if let Some(main) = host.level(host.dimension()).and_then(|l| bounding::broken_main(&*host, l, event.pos)) {
            bounding::break_main(host, main, true);
        }
        mb_slots::break_block(host, event.pos);
        mb_cache::break_block(host, event.pos);
        bins::break_block(host, event.pos);
        stabilizer::break_block(host, event.pos);
        keep::break_block(host, event.pos);
        transporters::break_block(host, event.pos);
        cuboid::forget();
        induction::forget();
        evaporation::forget();
        sps::forget();
        Flow::Continue
    }

    fn left_click_block(&self, host: &mut dyn ServerHost, event: &mut LeftClickBlockEvent) -> Flow {
        bins::left_click(host, event)
    }

    fn register_commands(&self, _: &mut dyn ServerHost, event: &mut mod_api::RegisterCommandsEvent<'_>) {
        event.commands.extend(mek_command::usages());
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut mod_api::RunModCommandEvent<'_>) -> Flow {
        mek_command::run(host, event.source, event.command)
    }

    fn block_animate_tick(&self, host: &mut dyn mod_api::ClientHost, event: &mut mod_api::BlockAnimateTickEvent<'_>) {
        block_fx::animate_tick(host, event);
        radiation::animate_tick(host, event);
    }

    fn block_highlight(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::BlockHighlightEvent) -> Flow {
        mekatool::highlighted(event.pos);
        if bounding::highlighted(host, event.pos) {
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn register_render_pipelines(&self, _: &mod_api::RegistrationContext, event: &mut mod_api::RegisterRenderPipelinesEvent<'_>) {
        bolts::register_pipelines(event);
        laser::register_pipelines(event);
    }

    fn render_level_stage(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderLevelStageEvent<'_>) {
        mekatool::outline_area(host, event);
        bounding::outline(host, event);
    }

    fn submit_custom_geometry(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::SubmitCustomGeometryEvent<'_>) {
        stabilizer::draw_visuals(host, event);
        balloons::draw(host, event);
        baby_models::draw_charges(host, event);
        stand_model::draw(host, event);
        flame::draw(host, event);
        sps_render::draw(host, event);
        lightning::draw(host, event);
        laser::draw(host, event);
    }

    fn mouse_scrolling(&self, host: &mut dyn mod_api::ClientHost, event: &mut mod_api::MouseScrollingEvent) -> Flow {
        configurator::mouse_scrolling(host, event)
    }

    fn client_tick_post(&self, host: &mut dyn mod_api::ClientHost, event: &mut mod_api::ClientTickPostEvent) {
        configurator::client_tick(host, event);
        status_overlay::client_tick();
        qio_viewer::client_tick(host);
        plastic_road::tick(&*host);
        settings::client_tick(host);
        units::client_tick(&*host);
        tweaker::client_tick(host);
        gear::client_tick(host);
        sparkle::client_tick(host);
        portable_teleporter::client_tick(host);
        gear_sound::end_tick(&*host);
        text_input::client_tick(host);
        sorter_filters::client_tick(host);
        freq_select::client_tick(host);
        security_tab::client_tick(host);
        machine_screen::client_tick(host);
        dropper::client_tick(host);
        alarm::client_tick(&*host);
        machine_sound::client_tick(&*host);
        looks::client_tick(&*host);
        radiation::client_tick(host);
        config::refresh_client(&*host);
        baby_models::client_tick(host);
        worn::client_tick(&*host);
        stand_model::client_tick(&*host);
        robit_screen::client_tick(host);
    }

    fn register_particle_providers(&self, _: &RegistrationContext, event: &mut mod_api::RegisterParticleProvidersEvent<'_>) {
        radiation::register_particle_providers(event);
    }

    fn standalone_models(&self, _: &RegistrationContext, event: &mut mod_api::StandaloneModelsEvent<'_>) {
        transmitter_model::standalone_models(event);
        visuals::standalone_models(event);
        looks::standalone_models(event);
        gear_model::standalone_models(event);
        robit_screen::standalone_models(event);
        mekasuit_model::standalone_models(event);
        stand_model::standalone_models(event);
        balloons::standalone_models(event);
        flame::standalone_models(event);
    }

    fn model_baking_completed(&self, host: &mut dyn mod_api::ClientHost, _: &mut mod_api::ModelBakingCompletedEvent) {
        transmitter_model::resolve(&*host);
        visuals::resolve(&*host);
        looks::resolve(&*host);
        gear_model::resolve(&*host);
        robit_screen::resolve(&*host);
        mekasuit_model::resolve(&*host);
        stand_model::resolve(&*host);
        balloons::resolve(&*host);
        flame::resolve(&*host);
    }

    fn register_special_model_renderer(&self, _: &RegistrationContext, event: &mut mod_api::RegisterSpecialModelRendererEvent<'_>) {
        visuals::register_special(event);
        looks::register_special(event);
        shield_look::register_special(event);
    }

    fn register_block_tint_sources(&self, _: &RegistrationContext, event: &mut mod_api::RegisterBlockTintSourcesEvent<'_>) {
        looks::register_block_tints(event);
    }

    fn register_select_item_model_property(&self, _: &RegistrationContext, event: &mut mod_api::RegisterSelectItemModelPropertyEvent<'_>) {
        visuals::register_select(event);
        event.properties.extend(looks::SELECTS.iter().map(|p| (*p).to_owned()));
    }

    fn item_model_property(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ItemModelPropertyEvent<'_>) {
        looks::condition(event);
    }

    fn register_sprite_sources(&self, _: &RegistrationContext, event: &mut mod_api::RegisterSpriteSourcesEvent<'_>) {
        event.sources.push(game_textures::SOURCE.into());
    }

    fn sprite_source_read(&self, _: &RegistrationContext, event: &mut mod_api::SpriteSourceReadEvent<'_>) {
        game_textures::source(event);
    }

    fn register_item_tint_sources(&self, _: &RegistrationContext, event: &mut mod_api::RegisterItemTintSourcesEvent<'_>) {
        looks::register_tints(event);
    }

    fn item_tint_source(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ItemTintSourceEvent<'_>) {
        looks::tint(event);
    }

    fn build_creative_mode_tab_contents(&self, host: &mut dyn mod_api::ClientHost, event: &mut mod_api::BuildCreativeModeTabContentsEvent<'_>) {
        creative::build(&*host, event);
    }

    fn item_model_select_property(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ItemModelSelectPropertyEvent<'_>) {
        visuals::select(event);
        looks::select(event);
    }

    fn register_gui_layers(&self, _: &RegistrationContext, event: &mut mod_api::RegisterGuiLayersEvent<'_>) {
        event.layers.extend(hud::layers());
    }

    fn register_entity_layers(&self, _: &RegistrationContext, event: &mut mod_api::RegisterEntityLayersEvent<'_>) {
        mekasuit_model::register_layers(event);
        gear_model::register_layers(event);
        baby_models::register_layers(event);
    }

    fn render_living_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderLivingPreEvent<'_>) -> Flow {
        baby_models::pre(host, event);
        mekasuit_model::living_pre(host, event);
        Flow::Continue
    }

    fn render_player_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderPlayerPreEvent<'_>) -> Flow {
        mekasuit_model::player_pre(host, event);
        Flow::Continue
    }

    fn living_model_posed(&self, _: &dyn mod_api::LoopContext, event: &mut mod_api::LivingModelPosedEvent<'_>) {
        baby_models::posed(event);
    }

    fn register_entity_render_state_modifiers(&self, _: &RegistrationContext, event: &mut mod_api::RegisterEntityRenderStateModifiersEvent<'_>) {
        mekasuit_model::register_modifiers(event);
        gear_model::register_modifiers(event);
    }

    fn render_arm(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderArmEvent<'_>) -> Flow {
        if mekasuit_model::render_arm(host, event) { Flow::Cancel } else { Flow::Continue }
    }

    fn entity_interact(&self, host: HostSide<'_>, event: &mut mod_api::EntityInteractEvent<'_>) -> Option<mod_api::InteractionResult> {
        let mut host = host;
        robit::interact(host.reborrow(), event).or_else(|| balloons::interact(host.reborrow(), event)).or_else(|| readers::interact(host, event))
    }

    fn attack_entity(&self, host: &mut dyn ServerHost, event: &mut mod_api::AttackEntityEvent<'_>) -> Flow {
        if balloons::attacked(host, event) { Flow::Cancel } else { Flow::Continue }
    }

    fn gui_layer_draw(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::GuiLayerDrawEvent<'_>) {
        hud::draw(host, event.layer, &mut *event.draw);
    }

    fn gui_layer_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::GuiLayerPreEvent<'_>) -> Flow {
        // `RenderTickHandler.renderCrosshair`.
        if event.layer == "minecraft:crosshair" && radial::hides_crosshair(host) { Flow::Cancel } else { Flow::Continue }
    }

    fn screen_render_post(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenRenderPostEvent<'_>) {
        widgets::tick(host);
        tweaker::frame(event.screen);
        station::frame(event.screen);
        seismic::render(host, event);
        dictionary::render(host, event);
        radial::render(host, event);
        security_tab::render(host, event);
        robit_screen::render(host, event);
        machine_screen::render(host, event);
        qio_viewer::render_tooltip(host, event);
        gui::frame_done([event.screen.rect[0], event.screen.rect[1]]);
    }

    fn render_tooltip_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::RenderTooltipPreEvent<'_>) -> Flow {
        if event.stack.is_some() && qio_viewer::covers_tooltip(host) { Flow::Cancel } else { Flow::Continue }
    }

    fn screen_render_foreground(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenRenderForegroundEvent<'_>) {
        sorter_filters::render(host, event);
        oredict_filter::render(host, event);
        freq_select::render(host, event);
        robit_screen::render_window(host, event);
        qio_viewer::render(host, event);
    }

    fn screen_exclusion_areas(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenExclusionAreasEvent<'_>) {
        qio_viewer::exclusion(event);
    }

    fn screen_mouse_button_pressed_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
        let flow = pressed(host, event);
        PRESS_TAKEN.store(flow == Flow::Cancel, std::sync::atomic::Ordering::Relaxed);
        flow
    }

    fn screen_mouse_dragged_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenMouseDraggedPreEvent<'_>) -> Flow {
        text_input::mouse_dragged(event.screen.mouse);
        if windows::dragged(event.screen.mouse) == Flow::Cancel || freq_select::dragged(event) == Flow::Cancel || qio_viewer::dragged(host, event) == Flow::Cancel || station::dragged(event) == Flow::Cancel || dictionary::dragged(event) == Flow::Cancel {
            return Flow::Cancel;
        }
        tweaker::dragged(host, event)
    }

    fn screen_mouse_button_released_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenMouseButtonReleasedPreEvent<'_>) -> Flow {
        tweaker::released(event.screen);
        station::released();
        windows::released();
        freq_select::released();
        qio_viewer::released(host, event);
        dictionary::released();
        // The release of a click taken here isn't the game's either: with a stack on the cursor it
        // would drop it outside the panel (`GuiMekanism.hasClickedOutside`).
        if PRESS_TAKEN.swap(false, std::sync::atomic::Ordering::Relaxed) { Flow::Cancel } else { Flow::Continue }
    }

    fn screen_closing(&self, host: &dyn mod_api::ClientHost, _: &mut mod_api::ScreenClosingEvent<'_>) {
        widgets::screen_closed();
        gui::closed();
        tweaker::closed();
        station::closed();
        security_tab::closed();
        machine_screen::closed();
        qio_viewer::closed(host);
        sorter_filters::closed();
        oredict_filter::closed();
        dictionary::closed();
        freq_select::closed();
        robit_screen::closed();
    }

    fn screen_mouse_scrolled_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenMouseScrolledPreEvent<'_>) -> Flow {
        let taken = radial::scrolled(host, event) == Flow::Cancel
            || machine_screen::scrolled(host, event) == Flow::Cancel
            || fission::scrolled(event) == Flow::Cancel
            || miner_config::scrolled(event) == Flow::Cancel
            || tweaker::scrolled(host, event) == Flow::Cancel
            || station::scrolled(event) == Flow::Cancel
            || qio_viewer::scrolled(event) == Flow::Cancel
            || sorter_filters::scrolled(event) == Flow::Cancel
            || oredict_filter::scrolled(event) == Flow::Cancel
            || dictionary::scrolled(event) == Flow::Cancel
            || freq_select::scrolled(event) == Flow::Cancel
            || robit_screen::scrolled(event) == Flow::Cancel;
        if taken {
            return Flow::Cancel;
        }
        seismic::scrolled(host, event)
    }

    fn screen_key_pressed_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenKeyPressedPreEvent<'_>) -> Flow {
        if radial::key_pressed(host) == Flow::Cancel || matches!(tweaker::key_pressed(host, event), Flow::Cancel) {
            return Flow::Cancel;
        }
        if qio_viewer::key_pressed(host, event) == Flow::Cancel || sorter_filters::key_pressed(event) == Flow::Cancel || oredict_filter::key_pressed(event) == Flow::Cancel || freq_select::key_pressed(event) == Flow::Cancel || robit_screen::key_pressed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        text_input::key_pressed(host, event)
    }

    fn screen_char_typed_pre(&self, host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenCharTypedPreEvent<'_>) -> Flow {
        if tweaker::char_typed(host, event) == Flow::Cancel || robit_screen::char_typed(event) == Flow::Cancel {
            return Flow::Cancel;
        }
        text_input::char_typed(event)
    }

    fn tags_updated(&self, host: HostSide<'_>, _: &mut TagsUpdatedEvent) {
        match &host {
            HostSide::Server(h) => component_recipes::bind(&**h),
            HostSide::Client(h) => component_recipes::bind(&**h),
        }
        if let HostSide::Server(host) = host {
            assemblicator::recipes_changed();
            machines::load_recipes(host);
            chem_machines::load_recipes(host);
            farm_rules::load(&*host);
            evaporation::load_recipes(host);
        }
    }
}

/// Whether the mouse button now down was taken by a tab, a window or a list of ours.
static PRESS_TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A mouse press on a screen, before the game sees it.
fn pressed(host: &dyn mod_api::ClientHost, event: &mut mod_api::ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
    text_input::mouse_pressed(event.screen.mouse, event.button, event.modifiers);
    station::pressed(event);
    if machine_screen::clicked(host, event) == Flow::Cancel
        || sorter_filters::clicked(host, event) == Flow::Cancel
        || oredict_filter::clicked(host, event) == Flow::Cancel
        || freq_select::clicked(event) == Flow::Cancel
        || qio_viewer::clicked(host, event) == Flow::Cancel
        || tweaker::clicked(host, event) == Flow::Cancel
        || radial::clicked(host) == Flow::Cancel
        || units::clicked(host, event) == Flow::Cancel
        || robit_screen::clicked(host, event) == Flow::Cancel
        || security_tab::clicked(host, event) == Flow::Cancel
        || dropper::clicked(host, event) == Flow::Cancel
        || dictionary::clicked(host, event) == Flow::Cancel
    {
        return Flow::Cancel;
    }
    seismic::clicked(host, event)
}

#[cfg(test)]
mod mod_id_tests {
    /// Host calls keyed by the mod's id must use `MOD_ID`: `"mekanism"` there names another
    /// author's mod on the registry, so a setting, key or screen asked for under it reads nothing.
    #[test]
    fn mod_id_calls_use_mod_id() {
        let calls = [
            "setting", "set_setting", "consume_click", "is_down", "mod_key", "mod_input_glyph", "mod_screen_open",
            "mod_screen_open_over_menu", "mod_screen_close", "mod_screen_grab_pointer", "mod_screen_mouse_motion",
            "open_mod_settings", "touch_buttons", "panel_items", "panel_search", "panel_style", "claim_items",
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (n, line) in text.lines().enumerate() {
                if calls.iter().any(|c| line.contains(&format!(".{c}(\"mekanism\""))) {
                    bad.push(format!("{}:{}", path.display(), n + 1));
                }
                if line.contains("block_entity_type(") && line.contains("r.block_entity_type(\"") && !line.contains("r.block_entity_type(\"mekanism") {
                    bad.push(format!("{}:{} (bare block entity type: use crate::mek_id)", path.display(), n + 1));
                }
            }
        }
        assert!(bad.is_empty(), "use crate::MOD_ID / crate::mek_id at {bad:?}");
    }
}
