//! The client's prediction of a right-click on a block whose use only the server answers.
//!
//! The machines copy `minecraft:iron_block` and open their menu from a server-only Part
//! (`OpenMenu.use_without_item`). On the client nothing answers the block's use, so the client
//! went on to the held item and predicted its placement: a held block flashed into place and the
//! server took it back. A vanilla container's block answers `SUCCESS` on the client too
//! (`ChestBlock.useWithoutItem`); this does the same from the global `use_item_on_block` hook, in
//! the `Block` phase, which the engine reaches only after vanilla's sneak rule let the block be used.

use std::sync::RwLock;

use mod_api::{BlockKey, Flow, Hand, Host, HostSide, InteractionResult, UseItemOnBlockEvent, UsePhase};

/// How the server answers a click on a block, as far as the client must copy it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// The main hand opens a screen (`useWithoutItem` reached through `TryWithEmptyHand`).
    Opens,
    /// A held stack goes into a bin through its front, from either hand.
    BinFront,
}

static BLOCKS: RwLock<Vec<(BlockKey, Answer)>> = RwLock::new(Vec::new());

fn add(block: BlockKey, answer: Answer) {
    let mut blocks = BLOCKS.write().unwrap();
    if !blocks.contains(&(block, answer)) {
        blocks.push((block, answer));
    }
}

/// `block`'s use opens a screen on the server for the main hand, whatever it holds.
pub(crate) fn opens_on_use(block: BlockKey) {
    add(block, Answer::Opens);
}

/// `block` is a bin: a held stack clicked on its front goes in.
pub(crate) fn bin(block: BlockKey) {
    add(block, Answer::BinFront);
}

/// Attaches `OpenMenu` to `block` and tells the client its use opens the menu.
pub(crate) fn open_menu(r: &mut dyn mod_api::Registrar, block: BlockKey) {
    r.block_part(block, crate::machines::OpenMenu);
    opens_on_use(block);
}

fn answer_of(block: BlockKey) -> Option<Answer> {
    BLOCKS.read().unwrap().iter().find(|(b, _)| *b == block).map(|(_, a)| *a)
}

/// The global hook: on the client, a click whose use the server answers with a success ends
/// here with `Success` (the hand swings, the held block is not predicted into place).
pub(crate) fn use_item_on_block(host: HostSide<'_>, event: &mut UseItemOnBlockEvent<'_>) -> Flow {
    let HostSide::Client(host) = host else { return Flow::Continue };
    if event.phase != UsePhase::Block {
        return Flow::Continue;
    }
    let host: &dyn Host = &*host;
    let click = event.click;
    let Some(level) = host.level(host.dimension()) else { return Flow::Continue };
    let Some(state) = level.block_state(host, click.pos) else { return Flow::Continue };
    let takes = match answer_of(state.block()) {
        Some(Answer::Opens) => click.hand == Hand::Main,
        Some(Answer::BinFront) => {
            click.stack.is_some_and(|s| !crate::installers::is_installer(s.item())) && crate::bins::is_front(host, click.pos, click.hit.face)
        }
        None => false,
    };
    if !takes {
        return Flow::Continue;
    }
    *event.cancellation_result = InteractionResult::Success;
    Flow::Cancel
}
