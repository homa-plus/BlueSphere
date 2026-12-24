# Upgrading worlds of Minecraft 1.12 to 1.19

Worlds last saved by Minecraft 1.12 to 1.19 (data versions 1139 to 3462) are upgraded by the
server itself, without Java: once, at startup, before anything of the world is read. The result
is the world Vanilla's data fixers make of it. Worlds from 1.20 on keep the path they had
(records are upgraded when they load, `soulshale-datafix`); this page is about the older ones.

The switch is `storage.upgrade-old-worlds` (on by default). While it is off, or for anything
the upgrade cannot convert safely, the world is refused at startup with a message that says
what and where (world, dimension, chunk positions), and nothing is changed.

## Two stages

```mermaid
flowchart LR
    old["1.12–1.19 record<br/>(DataVersion 1139–3462)"] -->|"soulshale-datafix::pre120<br/>Vanilla's fixes 1139 → 3463"| v120["1.20 record<br/>(DataVersion 3463)"]
    v120 -->|"soulshale-datafix (existing)<br/>fixes 3463 → current"| cur["current record"]
```

1. **`pre120`** (module of `soulshale-datafix`) turns a record of any version from 1139 on into
   exactly the record Vanilla's fixers make of it at data version 3463 (1.20). It runs every
   fix of Vanilla's fixer list between those versions that changes world data, in Vanilla's
   order.
2. The record then has data version 3463 and takes the existing path (`upgrade_chunk`,
   `upgrade_entity_chunk`, `upgrade_level`, ...), which is unchanged.

Vanilla's `DataFixerUpper` applies each fix to the whole record before the next one, so
running all fixes below 3463 and then all fixes from 3463 on is exactly Vanilla's result. The
boundary keeps the old fixes out of the code everybody else works on: nothing of 1.20 and later
has to accept pre-1.20 formats.

Inside `pre120` the same walker scheme as in the rest of the crate is used: every kind of object
(chunk, entity, block entity, item stack, block state, text) has one walker that runs the
object's own fixes of every version step that is newer than the record, then walks its nested
objects at their 1.20 places with the same starting version. Nested objects are only walked
where Vanilla's schema of that version declares them (`datafix/schemas/V*.java`). A fix that
reads nested data (the flattening reads block entities to find bed colours, flower pot
contents, note block pitches) reads it in the format of its own version: between 1.12 and 1.20
no fix changes such data before the fix that reads it, which is checked per fix.

Chunk, entity and POI records from before 1.20 that a newer world still holds take the same two
stages when they load (`soulshale-storage/src/old_chunks.rs`), on the compute pool, and are saved
again in the current version. What cannot be converted safely fails with `TooOldRecord`: the chunk
stays unloaded and none of its records is written. The switch covers the chunk record; entity and
POI records follow their chunk, since Vanilla leaves old ones beside a newer chunk.

Other single records take the same two stages when they are read, whatever the version of their world:
structure files (`upgrade_structure_template`; also from data packs, `generated/` and plugins),
player data and saved data that was not written again since an older version. The fixes for them
reach back to data version 165, before Minecraft 1.9 (`early.rs`). A structure file without a
data version counts as 500, like in Vanilla. For anything older the block states are still
upgraded, and the log names the file, because items and entities in it may be missing.

Records plugins keep in files of their own take them too (`record.rs`: `upgrade_record`,
`upgrade_biome`; `soulshale-storage/src/upgrade.rs`: `upgrade_state`; in the plugin API
`data.upgrade_nbt`, `data.upgrade_biome`, `blocks.upgrade_state`). They go through the same walkers
as the records of a chunk, but may come from a player, so more is checked:

- Size (2 MiB), memory (32 MiB) and depth (512) on the way in, depth on the way out, alike for every
  data version.
- Every fix takes linear time in the size of its record. `Compound` is a list: a fix that looks up
  or removes one entry per entry builds a map or a new compound (`Compound::from_entries`)
  instead, and moves a nested value rather than copying it on every level.
- Vanilla leaves some old fields next to the new ones (`Trident`, `ArmorItems`, ...). Nested in each
  other they multiply what is in them; `COPIED` in `record.rs` lists them, and a record whose copies
  would take more than 32 MiB is refused before any fix runs. **A new fix that leaves a copy
  behind belongs into that list.**

`tests/records.rs` holds a hostile record for each of these, the fuzz target `record_upgrade` looks
for more, and the benchmark `upgrade` of the crate measures common and worst records.

## Module layout

| Module (`soulshale-datafix/src/pre120/`) | Contents |
|---|---|
| `mod.rs` | Entry points, the version steps (`STEPS`), `Refusal`. |
| `chunk.rs` | Chunk record steps: proto chunks (1466), heightmaps (1484), statuses (1905, 1911, 3450), light (1961, 3077, 3451), biomes to 3D (2202) and to paletted sections (2832), bit storage alignment (2527), height and below-zero retrogen (2832), tick lists (2841), the field renames out of `Level` (2842), structures (1488, 1492, 1920, 2211, 2701, 2970), blending (3108); POI sections (`poi.rs`: 1946, 2209, 2218, 3097). |
| `flatten.rs` | The 1.13 flattening of chunk sections (1451): numeric block ids with metadata to block state palettes, including the states Vanilla took from block entities (beds, banners, flower pots, note blocks, skulls, doors, double plants, chests, redstone). Uses the extracted `BlockStateData` table. |
| `block.rs` | Block states and block names: renames of every version step, state flattening of named states (falling blocks, endermen, minecart display blocks, structure templates), leaves distance (1496), wall properties (2502), redstone wire connections (2529). |
| `block_entity.rs` | Block entities: ids, trapped chests (1624), keep packed (1500), jukebox records, banners, beds, custom names to components (1458), signs, jigsaws, UUIDs (2514), spawners (2831), sign sides (3439), and their nested items and entities. |
| `entity.rs` | Entities: renames and splits (1483, 1486, 1510, 1904, 2509, ...), item frame and painting directions, custom names (1458), villager data (1918), UUIDs (2514), projectile owners (2501), attributes (2523), variants (3086+), and their nested items, passengers and block states. |
| `item.rs` | Item stacks: the item flattening (1451, ids with damage values to flattened ids, extracted tables), enchantment names (1494), map ids (1451), spawn eggs, lore and names to components (1458, 1803), UUIDs (2514), renames of every step, and nested block entities, entities and items. |
| `early.rs` | The fixes of 1.10 to 1.12 (502 to 1125) for entities, block entities and items: old ids, zombie, skeleton, guardian and horse splits, banner, bed and shulker box colours. |
| `text.rs` | Text of 1.12 to 1.19: plain strings to JSON components, sign lines, book pages. |
| `level.rs` | `level.dat` (`Data`): generator options (1506), world generation settings (2550+), UUIDs, dimension ids; refuses customized worlds like Vanilla. |
| `saved_data.rs` | Saved data (`data/*.dat`: maps, raids, scoreboard, structure features). |
| `structures.rs` | `LegacyStructureFileFix` (the file fix of 1493): worlds before 1.13 kept their structures in `data/<Structure>.dat`; they move into the chunks of their starts and the chunks around them. |

Large tables Vanilla keeps in its fixer classes (`BlockStateData`, the item flattening maps,
`ItemIdFix`, `EntityBlockStateFix`) are not copied into the repository: the extractor reads
them from the pinned server jar like the rest of the Vanilla data, and `soulshale-data`
generates them into `soulshale_data::datafix`. Short rename lists stay in the code, as in the
rest of the crate.

## Driver (`soulshale-storage::old_world`)

The upgrade runs at startup in `soulshale-server` right before the file fixes of 26.1
(`world_fix`), only for a world whose `level.dat` says 1139 ≤ `DataVersion` < 3463.

```mermaid
flowchart TD
    start["level.dat DataVersion 1139–3462"] --> sw{"storage.upgrade-old-worlds?"}
    sw -->|off| refuse["refuse: nothing changed"]
    sw -->|on| stage["stage: every file into &lt;folder&gt;.upgrading/<br/>chunk by chunk, original only read"]
    stage --> ok{"anything refused?"}
    ok -->|yes| clean["delete the staging folders;<br/>refuse with every position"] 
    ok -->|no| swap["rename &lt;folder&gt; → &lt;folder&gt;-before-upgrade-&lt;version&gt;<br/>rename &lt;folder&gt;.upgrading → &lt;folder&gt;"]
    swap --> next["file fixes of 26.1, then the normal start"]
```

- **Original never changed.** The upgrade reads the world folder and writes a complete upgraded
  copy next to it (`<level>.upgrading/`, and the `_nether`/`_the_end` folders of Spigot
  worlds). Only when every record converted, the original folder is renamed into
  `<level>-before-upgrade-<data version>/` (the backup: byte for byte the old world) and the copy
  takes its name. A start that stopped between the renames finishes them (a marker file in the
  copy says it is complete); a start that stopped while staging begins the staging again.
- **Refused, never guessed.** A record is refused when it does not have the form of its version:
  data version older than 1139 or newer than the server, damaged NBT, a section without the
  arrays of its format, a block id or metadata `BlockStateData` does not know (a modded
  world), a customized world (Vanilla refuses those too). Every upgraded chunk is also decoded
  by the chunk codec; a block state the server does not know is refused there. All refusals of
  the world are collected (positions, reason) and reported together.
- **Streaming, low RAM.** One region file is open at a time for reading and one for writing; one
  chunk record is in memory at a time. Regions are processed by a small worker pool sized from
  the cores the server may use.
- **What is upgraded.** Region, entity (1.17+) and POI (1.14+) files of every dimension
  folder, `level.dat` (to its 1.20 form, the rest is done by `world_fix`), player data
  (`playerdata/`) and saved data (`data/*.dat`); for worlds before 1.13 the structures of the
  legacy structure files move into the chunks first, like Vanilla's file fix of 1493 (villages
  are dropped there, as in Vanilla). Other files are copied unchanged. Statistics and
  advancements are not upgraded.

The driver writes a 1.20 world: every record leaves it at data version 3463 and is upgraded
further like any 1.20 world. For the codec check, a copy of each chunk is carried through the
existing fixers to the current version first.

## The depth below old overworld chunks

A chunk from before 1.18 leaves the upgrade as Vanilla's fixers leave it: at the status `empty`,
with a `retrogen` tag (`has_below_zero_retrogen`, the target status, the columns without
bedrock) and all its blocks, biomes, entities and block entities. `ProtoChunk::retrogen`
(`soulshale-chunk`) holds that tag's content, for both formats. While it is set, the generation
steps run again but may only add what is missing below Y 0:

| Step | What it does with such a chunk |
|---|---|
| Structure starts | Takes a new start only if it lies whole between Y -64 and -1 and the structure does not start in the old terrain. The stored starts stay as they are; chunks around get their references from the stored boxes. |
| Biomes | Only the underground biomes (`#generated_in_below_zero_retrogen`) and only below Y 0; the rest there follows the old biome at Y 0. |
| Terrain, carvers | Built into an empty chunk that ends at Y -1; its blocks are then put below the old ones. Bedrock at Y 0 to 4 becomes deepslate, a column without old bedrock stays open to the bottom. |
| Features | Write between Y -64 and -1 only. |
| Light | Computed anew. |
| Spawn | No animals: the old ones are there. |

`ProtoChunk::reach` drops the tag at the target status. A save in between stores the chunk with its
status and the tag, so the next load goes on from there.

## Blocks that depend on their neighbours

The flattening cannot know the states that follow from the blocks around (panes, fences, redstone
wire, stairs, double chests). Vanilla's fixer lists them in the chunk's `UpgradeData` tag, and the
game works them out when the chunk starts ticking, as its eight neighbours are full then.
`Level::apply_upgrade_data` (`soulshale-game/src/level/upgrade_data.rs`) does the same:

- Chunks without the tag cost nothing; `ProtoChunk::upgrade_pending` says whether there is one.
  Until it is worked out, the tag is stored as it was, in both formats. This also covers worlds
  that an earlier build upgraded.
- The states change without neighbour updates, so no redstone starts and no sand falls.
- The tag is dropped in the same step in which the blocks change, and one journal commit holds
  both chunks of a chest pair. Two chests become one the first time either chunk is worked out;
  the other chunk then finds a double chest and leaves it.
- One difference from Vanilla: if only one of two chests that exchange their stacks has a loot
  table, the table moves too. Vanilla would lose the stacks that end up beside it at the next save.

## Verification

`scripts/reference-worlds.sh` makes, for one release of every version from 1.12 to 1.19
(1.12.2, 1.13.2, 1.14.4, 1.15.2, 1.16.5, 1.17.1, 1.18.2, 1.19.4), a world with that release's
server jar (downloaded from Mojang at test time, nothing of it in the repository):

- generated terrain around the spawn (from 1.14 on also forceloaded areas in the nether and the
  end);
- a fixture area set up by commands (`scripts/reference-worlds/fixtures-<release>.txt`): every
  legacy block id and metadata (1.12), signs, books, maps, banners, beds, skulls, flower pots,
  note blocks, shulker boxes, spawners, containers with named and enchanted items, armor
  stands, item frames, paintings, villagers with trades, horses, llamas, cats, wolves, parrots,
  zombie villagers, projectiles.

The pinned Vanilla server upgrades a copy (`--forceUpgrade`). The ignored test
`soulshale-storage::datafix_tests::matches_vanilla_force_upgrade` upgrades the original with
Soulshale and compares every region, entity and POI record with Vanilla's, value by value:
block states of every position, block entities, entities and their items. Every difference
fails the test, except those registered in
`crates/soulshale-test/scenarios/divergences/world-upgrade.toml` with owner and cause. The
nightly workflow runs it with the other ignored tests; the switch is on by default since it is
green for every release above. The same test upgrades the records one by one, as they load in a
newer world, and compares them too.

The ignored test `old_worlds` of the `soulshale` crate does the same on a running server: it loads
the old chunks of 1.12.2, 1.16.5 and 1.17.1, saves, restarts, and compares with what the pinned
Vanilla server made of the same chunks. In the old overworld every block and block entity from Y 0
up and every entity must be as in Vanilla, and so must the terrain of the new depth below Y 0.
There only blocks of features may differ, up to a limit: ores, stone patches and sculk of
neighbouring chunks overlap, so the order in which the chunks are decorated decides which one
wins. In Vanilla that order depends on how the chunks load and on the timing of its threads, and
its own runs differ as well. In the order recorded from a run of Vanilla, all 1048576 blocks
below Y 0 were the same for each of the three releases. The test decorates in Vanilla's order
(`performance.chunks.vanilla-feature-order`); the default does not wait for it.
