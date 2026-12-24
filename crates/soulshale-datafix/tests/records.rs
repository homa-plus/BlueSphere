//! Hostile and ordinary records through [`upgrade_record`]: the time and the memory they take at
//! most, the stack the deepest ones need, and what is refused.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::arithmetic_side_effects,
    reason = "test code builds its records by hand"
)]

use std::time::{Duration, Instant};

use soulshale_base::peak_alloc::{Tracking, peak};
use soulshale_data::version::DATA_VERSION;
use soulshale_datafix::RecordKind::{BlockEntity, Entity, Item};
use soulshale_datafix::{MAX_NBT, RecordError, RecordKind, upgrade_biome, upgrade_record};
use soulshale_nbt::read::{MAX_DEPTH, read_named};
use soulshale_nbt::write::write_named;
use soulshale_nbt::{Budget, Compound, List, Tag, snbt};

#[global_allocator]
static ALLOC: Tracking = Tracking;

const V1_12_2: i32 = 1343;
const V1_16_5: i32 = 2586;
const V1_20_1: i32 = 3465;
const V1_21_4: i32 = 4189;

fn bytes(record: &Compound) -> Vec<u8> {
    let mut out = Vec::new();
    write_named("", record, &mut out).unwrap();
    out
}

fn parse(text: &str) -> Vec<u8> {
    bytes(&snbt::parse_compound(text).unwrap())
}

fn read(nbt: &[u8]) -> Compound {
    read_named(&mut { nbt }, &mut Budget::new(u64::MAX, MAX_DEPTH)).unwrap()
}

/// What `text` becomes, as sorted SNBT.
#[track_caller]
fn upgraded(kind: RecordKind, version: i32, text: &str) -> String {
    let record = upgrade_record(kind, version, &parse(text))
        .unwrap()
        .into_owned();
    snbt::to_sorted_string(&Tag::Compound(read(&record)))
}

#[track_caller]
fn becomes(kind: RecordKind, version: i32, text: &str, expected: &str) {
    let expected = snbt::to_sorted_string(&snbt::parse(expected).unwrap());
    assert_eq!(upgraded(kind, version, text), expected);
}

#[test]
fn records_of_every_kind_are_upgraded() {
    becomes(
        Item,
        V1_12_2,
        r#"{id:"minecraft:wool",Count:3b,Damage:14s,tag:{display:{Name:"Red"}}}"#,
        r#"{id:"minecraft:red_wool",count:3,components:{"minecraft:custom_name":{text:"Red"}}}"#,
    );
    becomes(
        Item,
        V1_16_5,
        r#"{id:"minecraft:shulker_box",Count:1b,tag:{BlockEntityTag:{Items:[
            {Slot:2b,id:"minecraft:grass",Count:5b}]}}}"#,
        r#"{id:"minecraft:shulker_box",count:1,components:{"minecraft:container":[
            {slot:2,item:{id:"minecraft:short_grass",count:5}}]}}"#,
    );
    let sign = upgraded(
        BlockEntity,
        V1_16_5,
        r#"{id:"minecraft:sign",Text1:'{"text":"A"}',Text2:'{"text":""}',Text3:'{"text":""}',
            Text4:'{"text":""}',Color:"red",GlowingText:0b}"#,
    );
    assert!(
        sign.contains("front_text") && sign.contains(r#"color:"red""#),
        "{sign}"
    );
    // The passenger, its item and the entity in a spawner.
    let entity = upgraded(
        Entity,
        V1_12_2,
        r#"{id:"minecraft:zombie_pigman",Passengers:[{id:"minecraft:spawner_minecart",
            SpawnData:{id:"minecraft:item",Item:{id:"minecraft:wool",Count:1b,Damage:14s}}}]}"#,
    );
    for part in ["zombified_piglin", "spawner_minecart", "red_wool"] {
        assert!(entity.contains(part), "{part} in {entity}");
    }
}

#[test]
fn unknown_content_stays() {
    becomes(
        BlockEntity,
        V1_20_1,
        r#"{id:"mod:machine",Power:5,Parts:[{Kind:"gear"}]}"#,
        r#"{id:"mod:machine",Power:5,Parts:[{Kind:"gear"}]}"#,
    );
    becomes(
        Item,
        V1_16_5,
        r#"{id:"mod:wrench",Count:1b,tag:{Mode:2}}"#,
        r#"{id:"mod:wrench",count:1,components:{"minecraft:custom_data":{Mode:2}}}"#,
    );
}

/// A plugin that only ever tests with current data sees the errors old data would give.
#[test]
fn every_version_is_checked_alike() {
    let refused = |kind, version, nbt: &[u8]| upgrade_record(kind, version, nbt).unwrap_err();
    let zombie = parse(r#"{id:"minecraft:zombie"}"#);
    for version in [1138, 0, -1, i32::MIN, DATA_VERSION + 1, i32::MAX] {
        assert_eq!(
            refused(Entity, version, &zombie),
            RecordError::Version(version)
        );
        assert!(upgrade_biome(version, "minecraft:plains").is_err());
    }
    for version in [1139, V1_12_2, V1_16_5, V1_20_1, V1_21_4, DATA_VERSION] {
        for kind in [Entity, BlockEntity, Item] {
            let mut trailing = zombie.clone();
            trailing.push(0);
            for nbt in [
                &b""[..],
                b"not NBT",
                &zombie[..zombie.len() - 1],
                &trailing,
                &parse("{Id:\"minecraft:zombie\"}"),
                &parse("{id:\"\"}"),
                &parse("{id:5}"),
            ] {
                let error = refused(kind, version, nbt);
                assert!(
                    matches!(error, RecordError::Invalid(_)),
                    "{version}: {error:?}"
                );
            }
            let limits = [
                vec![0; MAX_NBT + 1],
                bytes(&nested(MAX_DEPTH + 1)),
                // A byte each, far more in memory.
                bytes(
                    &c().with("id", "a")
                        .with("l", List(vec![Tag::Compound(c()); MAX_NBT / 2])),
                ),
            ];
            for nbt in limits {
                let error = refused(kind, version, &nbt);
                assert!(
                    matches!(error, RecordError::Limit(_)),
                    "{version}: {error:?}"
                );
            }
        }
        assert!(upgrade_record(Entity, version, &zombie).is_ok());
    }
    let uncounted = parse(r#"{id:"minecraft:stone"}"#);
    assert!(matches!(
        refused(Item, V1_20_1, &uncounted),
        RecordError::Invalid(_)
    ));
    assert!(upgrade_record(Item, V1_21_4, &uncounted).is_ok());
}

#[test]
fn a_current_record_comes_back_byte_for_byte() {
    let nbt =
        parse(r#"{z:1b,id:"minecraft:chest",Items:[{Slot:0b,id:"minecraft:stone",count:1}]}"#);
    assert_eq!(
        upgrade_record(BlockEntity, DATA_VERSION, &nbt).unwrap(),
        &nbt[..]
    );
}

#[test]
fn biomes_get_their_name_of_today() {
    for (version, old, new) in [
        (V1_12_2, "hell", "minecraft:nether_wastes"),
        (
            V1_12_2,
            "minecraft:extreme_hills",
            "minecraft:windswept_hills",
        ),
        (V1_16_5, "minecraft:mountains", "minecraft:windswept_hills"),
        (V1_20_1, "minecraft:mountains", "minecraft:mountains"),
        (V1_16_5, "plains", "minecraft:plains"),
        (DATA_VERSION, "plains", "minecraft:plains"),
        (V1_16_5, "mod:purple_forest", "mod:purple_forest"),
    ] {
        assert_eq!(upgrade_biome(version, old).unwrap(), new, "{version} {old}");
    }
    for name in ["", "a b", "Plains", "a:b:c", "minecraft:", "é"] {
        for version in [V1_12_2, DATA_VERSION] {
            let error = upgrade_biome(version, name).unwrap_err();
            assert!(
                matches!(error, RecordError::Invalid(_)),
                "{name}: {error:?}"
            );
        }
    }
}

/// A single record comes out as the same record inside its chunk.
#[test]
fn records_equal_those_of_a_chunk() {
    let block_entities = [
        r#"{id:"minecraft:chest",x:1,y:2,z:3,CustomName:'{"text":"C"}',Items:[
            {Slot:0b,id:"minecraft:grass",Count:1b},
            {Slot:1b,id:"minecraft:diamond_sword",Count:1b,tag:{Damage:3,Enchantments:[
                {id:"minecraft:sweeping",lvl:2s}],display:{Name:'{"text":"S"}',Lore:['"l"']},
                AttributeModifiers:[{AttributeName:"generic.attack_damage",Name:"a",Amount:2.0d,
                    Operation:0,UUID:[I;1,2,3,4]}]}}]}"#,
        r#"{id:"minecraft:sign",x:1,y:3,z:3,Text1:'{"text":"A"}',Text2:'""',Text3:'""',Text4:'""',
            Color:"black"}"#,
        r#"{id:"minecraft:furnace",x:2,y:3,z:3,BurnTime:3s,CookTime:4s,CookTimeTotal:200s,
            RecipesUsed:{"minecraft:stone":2},Items:[]}"#,
        r#"{id:"minecraft:mob_spawner",x:4,y:3,z:3,SpawnData:{id:"minecraft:zombie",
            HandItems:[{id:"minecraft:iron_sword",Count:1b},{}]},SpawnPotentials:[
            {Weight:1,Entity:{id:"minecraft:pig"}}]}"#,
        r#"{id:"minecraft:beehive",x:5,y:3,z:3,FlowerPos:{X:1,Y:2,Z:3},Bees:[
            {EntityData:{id:"minecraft:bee"},TicksInHive:1,MinOccupationTicks:2}]}"#,
        r#"{id:"minecraft:banner",x:6,y:3,z:3,Patterns:[{Pattern:"cr",Color:3}]}"#,
    ];
    let entities = [
        r#"{id:"minecraft:horse",ArmorItem:{id:"minecraft:iron_horse_armor",Count:1b},
            SaddleItem:{id:"minecraft:saddle",Count:1b},ArmorItems:[{},{},{},{}],
            Attributes:[{Name:"horse.jump_strength",Base:0.7d}],UUID:[I;1,2,3,4],
            Passengers:[{id:"minecraft:villager",VillagerData:{type:"minecraft:plains",
            profession:"minecraft:none",level:1},Offers:{Recipes:[{buy:{id:"minecraft:grass",
            Count:1b},buyB:{id:"minecraft:air",Count:0b},sell:{id:"minecraft:scute",Count:1b}}]}}]}"#,
        r#"{id:"minecraft:item_frame",TileX:1,TileY:2,TileZ:3,Item:{id:"minecraft:filled_map",
            Count:1b,tag:{map:3,Decorations:[{id:"+",type:8b,x:1.0d,z:2.0d,rot:180.0d}]}}}"#,
        r#"{id:"minecraft:trident",Trident:{id:"minecraft:trident",Count:1b},pickup:1b}"#,
        r#"{id:"minecraft:falling_block",BlockState:{Name:"minecraft:grass_path"},
            TileEntityData:{id:"minecraft:chest",Lock:"k"}}"#,
    ];
    for version in [V1_16_5, V1_20_1] {
        let old = version < 3463;
        let (block_entities_key, entities_key) = if old {
            ("TileEntities", "Entities")
        } else {
            ("block_entities", "entities")
        };
        let list =
            |records: &[&str]| List(records.iter().map(|r| snbt::parse(r).unwrap()).collect());
        let level = Compound::new()
            .with("xPos", 0)
            .with("zPos", 0)
            .with("Status", if old { "full" } else { "minecraft:full" })
            .with(block_entities_key, list(&block_entities))
            .with(entities_key, list(&entities));
        let mut chunk = if old {
            Compound::new().with("Level", level.with("Sections", List(Vec::new())))
        } else {
            level.with("sections", List(Vec::new()))
        };
        chunk.insert("DataVersion", version);
        let context = soulshale_datafix::pre120::ChunkContext {
            dimension: "minecraft:the_nether",
            generator: "minecraft:noise",
        };
        soulshale_datafix::pre120::upgrade_chunk(&mut chunk, context).unwrap();
        soulshale_datafix::upgrade_chunk(&mut chunk, context.dimension);
        for (field, kind, records) in [
            ("block_entities", BlockEntity, &block_entities[..]),
            ("entities", Entity, &entities[..]),
        ] {
            let Some(Tag::List(inside)) = chunk.get(field) else {
                panic!("{version}: no {field}");
            };
            assert_eq!(inside.0.len(), records.len());
            for (inside, record) in inside.0.iter().zip(records) {
                assert_eq!(
                    upgraded(kind, version, record),
                    snbt::to_sorted_string(inside),
                    "{version}"
                );
            }
        }
    }
}

/// A record and what it is called in a failure.
type Hostile = (&'static str, RecordKind, i32, Compound);

fn numbered(n: usize, entry: &dyn Fn(usize) -> String) -> String {
    (0..n).map(entry).collect::<Vec<_>>().join(",")
}

/// As many texts of up to 64 KiB (the longest NBT has) as fit.
fn texts(text: String) -> Vec<Tag> {
    vec![Tag::String(text); 28]
}

fn keyed(n: usize, value: &dyn Fn(usize) -> Tag, prefix: &str) -> Compound {
    Compound::from_unique((0..n).map(|i| (format!("{prefix}{i}"), value(i))).collect())
}

fn entries(n: i32, entry: &dyn Fn(i32) -> Compound) -> List {
    List((0..n).map(|i| Tag::Compound(entry(i))).collect())
}

/// Item stacks with as many entries as the limits allow, for every fix of a stack whose time once
/// grew with the square of their number.
fn hostile_stacks() -> Vec<Hostile> {
    let item = |id: &str, tag: Compound| {
        Compound::new()
            .with("id", id)
            .with("Count", 1i8)
            .with("tag", tag)
    };
    vec![
        (
            "block state tag",
            Item,
            V1_20_1,
            item(
                "minecraft:stone",
                Compound::new().with("BlockStateTag", keyed(100_000, &|_| Tag::Byte(1), "p")),
            ),
        ),
        (
            "block predicates",
            Item,
            V1_20_1,
            item(
                "minecraft:stone",
                Compound::new().with(
                    "CanDestroy",
                    List(texts(format!(
                        "a[{}]",
                        numbered(8_000, &|i| format!("p{i}=1"))
                    ))),
                ),
            ),
        ),
        (
            "map decorations",
            Item,
            V1_20_1,
            item(
                "minecraft:filled_map",
                Compound::new().with(
                    "Decorations",
                    entries(100_000, &|i| Compound::new().with("id", format!("d{i}"))),
                ),
            ),
        ),
        (
            "enchantments",
            Item,
            V1_20_1,
            item(
                "minecraft:stone",
                Compound::new().with(
                    "Enchantments",
                    entries(80_000, &|i| {
                        Compound::new()
                            .with("id", format!("e{i}"))
                            .with("lvl", 1i16)
                    }),
                ),
            ),
        ),
        (
            "filtered pages",
            Item,
            V1_20_1,
            item(
                "minecraft:written_book",
                Compound::new()
                    .with("pages", List(vec![Tag::String(String::new()); 100_000]))
                    .with(
                        "filtered_pages",
                        keyed(100_000, &|_| Tag::String(String::new()), ""),
                    ),
            ),
        ),
        (
            "text components",
            Item,
            V1_21_4,
            Compound::new()
                .with("id", "minecraft:stone")
                .with("count", 1)
                .with(
                    "components",
                    Compound::new().with(
                        "minecraft:lore",
                        List(texts(format!(
                            "{{{}}}",
                            numbered(7_000, &|i| format!("\"{i}\":1"))
                        ))),
                    ),
                ),
        ),
    ]
}

/// The same for entities and block entities.
fn hostile_entities() -> Vec<Hostile> {
    let mut furnace = Compound::from_unique(
        (0..35_000)
            .flat_map(|i| {
                [
                    (format!("RecipeLocation{i}"), Tag::String(format!("r{i}"))),
                    (format!("RecipeAmount{i}"), Tag::Int(1)),
                ]
            })
            .collect(),
    );
    furnace.insert("id", "minecraft:furnace");
    furnace.insert("RecipesUsedSize", 35_000);

    let lines = |n: usize, last: i8| {
        let line = Compound::from_unique(
            (0..n)
                .map(|i| (format!("k{i}"), Tag::Byte(0)))
                .chain([("last".to_owned(), Tag::Byte(last))])
                .collect(),
        );
        List(vec![Tag::Compound(line)])
    };
    vec![
        ("recipes", BlockEntity, 2000, furnace),
        (
            "particles",
            Entity,
            V1_20_1,
            Compound::new().with("id", "minecraft:pig").with(
                "Passengers",
                List(
                    texts(format!(
                        "block a[{}]",
                        numbered(8_000, &|i| format!("p{i}=1"))
                    ))
                    .into_iter()
                    // More are refused: the old text stays next to the new particle.
                    .take(8)
                    .map(|particle| {
                        Tag::Compound(
                            Compound::new()
                                .with("id", "minecraft:area_effect_cloud")
                                .with("Particle", particle),
                        )
                    })
                    .collect(),
                ),
            ),
        ),
        (
            "attribute modifiers",
            Entity,
            V1_20_1,
            Compound::new().with("id", "minecraft:pig").with(
                "Attributes",
                entries(1, &|_| {
                    Compound::new().with("Name", "a").with(
                        "Modifiers",
                        entries(50_000, &|i| {
                            Compound::new().with("UUID", Tag::IntArray(vec![0, 0, 0, i]))
                        }),
                    )
                }),
            ),
        ),
        (
            "sign lines",
            BlockEntity,
            V1_20_1,
            Compound::new().with("id", "minecraft:sign").with(
                "front_text",
                Compound::new()
                    .with("messages", lines(80_000, 0))
                    .with("filtered_messages", lines(80_000, 1)),
            ),
        ),
    ]
}

#[test]
fn many_entries_take_linear_time() {
    let records = hostile_stacks().into_iter().chain(hostile_entities());
    for (name, kind, version, record) in records {
        let nbt = bytes(&record);
        let start = Instant::now();
        let result = upgrade_record(kind, version, &nbt);
        let time = start.elapsed();
        assert!(result.is_ok(), "{name}: {:?}", result.unwrap_err());
        assert!(time < Duration::from_secs(20), "{name}: {time:?}");
    }
}

/// Ways to nest a record in another, by the kinds outside and inside.
type Wrap = (RecordKind, RecordKind, fn(Tag) -> Tag);

fn list(tag: Tag) -> List {
    List(vec![tag])
}

fn c() -> Compound {
    Compound::new()
}

fn old_item(id: &str, tag: Compound) -> Tag {
    Tag::Compound(c().with("id", id).with("Count", 1i8).with("tag", tag))
}

fn new_item(components: Compound) -> Tag {
    Tag::Compound(
        c().with("id", "minecraft:stone")
            .with("count", 1)
            // Without it, older versions refuse the stack.
            .with("Count", 1i8)
            .with("components", components),
    )
}

fn entity(id: &str, field: &str, value: impl Into<Tag>) -> Tag {
    Tag::Compound(c().with("id", id).with(field, value))
}

const WRAPS: &[Wrap] = &[
    (Entity, Entity, |x| {
        entity("minecraft:pig", "Passengers", list(x))
    }),
    // One level of NBT per entity until 1.18, so the most recursion.
    (Entity, Entity, |x| {
        entity("minecraft:spawner_minecart", "SpawnData", x)
    }),
    (Entity, Entity, |x| {
        entity(
            "minecraft:spawner_minecart",
            "SpawnData",
            c().with("entity", x),
        )
    }),
    (Entity, Item, |x| {
        entity("minecraft:zombie", "HandItems", list(x))
    }),
    (Entity, Item, |x| entity("minecraft:horse", "SaddleItem", x)),
    (Entity, Item, |x| entity("minecraft:trident", "Trident", x)),
    (Entity, Item, |x| entity("minecraft:potion", "Potion", x)),
    (Entity, Item, |x| {
        entity("minecraft:zombie", "equipment", c().with("mainhand", x))
    }),
    (Entity, BlockEntity, |x| {
        entity("minecraft:falling_block", "TileEntityData", x)
    }),
    (BlockEntity, Entity, |x| {
        entity("minecraft:mob_spawner", "SpawnData", x)
    }),
    (BlockEntity, Entity, |x| {
        entity(
            "minecraft:mob_spawner",
            "SpawnPotentials",
            list(Tag::Compound(c().with("Weight", 1).with("Entity", x))),
        )
    }),
    (BlockEntity, Item, |x| {
        entity("minecraft:chest", "Items", list(x))
    }),
    (BlockEntity, Item, |x| {
        entity("minecraft:jukebox", "RecordItem", x)
    }),
    (Item, Entity, |x| {
        old_item("minecraft:pig_spawn_egg", c().with("EntityTag", x))
    }),
    (Item, Entity, |x| {
        new_item(c().with("minecraft:entity_data", x))
    }),
    (Item, BlockEntity, |x| {
        old_item("minecraft:chest", c().with("BlockEntityTag", x))
    }),
    (Item, BlockEntity, |x| {
        new_item(c().with("minecraft:block_entity_data", x))
    }),
    (Item, Item, |x| {
        old_item("minecraft:bundle", c().with("Items", list(x)))
    }),
    (Item, Item, |x| {
        new_item(c().with("minecraft:bundle_contents", list(x)))
    }),
    (Item, Item, |x| {
        new_item(c().with("minecraft:use_remainder", x))
    }),
    (Item, Item, |x| {
        new_item(c().with("minecraft:food", c().with("using_converts_to", x)))
    }),
    (Item, Item, |x| {
        new_item(c().with(
            "minecraft:custom_name",
            Tag::Compound(c().with("hover_event", {
                let Tag::Compound(item) = x else { panic!() };
                item.with("action", "show_item")
            })),
        ))
    }),
];

/// `depth` levels of NBT: records of the kinds `wraps` allows, then a leaf. `choose` picks one
/// of the possible ways to nest by their number.
fn nest(
    kind: RecordKind,
    depth: usize,
    wraps: &[Wrap],
    choose: &mut dyn FnMut(usize) -> usize,
) -> Tag {
    let mut chain = Vec::new();
    let mut inside = kind;
    let mut left = depth.saturating_sub(1);
    loop {
        let fits: Vec<_> = wraps
            .iter()
            .filter(|(outer, _, wrap)| *outer == inside && levels(&wrap(leaf())) - 1 <= left)
            .collect();
        if fits.is_empty() {
            break;
        }
        let (_, next, wrap) = fits[choose(fits.len()) % fits.len()];
        left -= levels(&wrap(leaf())) - 1;
        chain.push(wrap);
        inside = *next;
    }
    chain.into_iter().rev().fold(leaf(), |tag, wrap| wrap(tag))
}

fn leaf() -> Tag {
    Tag::Compound(c().with("id", "minecraft:stone").with("Count", 1i8))
}

fn levels(tag: &Tag) -> usize {
    match tag {
        Tag::Compound(c) => 1 + c.iter().map(|(_, v)| levels(v)).max().unwrap_or(0),
        Tag::List(l) => 1 + l.0.iter().map(levels).max().unwrap_or(0),
        _ => 0,
    }
}

/// `depth` compounds inside each other, the outermost with an id.
fn nested(depth: u32) -> Compound {
    (1..depth)
        .fold(c(), |inner, _| c().with("x", inner))
        .with("id", "a")
}

/// The smallest stack a plugin's thread may have: musl's default for a thread a C library
/// starts. Rust's have 2 MiB, those of the server (background tasks and WebAssembly plugins among
/// them) 4 MiB or more. Without optimisation frames are several times as large.
const SMALL_STACK: usize = if cfg!(debug_assertions) {
    512 << 10
} else {
    128 << 10
};

/// Upgrades a deep record on a small stack: it comes back, or is refused by a limit.
fn upgrade_deep(kind: RecordKind, version: i32, record: Tag) {
    let Tag::Compound(record) = record else {
        panic!("a compound")
    };
    let nbt = bytes(&record);
    let call = move || match upgrade_record(kind, version, &nbt) {
        Ok(result) => assert!(result.len() >= nbt.len() / 2),
        Err(e) => assert!(matches!(e, RecordError::Limit(_)), "{version}: {e:?}"),
    };
    let thread = std::thread::Builder::new().stack_size(SMALL_STACK);
    thread.spawn(call).unwrap().join().unwrap();
}

/// One of every format records had.
const VERSIONS: [i32; 6] = [1139, V1_12_2, V1_16_5, 3463, 3955, V1_21_4];

#[test]
fn the_deepest_records_fit_a_small_stack() {
    std::thread::scope(|scope| {
        for version in VERSIONS {
            scope.spawn(move || deepest_records(version));
        }
    });
}

fn deepest_records(version: i32) {
    // Each way to nest on its own, as far as it can follow itself.
    for wrap in WRAPS {
        let wraps = WRAPS
            .iter()
            .filter(|w| w.0 == wrap.1 && w.1 == wrap.0)
            .chain([wrap]);
        for back in wraps {
            let pair = [*wrap, *back];
            // The last ones upgraded on the caller's stack, and the deepest ones.
            for depth in [64, 512] {
                let tag = nest(wrap.0, depth, &pair, &mut |_| 0);
                upgrade_deep(wrap.0, version, tag);
            }
        }
    }
    // Mixed.
    let mut seed = 1u32;
    for kind in [Entity, BlockEntity, Item] {
        for _ in 0..15 {
            let tag = nest(kind, 512, WRAPS, &mut |_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                usize::try_from(seed >> 16).unwrap()
            });
            upgrade_deep(kind, version, tag);
        }
    }
    // Texts, and what only looks like something nested.
    for wrap in [
        |x| c().with("separator", x),
        |x| c().with("extra", list(Tag::Compound(x))),
        |x: Compound| {
            c().with(
                "hover_event",
                c().with("action", "show_text").with("value", x),
            )
        },
        |x| {
            c().with(
                "hoverEvent",
                c().with("action", "show_entity")
                    .with("contents", c().with("name", x)),
            )
        },
        |x| c().with("HiddenEffect", x),
    ] as [fn(Compound) -> Compound; 5]
    {
        let text = c().with("text", "a");
        let each = levels(&Tag::Compound(wrap(text.clone()))) - 1;
        let text = (0..509 / each).fold(text, |text, _| wrap(text));
        for tag in [
            entity("minecraft:pig", "CustomName", text.clone()),
            entity("minecraft:pig", "ActiveEffects", list(Tag::Compound(text))),
        ] {
            upgrade_deep(Entity, version, tag);
        }
    }
    // Levels only a fix makes, of a text: JSON in a name, SNBT in a particle.
    let json = format!("{}\"a\"{}", "{\"extra\":[".repeat(60), "]}".repeat(60));
    let snbt = format!(
        "item pig_spawn_egg{{EntityTag:{}{{id:pig}}{}}}",
        "{id:pig,Passengers:[".repeat(250),
        "]}".repeat(250)
    );
    for (field, text) in [("CustomName", json), ("Particle", snbt)] {
        for around in [0, 30] {
            let cloud = entity("minecraft:area_effect_cloud", field, text.as_str());
            let tag = (0..around).fold(cloud, |tag, _| {
                entity("minecraft:pig", "Passengers", list(tag))
            });
            upgrade_deep(Entity, version, tag);
        }
    }
}

/// The deepest record a reader takes may come out as deep, but not deeper.
#[test]
fn the_result_has_the_depth_a_reader_takes() {
    let wrap = |record, _| entity("minecraft:pig", "Passengers", list(record));
    let Tag::Compound(deepest) = (0..255).fold(leaf(), wrap) else {
        panic!("a compound")
    };
    // 511 levels: the leaf gets none, an item in its place gets more.
    assert!(upgrade_record(Entity, V1_16_5, &bytes(&deepest)).is_ok());
    let sword = old_item("minecraft:stone", c().with("Unbreakable", 1i8));
    let holder = entity("minecraft:item", "Item", sword);
    let Tag::Compound(deepest) = (0..254).fold(holder, wrap) else {
        panic!("a compound")
    };
    assert!(upgrade_record(Entity, V1_16_5, &bytes(&deepest)).is_ok());
    let more = entity("minecraft:pig", "Passengers", list(Tag::Compound(deepest)));
    let Tag::Compound(more) = more else {
        panic!("a compound")
    };
    assert!(matches!(
        upgrade_record(Entity, V1_16_5, &bytes(&more)),
        Err(RecordError::Limit(_))
    ));
}

/// The largest records of the smallest objects: what they take in memory while they are upgraded.
#[test]
fn the_largest_records_take_bounded_memory() {
    let full = |id: &str, field: &str, entry: &str, count| {
        let entry = snbt::parse(entry).unwrap();
        bytes(&c().with("id", id).with(field, List(vec![entry; count])))
    };
    // Fewer in a debug build, which takes ten times as long.
    let share = if cfg!(debug_assertions) { 10 } else { 1 };
    for (name, kind, nbt) in [
        (
            "pigs",
            Entity,
            full("pig", "Passengers", r#"{id:"pig"}"#, 150_000 / share),
        ),
        (
            "stacks",
            BlockEntity,
            full("chest", "Items", r#"{id:"a",Count:1b}"#, 110_000 / share),
        ),
        (
            "signs a fix copies",
            Entity,
            bytes(&c().with("id", "trident").with(
                "Trident",
                old_item(
                    "chest",
                    c().with(
                        "BlockEntityTag",
                        c().with("id", "chest").with(
                            "Items",
                            List(vec![
                                snbt::parse(r#"{id:"oak_sign",Count:1b,tag:{BlockEntityTag:{}}}"#)
                                    .unwrap();
                                20_000 / share
                            ]),
                        ),
                    ),
                ),
            )),
        ),
        (
            "signs",
            BlockEntity,
            full(
                "chest",
                "Items",
                r#"{id:"oak_sign",Count:1b,tag:{BlockEntityTag:{}}}"#,
                40_000 / share,
            ),
        ),
    ] {
        let start = Instant::now();
        let (result, memory) = peak(|| upgrade_record(kind, V1_12_2, &nbt).unwrap().len());
        println!(
            "{name}: {} to {result} bytes, {memory} at most, {:?}",
            nbt.len(),
            start.elapsed()
        );
        assert!(memory < (240 << 20) / share, "{name}: {memory}");
    }
}

/// Some fixes leave the old field with a copy of what is in it. Nested, a record of a few
/// kilobytes would become gigabytes.
#[test]
fn copies_of_copies_are_limited() {
    let kinds = ["Potion", "Trident", "SaddleItem"].map(|field| {
        let id = match field {
            "Potion" => "minecraft:potion",
            "Trident" => "minecraft:trident",
            _ => "minecraft:horse",
        };
        (id, field)
    });
    let payload = |bytes: usize| Tag::Compound(c().with("data", Tag::ByteArray(vec![0; bytes])));
    let record = |each: usize, bytes: usize| {
        kinds
            .iter()
            .flat_map(|kind| std::iter::repeat_n(kind, each))
            .fold(payload(bytes), |inner, (id, field)| {
                let egg = c().with("EntityTag", inner);
                entity(id, field, old_item("minecraft:pig_spawn_egg", egg))
            })
    };
    let upgrade = |each, bytes: usize| {
        let Tag::Compound(record) = record(each, bytes) else {
            panic!("a compound")
        };
        let nbt = self::bytes(&record);
        let (result, memory) =
            peak(|| upgrade_record(Entity, V1_12_2, &nbt).map(|result| result.len()));
        (nbt.len(), result, memory)
    };
    // What a game can hold is far below the limit.
    let (_, result, _) = upgrade(3, 10_000);
    assert!(result.unwrap() < 1 << 20);
    for (each, bytes) in [(40, 1000), (55, 10), (20, 1_000_000)] {
        let (len, result, memory) = upgrade(each, bytes);
        assert!(
            matches!(result, Err(RecordError::Limit(_))),
            "{each} times {bytes}: {result:?}"
        );
        // Of this thread: the deep ones have their own.
        assert!(memory < 8 * len + (1 << 20), "{memory} bytes for {len}");
    }
    // Shallow enough for this thread, 512 times a megabyte.
    let (len, result, memory) = upgrade(6, 1_000_000);
    assert!(matches!(result, Err(RecordError::Limit(_))), "{result:?}");
    assert!((len..8 * len).contains(&memory), "{memory} bytes for {len}");
    // The largest that pass.
    for each in 4..40 {
        let (_, result, memory) = upgrade(each, 20_000);
        assert!(memory < 32 << 20, "{each}: {memory} bytes");
        if result.is_err() {
            assert!(each > 5, "{each}");
            return;
        }
    }
    panic!("nothing was refused");
}

/// Calls from several threads do not disturb each other.
#[test]
fn several_threads_upgrade_at_once() {
    let text = r#"{id:"minecraft:shulker_box",Count:1b,tag:{BlockEntityTag:{Items:[
        {Slot:2b,id:"minecraft:grass",Count:5b}]}}}"#;
    let expected = upgraded(Item, V1_16_5, text);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..200 {
                    assert_eq!(upgraded(Item, V1_16_5, text), expected);
                }
            });
        }
    });
}
