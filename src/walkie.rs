//! The walkie-talkie (Additions, `ItemWalkieTalkie`): sneak-use turns it on or off, the mode key
//! (sneak for back) steps its channel 1 to 8 while it is on, and its model shows the channel.
//! Mekanism carries voice over its own voice server, which is off unless a server turns it on
//! (`voice.enabled`, default false); Horizon has none, so the tooltip always says it is disabled,
//! as Mekanism's does by default.

use mod_api::{Compound, HostSide, InteractionResult, ItemStack, PlayerRef, Registrar, ServerHost, Tag, Text};

pub const ID: &str = "mekanismadditions:walkie_talkie";
pub const COMPONENT: &str = "mekanismadditions:walkie_data";
/// `MAX_CHANNEL`: channels run 1 to 8.
const MAX_CHANNEL: i32 = 9;

struct Data;
impl mod_api::Component for Data {
    type Value = (i32, bool);
    fn id(&self) -> &str {
        COMPONENT
    }
    fn decode(&self, value: &Tag) -> Option<(i32, bool)> {
        let Tag::Compound(c) = value else { return None };
        let channel = match c.get(&"channel".into()) {
            Some(Tag::Int(v)) => *v,
            _ => 1,
        };
        let running = matches!(c.get(&"running".into()), Some(Tag::Byte(1)));
        Some((channel.clamp(1, MAX_CHANNEL - 1), running))
    }
    fn encode(&self, (channel, running): (i32, bool)) -> Tag {
        let mut c = Compound::new();
        c.insert("channel".into(), Tag::Int(channel));
        c.insert("running".into(), Tag::Byte(i8::from(running)));
        Tag::Compound(c)
    }
}

pub(crate) fn data(stack: &ItemStack) -> (i32, bool) {
    stack.get(&Data).unwrap_or((1, false))
}

/// The channel after a step of `shift` (`Math.floorMod(channel + shift - 1, MAX_CHANNEL - 1) + 1`).
pub fn next_channel(channel: i32, shift: i32) -> i32 {
    (channel + shift - 1).rem_euclid(MAX_CHANNEL - 1) + 1
}

/// The mode key with the walkie-talkie in a hand: the next channel while it's on. True
/// when it was there.
pub fn change_mode(host: &mut dyn ServerHost, player: PlayerRef, step: crate::status_overlay::Step) -> bool {
    let Some(living) = host.living(player.entity()) else { return false };
    let Some(mut stack) = living.hand_item(&*host, step.hand) else { return false };
    if stack.item().id(&*host) != ID {
        return false;
    }
    let (channel, running) = data(&stack);
    if !running {
        return true;
    }
    let next = next_channel(channel, step.shift());
    if stack.set(&Data, (next, true)).is_ok() {
        let _ = living.set_hand_item(host, step.hand, Some(stack));
        crate::status_overlay::changed(host, player, step, &format!("{{\"translate\":\"walkie.mekanismadditions.channel.change\",\"with\":[\"{next}\"]}}"));
    }
    true
}

struct Walkie;

#[mod_api::horizon_part]
impl mod_api::ItemPart for Walkie {
    fn use_item(&self, host: HostSide<'_>, event: &mut mod_api::UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else { return None };
        let player = host.player(event.player)?;
        if player.entity().is_crouching(&*host) != Some(true) {
            return None;
        }
        let (channel, running) = data(event.stack);
        let mut stack = event.stack.clone();
        stack.set(&Data, (channel, !running)).ok()?;
        let living = host.living(player.entity())?;
        let _ = living.set_hand_item(host, event.hand, Some(stack));
        Some(InteractionResult::Success)
    }

    fn tooltip(&self, _: &dyn mod_api::ClientHost, event: &mut mod_api::TooltipEvent<'_>) {
        let (channel, running) = data(event.stack);
        // `EnumColor`'s bright green and red, dark aqua with a gray number, and dark red.
        let (key, color) = if running { ("boolean.mekanism.on_caps", 0xFF_75_FF_89) } else { ("boolean.mekanism.off_caps", 0xFF_FF_38_3C) };
        event.lines.push((Text::translate(key, vec![]), color));
        let number = crate::tooltips::styled(Text::literal(channel.to_string()), 0xCF_CF_CF);
        event.lines.push((Text::translate("walkie.mekanismadditions.channel", vec![number]), 0xFF_00_F3_D0));
        event.lines.push((Text::translate("walkie.mekanismadditions.disabled", vec![]), 0xFF_C9_07_1F));
    }
}

pub fn register(r: &mut dyn Registrar) {
    let key = r.item_key(ID);
    r.item_part(key, Walkie);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_wrap_one_to_eight() {
        assert_eq!(next_channel(1, 1), 2);
        assert_eq!(next_channel(8, 1), 1);
        assert_eq!(next_channel(1, -1), 8);
        assert_eq!(next_channel(4, -1), 3);
    }
}
