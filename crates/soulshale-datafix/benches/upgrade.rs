//! Upgrading single records of older versions ([`upgrade_record`], what `data.upgrade_nbt` of the
//! plugin API runs), and the slowest records its limits allow.

#![allow(
    clippy::unwrap_used,
    reason = "benchmark code builds its inputs by hand"
)]

use microbench::{Bench, bench_group, bench_main, black_box};
use soulshale_datafix::RecordKind::{BlockEntity, Entity, Item};
use soulshale_datafix::{RecordKind, upgrade_block_state, upgrade_record};
use soulshale_nbt::write::write_named;
use soulshale_nbt::{Compound, List, snbt};

const V1_12_2: i32 = 1343;
const V1_16_5: i32 = 2586;
const V1_20_1: i32 = 3465;

fn bytes(record: &Compound) -> Vec<u8> {
    let mut out = Vec::new();
    write_named("", record, &mut out).unwrap();
    out
}

fn chest(item: &str) -> String {
    let items: Vec<_> = (0..27)
        .map(|slot| format!("{{Slot:{slot}b,{item}}}"))
        .collect();
    format!("{{id:\"minecraft:chest\",Items:[{}]}}", items.join(","))
}

/// `record` with as many copies of `entry` in the list `field` as fit.
fn full(record: &str, field: &str, entry: &str, count: usize) -> Vec<u8> {
    let record = snbt::parse_compound(record).unwrap();
    // The smoke run of an unoptimised build only shows that it works.
    let count = if cfg!(debug_assertions) { 100 } else { count };
    bytes(&record.with(field, List(vec![snbt::parse(entry).unwrap(); count])))
}

fn upgrade(c: &mut Bench) {
    let mut group = c.benchmark_group("upgrade");
    let records: [(&str, RecordKind, String); 6] = [
        (
            "sign",
            BlockEntity,
            r#"{id:"minecraft:sign",Text1:'{"text":"A"}',Text2:'{"text":"B"}',
                Text3:'{"text":""}',Text4:'{"text":""}',Color:"black",GlowingText:0b}"#
                .to_owned(),
        ),
        (
            "empty_chest",
            BlockEntity,
            r#"{id:"minecraft:chest",Items:[]}"#.to_owned(),
        ),
        (
            "armor_stand",
            Entity,
            r#"{id:"minecraft:armor_stand",Pos:[1.0d,2.0d,3.0d],Rotation:[0.0f,0.0f],
                ArmorItems:[{},{},{},{}],HandItems:[{},{}],Pose:{},Invisible:0b,Marker:0b,
                Attributes:[{Name:"minecraft:generic.max_health",Base:20.0d}],
                UUID:[I;1,2,3,4]}"#
                .to_owned(),
        ),
        (
            "stack",
            Item,
            r#"{id:"minecraft:cobblestone",Count:64b}"#.to_owned(),
        ),
        (
            "chest_of_stacks",
            BlockEntity,
            chest(r#"id:"minecraft:cobblestone",Count:64b"#),
        ),
        (
            "chest_of_swords",
            BlockEntity,
            chest(
                r#"id:"minecraft:diamond_sword",Count:1b,tag:{Damage:3,display:{Name:'{"text":"S"}'},
                    Enchantments:[{id:"minecraft:sharpness",lvl:5s},{id:"minecraft:unbreaking",lvl:3s}]}"#,
            ),
        ),
    ];
    for (name, kind, text) in &records {
        let nbt = bytes(&snbt::parse_compound(text).unwrap());
        for (from, version) in [("1.16.5", V1_16_5), ("1.20.1", V1_20_1)] {
            group.bench_function(format!("{name}_{from}"), |b| {
                b.iter(|| {
                    upgrade_record(*kind, version, black_box(&nbt))
                        .unwrap()
                        .len()
                });
            });
        }
    }
    for (from, version) in [("1.16.5", V1_16_5), ("1.20.1", V1_20_1)] {
        group.bench_function(format!("block_state_{from}"), |b| {
            b.iter(|| {
                let properties = [
                    ("facing", "east"),
                    ("half", "bottom"),
                    ("shape", "straight"),
                ];
                upgrade_block_state(
                    version.into(),
                    black_box("minecraft:oak_stairs"),
                    properties,
                )
            });
        });
    }
    group.finish();
}

/// Records just below 2 MiB and 32 MiB of memory, of the smallest objects with the most fixes:
/// `passengers` is the slowest one found among all ids, `signs` takes the most memory.
fn worst(c: &mut Bench) {
    let mut group = c.benchmark_group("upgrade_worst");
    let records = [
        (
            "passengers",
            Entity,
            full(r#"{id:"pig"}"#, "Passengers", r#"{id:"husk"}"#, 167_000),
        ),
        (
            "stacks",
            BlockEntity,
            full(r#"{id:"chest"}"#, "Items", r#"{id:"a",Count:1b}"#, 110_000),
        ),
        (
            "spawn_eggs",
            BlockEntity,
            full(
                r#"{id:"chest"}"#,
                "Items",
                r#"{id:"bat_spawn_egg",Count:1b,tag:{EntityTag:{id:"pig"}}}"#,
                33_000,
            ),
        ),
        (
            "signs",
            BlockEntity,
            full(
                r#"{id:"chest"}"#,
                "Items",
                r#"{id:"oak_sign",Count:1b,tag:{BlockEntityTag:{}}}"#,
                40_000,
            ),
        ),
        (
            "villagers",
            Entity,
            full(r#"{id:"pig"}"#, "Passengers", r#"{id:"villager"}"#, 125_000),
        ),
    ];
    for (name, kind, nbt) in &records {
        group.bench_function(name, |b| {
            b.iter(|| {
                upgrade_record(*kind, V1_12_2, black_box(nbt))
                    .unwrap()
                    .len()
            });
        });
    }
    group.finish();
}

bench_group!(benches, upgrade, worst);
bench_main!(benches);
