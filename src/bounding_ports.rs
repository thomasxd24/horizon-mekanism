//! What a machine offers through its bounding blocks (`TileEntityBoundingBlock.proxyCapability`,
//! `IBoundingBlock`, `IOffsetCapability`).
//!
//! `IBoundingBlock.isOffsetCapabilityDisabled` is true unless a machine overrides it, and only the
//! digital miner does: the wind and advanced solar generators, the centrifuge, the modification
//! station and the others offer nothing through theirs. The miner opens
//! - items on two ports: the top of the block above it (put in) and the back of the upper back
//!   block (take out), `notItemPort`;
//! - energy on three: its own bottom and the outer faces of the blocks left and right of it,
//!   `notEnergyPort`;
//! - its comparator level on the back item port and the two side blocks,
//!   `getBoundingComparatorSignal`.
//!
//! It has no fluid, chemical or heat, so those answer nothing anywhere. The miner's own block
//! gives no items (`itemHandlerManager` is only reached through the ports).

use crate::bounding::{BOUNDING, main_in};
use mod_api::{
    BlockSide, Direction, ENERGY, EnergyHandler, ITEMS, ItemResource, LevelHost, LevelRef, NeighbourUpdate, Registrar, ResourceHandler, ServerHost, Transaction,
};

const MINER: &str = "mekanism:digital_miner";

/// What a face of a bounding block opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    /// Replacement blocks in (`RelativeSide.TOP`, the only side that inserts).
    ItemsIn,
    /// Mined items out (`RelativeSide.BACK`, the only side that extracts).
    ItemsOut,
    Energy,
}

fn step(facing: Direction) -> [i32; 3] {
    crate::transfer::offset([0, 0, 0], facing)
}

/// The miner's port on face `side` of its bounding block at `offset`, the miner facing `facing`
/// (`notItemPort`, `notEnergyPort`; the miner's own bottom isn't a bounding block's).
pub fn miner_port(facing: Direction, offset: [i32; 3], side: Direction) -> Option<Port> {
    let back = facing.opposite();
    let [bx, _, bz] = step(back);
    if offset == [0, 1, 0] {
        return (side == Direction::Up).then_some(Port::ItemsIn);
    }
    if offset == [bx, 1, bz] {
        return (side == back).then_some(Port::ItemsOut);
    }
    // Left and right: the horizontal faces that are neither front nor back.
    let sideways = !matches!(side, Direction::Up | Direction::Down) && side != facing && side != back;
    (sideways && offset == step(side)).then_some(Port::Energy)
}

/// The offsets whose bounding blocks give the miner's comparator level.
pub fn comparator_offsets(facing: Direction) -> [[i32; 3]; 3] {
    let [bx, _, bz] = step(facing.opposite());
    // A quarter turn; which one is left doesn't matter, both sides are listed.
    let [x, _, z] = step(facing);
    [[bx, 1, bz], [z, 0, x], [-z, 0, -x]]
}

/// The miner a bounding block belongs to, and where the block is from it.
fn miner_of(level: &dyn LevelHost, pos: [i32; 3]) -> Option<([i32; 3], [i32; 3], Direction)> {
    let main = main_in(level, pos)?;
    let state = level.block_state(main)?;
    if level.state_block(state) != Some(MINER) {
        return None;
    }
    let facing = crate::transfer::direction(level.state_property(state, "facing").unwrap_or("north"))?;
    Some((main, [pos[0] - main[0], pos[1] - main[1], pos[2] - main[2]], facing))
}

fn port_at(level: &dyn LevelHost, pos: [i32; 3], side: Option<Direction>) -> Option<([i32; 3], Port)> {
    let (main, offset, facing) = miner_of(level, pos)?;
    Some((main, miner_port(facing, offset, side?)?))
}

/// The miner's slots through an item port.
struct Items {
    level: LevelRef,
    main: [i32; 3],
    out: bool,
}

impl Items {
    fn game(&self, host: &mut dyn ServerHost) -> Option<mod_api::Capability<dyn ResourceHandler<ItemResource>>> {
        self.level.capability(host, &ITEMS, self.main, None)
    }

    /// `isReplaceTarget`: such stacks go in and don't come out, all others the reverse.
    fn replaces(&self, host: &mut dyn ServerHost, resource: &ItemResource) -> bool {
        let Some(data) = host.block_entity(self.level, self.main).and_then(|be| be.data(&*host)) else { return false };
        let Some(stack) = resource.to_stack(1) else { return false };
        crate::miner::is_replace_target(&data, &stack.item().id(&*host))
    }
}

impl ResourceHandler<ItemResource> for Items {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        crate::miner::MAIN_SLOTS
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        self.game(host)?.resource(host, index)
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.game(host).map_or(0, |h| h.amount(host, index))
    }
    fn capacity(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> u32 {
        self.game(host).map_or(0, |h| h.capacity(host, index, resource))
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> bool {
        index < crate::miner::MAIN_SLOTS && self.replaces(host, resource)
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &ItemResource, amount: u32) -> u32 {
        if self.out || index >= crate::miner::MAIN_SLOTS || !self.replaces(host, resource) {
            return 0;
        }
        self.game(host).map_or(0, |h| h.insert(host, tx, index, resource, amount))
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, index: usize, resource: &ItemResource, amount: u32) -> u32 {
        if !self.out || index >= crate::miner::MAIN_SLOTS || self.replaces(host, resource) {
            return 0;
        }
        self.game(host).map_or(0, |h| h.extract(host, tx, index, resource, amount))
    }
}

/// The miner's buffer through a side port, reached as its own bottom port reaches it.
struct Energy {
    level: LevelRef,
    main: [i32; 3],
}

impl Energy {
    fn game(&self, host: &mut dyn ServerHost) -> Option<mod_api::Capability<dyn EnergyHandler>> {
        self.level.capability(host, &ENERGY, self.main, Some(Direction::Down))
    }
}

impl EnergyHandler for Energy {
    fn amount(&self, host: &mut dyn ServerHost) -> u32 {
        self.game(host).map_or(0, |e| e.amount(host))
    }
    fn capacity(&self, host: &mut dyn ServerHost) -> u32 {
        self.game(host).map_or(0, |e| e.capacity(host))
    }
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u32) -> u32 {
        self.game(host).map_or(0, |e| e.insert(host, tx, amount))
    }
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, amount: u32) -> u32 {
        self.game(host).map_or(0, |e| e.extract(host, tx, amount))
    }
}

/// The comparator level the bounding block at `pos` gives (`BlockBounding.getAnalogOutputSignal`).
pub fn comparator_level(level: &dyn LevelHost, dimension: &str, pos: [i32; 3]) -> i32 {
    let Some((main, offset, facing)) = miner_of(level, pos) else { return 0 };
    if !comparator_offsets(facing).contains(&offset) {
        return 0;
    }
    crate::comparator::level_at(level, dimension, main).into()
}

/// The comparators on the ports of the miner at `main` read again (`notifyComparatorChange`).
pub fn notify_comparators(host: &mut dyn ServerHost, level: LevelRef, main: [i32; 3]) {
    let facing = level.block_property(&*host, main, "facing").and_then(|f| crate::transfer::direction(&f)).unwrap_or(Direction::North);
    for o in comparator_offsets(facing) {
        let pos = [main[0] + o[0], main[1] + o[1], main[2] + o[2]];
        if let Some(state) = level.block_state(&*host, pos) {
            let _ = level.update_neighbors(host, pos, state, NeighbourUpdate::OutputSignal);
        }
    }
}

pub fn register(r: &mut dyn Registrar) {
    let block = r.block_key(BOUNDING);
    r.block_capability_offer(&ITEMS, &block, |level, pos, side, _, _, offer| {
        if let Some((main, port @ (Port::ItemsIn | Port::ItemsOut))) = port_at(level, pos, side) {
            offer.offer(move |_, at: BlockSide| Box::new(Items { level: at.level, main, out: port == Port::ItemsOut }) as Box<dyn ResourceHandler<ItemResource>>);
        }
    });
    r.block_capability_offer(&ENERGY, &block, |level, pos, side, _, _, offer| {
        if let Some((main, Port::Energy)) = port_at(level, pos, side) {
            offer.offer(move |_, at: BlockSide| Box::new(Energy { level: at.level, main }) as Box<dyn EnergyHandler>);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bounding::{Footprint, offsets};

    #[test]
    fn the_miner_opens_mekanisms_ports_and_no_other_face() {
        for (name, facing) in [("north", Direction::North), ("south", Direction::South), ("east", Direction::East), ("west", Direction::West)] {
            let mut open = Vec::new();
            for o in offsets(Footprint::Miner, name) {
                for side in Direction::ALL {
                    if let Some(port) = miner_port(facing, o, side) {
                        // Every port faces out of the footprint.
                        let out = crate::transfer::offset(o, side);
                        assert!(!offsets(Footprint::Miner, name).contains(&out), "{name} {o:?} {side:?}");
                        open.push(port);
                    }
                }
            }
            open.sort_by_key(|p| *p as u8);
            assert_eq!(open, [Port::ItemsIn, Port::ItemsOut, Port::Energy, Port::Energy], "{name}");
        }
        // Facing north: items out of the upper south block's south face, power east and west.
        assert_eq!(miner_port(Direction::North, [0, 1, 0], Direction::Up), Some(Port::ItemsIn));
        assert_eq!(miner_port(Direction::North, [0, 1, 1], Direction::South), Some(Port::ItemsOut));
        assert_eq!(miner_port(Direction::North, [0, 1, 1], Direction::Up), None);
        assert_eq!(miner_port(Direction::North, [1, 0, 0], Direction::East), Some(Port::Energy));
        assert_eq!(miner_port(Direction::North, [-1, 0, 0], Direction::West), Some(Port::Energy));
        assert_eq!(miner_port(Direction::North, [0, 0, -1], Direction::North), None);
    }

    #[test]
    fn comparators_read_the_back_port_and_both_sides() {
        assert_eq!(comparator_offsets(Direction::North), [[0, 1, 1], [-1, 0, 0], [1, 0, 0]]);
        let east = comparator_offsets(Direction::East);
        assert!(east.contains(&[-1, 1, 0]) && east.contains(&[0, 0, 1]) && east.contains(&[0, 0, -1]));
    }
}
