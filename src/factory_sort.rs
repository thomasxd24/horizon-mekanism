//! A factory's auto-sort (`TileEntityFactory.sorting`, toggled by `GuiSortingTab`): while it
//! is on, each tick spreads the input items evenly over the processes before they run
//! (`TileEntityFactory.sortInventory`), so one stack put into one input slot keeps every
//! process busy. Off by default; saved with the block entity as `sorting`, kept on the dropped
//! item (`keep.rs`) and through a tier installer (`installers.rs`), as Mekanism's sustained data
//! and upgrade data carry it. The configuration card does not copy it, as in Mekanism.
//!
//! [`sort`] is Mekanism's algorithm: inputs are grouped by item (with components); each group
//! claims empty processes while it holds enough for one more operation each (`addEmptySlotsAsTargets`),
//! only processes whose output slot is empty or takes what the item makes (`inputProducesOutput`);
//! then each group is split evenly over its processes in multiples of what its recipe takes an
//! operation (`distributeItems`, `getNeededInput`).
//!
//! Adapted: Mekanism asks a process's cached recipe first and sorts again only after a change;
//! the port keeps no recipe cache, so a group's recipe is the first one its processes find for
//! the item with their outputs (Mekanism's fallback lookup), and sorting runs every tick it is
//! on (an already even split comes out the same). Groups go in the order their first slot comes,
//! where Mekanism's hash map has none.

use crate::machine::Stack;
use mod_api::{ClientHost, Compound, DrawContext, Tag};

/// The block entity key (`SerializationConstants.SORTING`).
pub const KEY: &str = "sorting";
/// The menu button the tab sends (`PacketGuiInteract.AUTO_SORT_BUTTON`).
pub const BUTTON: i32 = 20_000;
/// `GuiSortingTab`: a left-side `GuiInsetElement` at (-26, 62), 35 tall, with an 18 × 18 button.
pub const TAB: [f32; 4] = [-26.0, 62.0, 26.0, 35.0];

/// Whether `nbt` has sorting on (`DEFAULT_SORTING` is off).
pub fn is_on(nbt: &Compound) -> bool {
    match nbt.get(&KEY.into()) {
        Some(Tag::Byte(v)) => *v != 0,
        Some(Tag::Int(v)) => *v != 0,
        _ => false,
    }
}

pub fn set(nbt: &mut Compound, on: bool) {
    nbt.insert(KEY.into(), Tag::Byte(i8::from(on)));
}

/// A menu button press on a factory: the sorting tab flips it (`toggleSorting`).
pub fn press(nbt: &mut Compound, id: i32) -> bool {
    if id != BUTTON {
        return false;
    }
    let on = is_on(nbt);
    set(nbt, !on);
    true
}

/// What sorting asks of a factory's recipes about one process.
pub trait Lookup<S> {
    /// How many of `item` an operation takes (`getNeededInput`) in the recipe process `p` would
    /// run on it with its outputs as they are (`getRecipeForInput`), or `None` without one.
    fn needed(&self, items: &[Option<S>], p: usize, item: &S) -> Option<u32>;
    /// `inputProducesOutput`: process `p`'s output slot is empty, or `item` has a recipe whose
    /// outputs stack onto what its output slots hold.
    fn produces_output(&self, items: &[Option<S>], p: usize, item: &S) -> bool;
    /// The item's stack size.
    fn max_stack(&self, item: &S) -> u32;
}

/// `RecipeProcessInfo`: one item type, the processes it is spread over and how many there are.
struct Group<S> {
    item: S,
    processes: Vec<usize>,
    total: u64,
    min: Option<u64>,
}

impl<S: Stack> Group<S> {
    /// `getMinPerSlot`: what the group's recipe takes an operation, at least one.
    fn min_per_slot(&mut self, items: &[Option<S>], lookup: &impl Lookup<S>) -> u64 {
        if let Some(m) = self.min {
            return m;
        }
        let needed = self.processes.iter().find_map(|&p| lookup.needed(items, p, &self.item)).unwrap_or(1);
        let m = u64::from(needed.max(1));
        self.min = Some(m);
        m
    }
}

/// `sortInventory` over the processes' input slots `inputs` (process `p` reads `inputs[p]`).
pub fn sort<S: Stack>(items: &mut [Option<S>], inputs: &[usize], lookup: &impl Lookup<S>) {
    let mut groups: Vec<Group<S>> = Vec::new();
    let mut empty: Vec<usize> = Vec::new();
    for (p, &slot) in inputs.iter().enumerate() {
        match &items[slot] {
            None => empty.push(p),
            Some(stack) => match groups.iter_mut().find(|g| g.item.stacks_with(stack)) {
                Some(g) => {
                    g.processes.push(p);
                    g.total += u64::from(stack.count());
                }
                None => groups.push(Group { item: stack.clone(), processes: vec![p], total: u64::from(stack.count()), min: None }),
            },
        }
    }
    if groups.is_empty() {
        return;
    }
    if !empty.is_empty() {
        add_empty_targets(&mut groups, &mut empty, items, lookup);
    }
    distribute(&mut groups, items, inputs, lookup);
}

/// `addEmptySlotsAsTargets`: a group takes empty processes while it has enough for one more
/// operation each; the rest stay empty.
fn add_empty_targets<S: Stack>(groups: &mut [Group<S>], empty: &mut Vec<usize>, items: &[Option<S>], lookup: &impl Lookup<S>) {
    for g in groups.iter_mut() {
        let min = g.min_per_slot(items, lookup);
        let max_slots = g.total / min;
        if max_slots <= 1 {
            continue;
        }
        let count = g.processes.len() as u64;
        if max_slots <= count {
            continue;
        }
        let to_add = max_slots - count;
        let mut added = 0;
        let mut i = 0;
        while i < empty.len() {
            let p = empty[i];
            if lookup.produces_output(items, p, &g.item) {
                g.processes.push(p);
                empty.remove(i);
                added += 1;
                if added >= to_add {
                    break;
                }
            } else {
                i += 1;
            }
        }
        if empty.is_empty() {
            break;
        }
    }
}

/// `distributeItems`: the same amount in each of a group's processes, in multiples of what an
/// operation takes, the remainder going to the first ones.
fn distribute<S: Stack>(groups: &mut [Group<S>], items: &mut [Option<S>], inputs: &[usize], lookup: &impl Lookup<S>) {
    for g in groups.iter_mut() {
        let count = g.processes.len() as u64;
        if count == 1 {
            continue;
        }
        let max = u64::from(lookup.max_stack(&g.item));
        let mut per_slot = g.total / count;
        if per_slot == max {
            continue;
        }
        let mut remainder = g.total % count;
        let mut min = g.min_per_slot(items, lookup);
        if min > 1 {
            let excess = per_slot % min;
            if excess > 0 {
                per_slot -= excess;
                remainder += excess * count;
            }
            if per_slot + min > max {
                min = max - per_slot;
            }
        }
        for &p in &g.processes {
            let mut size = per_slot;
            if remainder > 0 {
                if remainder > min {
                    size += min;
                    remainder -= min;
                } else {
                    size += remainder;
                    remainder = 0;
                }
            }
            items[inputs[p]] = (size > 0).then(|| g.item.with_count(size as u32));
        }
    }
}

// ---- the tab ---------------------------------------------------------------------------------

/// The tab's button (`GuiInsetElement`: border 4, one pixel further out), where it takes clicks
/// and shows its tooltip.
fn button() -> [f32; 4] {
    crate::gui::tab_button(TAB, true)
}

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

/// A press on the tab's button sends [`BUTTON`].
pub fn click(at: [f32; 2]) -> Option<i32> {
    inside(at, button()).then_some(BUTTON)
}

/// `GuiSortingTab`'s tooltip, `MekanismLang.AUTO_SORT`.
pub fn tooltip(host: &dyn ClientHost, at: [f32; 2]) -> Option<String> {
    inside(at, button()).then(|| host.translate("auto.mekanism.sort").unwrap_or_else(|| "Auto-sort".to_owned()))
}

/// Draws the tab: the holder (`TAB_FACTORY_SORT`, white in `gui_objects.png`), the
/// `button/sorting` icon, and on or off under it (`OnOff`, centred at y 24).
pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2], on: bool) {
    let [ox, oy] = origin;
    let rect = [ox + TAB[0], oy + TAB[1], TAB[2], TAB[3]];
    crate::gui::side_tab(draw, rect, true, crate::gui::tab_color::PLAIN, "mekanism:button/sorting");
    let key = if on { "boolean.mekanism.on" } else { "boolean.mekanism.off" };
    let text = host.translate(key).unwrap_or_else(|| if on { "on" } else { "off" }.to_owned());
    let w = draw.text_width(&text);
    draw.text(&text, [rect[0] + (rect[2] - w) / 2.0, rect[1] + 24.0], crate::gui::TEXT, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An item and a count; items whose name starts with "2x" take two an operation, and an
    /// output slot holding "blocked" takes nothing.
    #[derive(Clone, Debug, PartialEq)]
    struct S(&'static str, u32);
    impl Stack for S {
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

    /// Process `p` has its input at `p` and its output at `n + p`.
    struct Fake {
        n: usize,
    }
    impl Lookup<S> for Fake {
        fn needed(&self, items: &[Option<S>], p: usize, item: &S) -> Option<u32> {
            self.produces_output(items, p, item).then_some(if item.0.starts_with("2x") { 2 } else { 1 })
        }
        fn produces_output(&self, items: &[Option<S>], p: usize, _: &S) -> bool {
            items[self.n + p].as_ref().is_none_or(|o| o.0 != "blocked")
        }
        fn max_stack(&self, _: &S) -> u32 {
            64
        }
    }

    fn run(inputs: Vec<Option<S>>, outputs: Vec<Option<S>>) -> Vec<u32> {
        let n = inputs.len();
        let mut items: Vec<Option<S>> = inputs.into_iter().chain(outputs).collect();
        let slots: Vec<usize> = (0..n).collect();
        sort(&mut items, &slots, &Fake { n });
        items[..n].iter().map(|s| s.as_ref().map_or(0, |s| s.1)).collect()
    }

    fn one_stack(processes: usize, slot: usize, count: u32) -> Vec<u32> {
        let mut inputs = vec![None; processes];
        inputs[slot] = Some(S("ore", count));
        run(inputs, vec![None; processes])
    }

    #[test]
    fn eight_ores_in_slot_one_spread_over_a_basic_factory() {
        // The group's own slot comes first, then the empty ones it claims.
        assert_eq!(one_stack(3, 1, 8), [3, 3, 2]);
    }

    #[test]
    fn every_tier_spreads_one_stack() {
        for (tier, n) in crate::factories::TIERS {
            let got = one_stack(n, 0, 64);
            assert_eq!(got.iter().sum::<u32>(), 64, "{tier}");
            let (lo, hi) = (got.iter().min().unwrap(), got.iter().max().unwrap());
            assert!(hi - lo <= 1, "{tier}: {got:?}");
        }
        assert_eq!(one_stack(5, 2, 12), [3, 2, 3, 2, 2]);
        assert_eq!(one_stack(7, 6, 7), [1; 7]);
        assert_eq!(one_stack(9, 4, 64), [7, 7, 7, 7, 8, 7, 7, 7, 7]);
    }

    #[test]
    fn a_single_item_stays_put() {
        assert_eq!(one_stack(3, 2, 1), [0, 0, 1]);
    }

    #[test]
    fn a_sorted_split_comes_out_the_same() {
        let once = one_stack(5, 0, 23);
        let again = run(once.iter().map(|&c| (c > 0).then_some(S("ore", c))).collect(), vec![None; 5]);
        assert_eq!(once, again);
    }

    #[test]
    fn recipes_taking_two_get_pairs() {
        let got = run(vec![Some(S("2x", 9)), None, None], vec![None; 3]);
        // 9 is four operations over three processes: two each, the remainder in pairs from the
        // first process while it lasts (Mekanism's split, the odd one included).
        assert_eq!(got, [4, 3, 2]);
        assert!(run(vec![Some(S("2x", 3)), None, None], vec![None; 3]) == [3, 0, 0], "not enough for two operations");
    }

    #[test]
    fn a_process_whose_output_cannot_take_it_is_skipped() {
        let got = run(vec![Some(S("ore", 9)), None, None], vec![None, Some(S("blocked", 1)), None]);
        assert_eq!(got, [5, 0, 4]);
    }

    #[test]
    fn two_items_share_the_empty_processes() {
        let got = run(vec![Some(S("ore", 4)), Some(S("coal", 6)), None, None, None], vec![None; 5]);
        // Ore comes first and could fill four processes: it claims all three empty ones, so
        // coal has none left and stays put.
        assert_eq!(got, [1, 6, 1, 1, 1]);
        let got = run(vec![Some(S("ore", 2)), Some(S("coal", 6)), None, None, None], vec![None; 5]);
        assert_eq!(got, [1, 2, 1, 2, 2]);
    }

    #[test]
    fn full_stacks_are_left_alone() {
        assert_eq!(run(vec![Some(S("ore", 64)), Some(S("ore", 64))], vec![None; 2]), [64, 64]);
    }

    #[test]
    fn the_button_toggles_and_the_flag_reads_back() {
        let mut nbt = Compound::new();
        assert!(!is_on(&nbt), "off by default");
        assert!(press(&mut nbt, BUTTON));
        assert!(is_on(&nbt));
        assert!(!press(&mut nbt, crate::sides::button::NOTHING));
        assert!(press(&mut nbt, BUTTON));
        assert!(!is_on(&nbt));
    }

    #[test]
    fn the_tab_sits_left_under_the_side_tabs() {
        // `GuiInsetElement`: the button 4 in and one further out, 18 × 18.
        assert_eq!(button(), [-21.0, 66.0, 18.0, 18.0]);
        assert_eq!(click([-20.0, 70.0]), Some(BUTTON));
        assert_eq!(click([-20.0, 90.0]), None, "the on/off label is not the button");
        assert_eq!(click([10.0, 70.0]), None);
        let energy = crate::machine_screen::ENERGY_TAB;
        assert!(TAB[1] + TAB[3] <= energy[1], "above the energy tab");
    }
}
