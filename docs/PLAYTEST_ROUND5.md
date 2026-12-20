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
