Title: `mod API: block entity data in the testing host (BlockEntityRef::data, merge_data)`

Paste everything below the line as the issue body.

---

🤖 Agent: drafted with Claude Code for the Mekanism port (https://github.com/thomasxd24/horizon-mekanism); checked against SDK 7ec3f5b and main 738a2172.

**What is missing.** The SDK's fake host (`mod_api::testing`) doesn't model a block entity's saved data. In a host test, these find nothing:
- `BlockEntityRef::data`, `merge_data` and `replace_data`;
- capability lookups that read them.

**What the mod does with it.** Mekanism's chemical tanks, tubes, generators, bins and the electric pump keep their state in the block entity's data (`chemicals`, `fluids`, `stored`, `energy`). The port can test only the pure functions behind them. Anything that moves contents between two block entities (a tube filling a tank, a hopper filling a bin, a bin keeping its count when broken) can only be checked by playing the game.

**Counterpart.** NeoForge's GameTest framework runs real levels, so block entity data works there.

**Sketch.** Let the testing host keep a `Compound` per placed block entity, so that:
- `data` returns it;
- `merge_data` and `replace_data` change it;
- `ModContainer`, `ModFluidTanks` and mod capability providers read it as the game does.

```rust
let mut host = TestHost::new();
let tank = host.place_block_entity([0, 64, 0], "mekanism:basic_chemical_tank");
tank.merge_data(&mut host, compound! { "chemicals": [...] });
assert_eq!(tank.data(&host).unwrap().get("chemicals"), Some(&expected));
```
