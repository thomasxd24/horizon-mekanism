# Play-test: round 5

Everything here is new and not played yet. It needs Horizon Nightly 2026-12-20 (c666da0) and the
mod from main (launcher: `mods update-github mekanism`, or the CI artifact `.hmod`). Use a
creative world; the security steps need a second player (a LAN friend, or a second launcher
account) who is not an operator.

## Security desk (~10 min)

1. Place a security desk and a personal chest. Right-click the desk: its screen opens (the second player gets "You don't have access.").
2. Click the name field, type the second player's name, press Enter: the name appears in the trusted list.
3. Set the chest to trusted with its own security tab. The second player can open it; a third, untrusted player can't.
4. Select the name in the list, click Remove: the second player can no longer open it.
5. In the desk, click the private button, then the "!" override button (turns green). The chest now acts private even though its own tab says otherwise; click "!" again to turn it off.
6. Put a personal chest item in the desk's bottom slot, take it out, place it: it is yours with the desk's mode. Put it in the top slot: it comes out public with no owner.
7. Restart the world: the trusted list and override are still there.

## Logistical sorter and transporter paint (~10 min)

1. Chest A, then a sorter facing away from it, then a line of basic transporters splitting to chest B and chest C.
2. Sneak-right-click the core of the transporters leading to B with a configurator until it says "Color bumped to: Red". Paint the C line blue the same way.
3. Open the sorter. Put cobblestone in the first filter slot and click the square under it until it is red; put dirt in the second, blue.
4. Fill chest A with cobblestone, dirt and sand. Cobblestone goes to B, dirt to C, sand stays in A.
5. Click "Eject" (green) and set the default colour square to none: sand now goes out too, along an unpainted transporter if there is one (painted lines refuse it).
6. "Single" on: items go one at a time.

## Quantum entangloporter (~10 min)

1. Place two entangloporters, one in the overworld and one in the Nether.
2. Open the first. Click the name field, type `base`, leave the button on Public, press Enter: "base (Public)" is listed and highlighted. Open the second and click "base" in its list.
3. With a configurator in item mode, sneak-right-click the first entangloporter's top face until it says Input; on the second, set a face to Output. In the second's side configuration tab, turn item ejecting on.
4. A hopper into the first one's top, a chest against the second one's output face: items arrive in the Nether chest.
5. Same with energy (energy mode: a powered cable or generator in, a machine out), a fluid (bucket of water through a pump or tank) and a chemical. The screen shows what the frequency holds.
6. Make a Private frequency with the second player watching: they don't see it in their list.
7. Save and quit, reload: the frequency and what it holds are still there.
8. Security desk check after the reload: the trusted list from the first section is still there (world data).

## Seismic vibrator and reader (~5 min)

1. Use a seismic reader anywhere: red "Unable to discover any vibrations" in chat.
2. Place a seismic vibrator, power it (energy cube or a battery in its slot). Its screen says Vibrating.
3. Stand in the same chunk and use the reader: a screen opens showing the blocks under you. Scroll down: the height number drops, the selected block's name and "Abundancy" change (count of that block in the column). The arrows do the same.
4. Escape closes it. The "Just Vibing" advancement unlocks.
5. Power a lever next to the vibrator: it stops, and the reader stops working a moment later.

## Formulaic assemblicator (~10 min)

1. Place a formulaic assemblicator, power it. Lay out a crafting table recipe (4 oak planks in a square) in the 3×3 grid. The check mark turns green.
2. Click "1" (Craft Single): a crafting table lands in the outputs, one plank goes from each grid slot.
3. Put a blank crafting formula in the top-left slot and click "E": its name becomes "Crafting Formula (Encoded)" and its tooltip lists "Oak Planks (4)".
4. Empty the grid ("↑" without a formula moves it to the inputs). Put a stack of oak planks in the inputs, the encoded formula back in its slot. Click "↓" (Fill Grid): four planks jump into place.
5. Click "M" to switch to Auto ("A"): every 2 s a crafting table is made until the planks run out. A hopper into the top feeding planks keeps it going.
6. Lay out a cake recipe (3 milk buckets, 2 sugar, an egg, 3 wheat) and craft it: the 3 empty buckets land in the outputs with the cake.
7. Sneak-right-click the formula in your hand: it's blank again.

## Electric bow and flamethrower (~8 min)

1. Charge an electric bow (energy cube slot or chargepad). With arrows, draw and shoot it: it shoots as a bow; its energy bar drops a little.
2. Hold it and press N: "Fire Mode: On" in the actionbar, the bow glints. Shots land burning.
3. Drain it (shoot until empty): it no longer draws.
4. Fill a flamethrower: right-click a chemical tank or electrolytic separator holding hydrogen with it.
5. Hold right-click facing a zombie: flame particles, the zombie takes damage and burns. The hydrogen bar drops.
6. N to Heat: aim at cobblestone, it turns to stone; at a dropped stack of raw iron, it becomes iron ingots.
7. N to Inferno: aim at grass: fire appears on it.

## Dictionary and network reader (~4 min)

1. Right-click an oak log with a dictionary: "Block Tag(s) found:" then lines like " - minecraft:logs".
2. Right-click a cow: "Entity Type Tag(s) found:" (or "No key.").
3. Look at water and right-click the air: fluid tags (" - minecraft:water").
4. Hold an iron ingot in the off hand, sneak-right-click: its item tags (" - c:ingots/iron" and others).
5. Lay 5 basic universal cables between an energy cube and a machine. Right-click a cable with a network reader: Transmitters: 5, Acceptors: 2, Buffer in J.
6. Right-click the machine: "Connected sides: [..]" under Energy.

## Portable QIO dashboard (~4 min)

1. Use the QIO setup from round 4 (drive array with a drive, frequency item in its slot, some items stored).
2. Hold a portable QIO dashboard, the same frequency item (same name) in the off hand, sneak-right-click: "Set Frequency" in the actionbar.
3. Right-click it: a chest screen titled Portable QIO Dashboard lists the stored items; the paper in the bottom row shows page, Items and Types.
4. Click cobblestone: a stack goes into your inventory, the count drops. Right-click: half a stack.
5. Click a stack in your own inventory (bottom part): it disappears into the frequency and shows in the list.
6. With over 45 types, the arrows turn pages.

## Walkie-talkie (~2 min)

1. Hover a walkie-talkie: tooltip "OFF", "Channel: 1", "Voice server disabled."
2. Sneak-right-click it: tooltip says "ON"; the model shows channel 1.
3. Press N: "Channel changed to: 2" and the model changes. Sneak+N goes back. At 8, N wraps to 1.

## Liquifier sides and upgrades, energy cube sides, tractor beam XP (~8 min)

1. Open a nutritional liquifier: two upgrade slots on the left edge, a side tab on the right. Put 2 speed upgrades in: the progress runs faster.
2. Side tab, Fluids: only the right face shows Output. Put a mechanical pipe on the right face: paste flows out on its own. A pipe on the left gets nothing.
3. Energy cube: configurator in energy mode, sneak-click its back face: it steps to Output (then Input/Output, None). A cable on that face now draws power out.
4. Click the front face to None: the cable on the front stops getting power.
5. Laser tractor beam: put an experience containment upgrade in the slot right of its screen. Dig coal ore with a laser through the beam: no orbs drop; an XP button appears top right; hover shows the XP, click it: your XP bar fills.

## Stabilizer removed by explosion (~3 min)

1. Power a dimensional stabilizer, pick a few chunks. `/forceload query` (or F3 chunk borders + walk away) shows them loaded.
2. Blow it up with TNT (or `/setblock ~ ~ ~ air` on it).
3. Next tick: the chunks are no longer force-loaded. Save, quit and reload: still not loaded.
4. Tractor beam with stored XP, `/setblock` it to air: XP orbs pop out where it stood.

## HDPE elytra (~2 min)

1. Wear an HDPE elytra (chest slot): Mekanism's wings show on your back.
2. Jump off something high and press jump in the air: you glide. Its durability drops while gliding.
