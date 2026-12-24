//! The `ItemRenameFix` tables of the steps before 2679 (the later ones are in `legacy`).

use super::ensure_namespaced;
use crate::pre120::block::{CORAL, RENAMENING};

/// The id the version step `key` (before 2679) gives `id` (`createRenamer`: looked up namespaced).
pub(super) fn renamed(id: &str, key: i32) -> Option<&'static str> {
    let id = ensure_namespaced(id);
    // `EntityTheRenameningFix.RENAMED_ITEMS` starts with all of its `RENAMED_BLOCKS`.
    let blocks = if key == 1510_0 { RENAMENING } else { &[] };
    blocks
        .iter()
        .chain(renames(key))
        .find(|(old, _)| id == *old)
        .map(|(_, new)| *new)
}

/// The `ItemRenameFix` table of a version step before 2679, for 1510 what it has beside the blocks.
fn renames(key: i32) -> &'static [(&'static str, &'static str)] {
    match key {
        1474_0 => &[("minecraft:purple_shulker_box", "minecraft:shulker_box")],
        // `RenamedCoralFix.RENAMED_IDS`.
        1480_0 => CORAL,
        // `EntityPufferfishRenameFix.RENAMED_IDS`.
        1483_0 => &[(
            "minecraft:puffer_fish_spawn_egg",
            "minecraft:pufferfish_spawn_egg",
        )],
        1484_0 => &[
            ("minecraft:sea_grass", "minecraft:seagrass"),
            ("minecraft:tall_sea_grass", "minecraft:tall_seagrass"),
        ],
        // `EntityCodSalmonFix.RENAMED_EGG_IDS`.
        1486_0 => &[
            (
                "minecraft:salmon_mob_spawn_egg",
                "minecraft:salmon_spawn_egg",
            ),
            ("minecraft:cod_mob_spawn_egg", "minecraft:cod_spawn_egg"),
        ],
        1487_0 => &[
            (
                "minecraft:prismarine_bricks_slab",
                "minecraft:prismarine_brick_slab",
            ),
            (
                "minecraft:prismarine_bricks_stairs",
                "minecraft:prismarine_brick_stairs",
            ),
        ],
        1488_0 => &[("minecraft:kelp_top", "minecraft:kelp")],
        1490_0 => &[
            ("minecraft:melon_block", "minecraft:melon"),
            ("minecraft:melon", "minecraft:melon_slice"),
            (
                "minecraft:speckled_melon",
                "minecraft:glistering_melon_slice",
            ),
        ],
        // `EntityTheRenameningFix.RENAMED_ITEMS`.
        1510_0 => RENAMENING_ITEMS,
        // `DyeItemRenameFix.RENAMED_IDS`.
        1800_0 => &[
            ("minecraft:cactus_green", "minecraft:green_dye"),
            ("minecraft:rose_red", "minecraft:red_dye"),
            ("minecraft:dandelion_yellow", "minecraft:yellow_dye"),
        ],
        1802_0 => &[
            ("minecraft:stone_slab", "minecraft:smooth_stone_slab"),
            ("minecraft:sign", "minecraft:oak_sign"),
        ],
        // `EntityRavagerRenameFix.RENAMED_IDS`.
        1928_0 => &[(
            "minecraft:illager_beast_spawn_egg",
            "minecraft:ravager_spawn_egg",
        )],
        2209_0 => &[("minecraft:bee_hive", "minecraft:beehive")],
        2508_0 => &[
            ("minecraft:warped_fungi", "minecraft:warped_fungus"),
            ("minecraft:crimson_fungi", "minecraft:crimson_fungus"),
        ],
        // `EntityZombifiedPiglinRenameFix.RENAMED_IDS`.
        2509_0 => &[(
            "minecraft:zombie_pigman_spawn_egg",
            "minecraft:zombified_piglin_spawn_egg",
        )],
        2528_0 => &[
            ("minecraft:soul_fire_torch", "minecraft:soul_torch"),
            ("minecraft:soul_fire_lantern", "minecraft:soul_lantern"),
        ],
        _ => &[],
    }
}

const RENAMENING_ITEMS: &[(&str, &str)] = &[
    ("minecraft:clownfish", "minecraft:tropical_fish"),
    (
        "minecraft:chorus_fruit_popped",
        "minecraft:popped_chorus_fruit",
    ),
    (
        "minecraft:evocation_illager_spawn_egg",
        "minecraft:evoker_spawn_egg",
    ),
    (
        "minecraft:vindication_illager_spawn_egg",
        "minecraft:vindicator_spawn_egg",
    ),
];
