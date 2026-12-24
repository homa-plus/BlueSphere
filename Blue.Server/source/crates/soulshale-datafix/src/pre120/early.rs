//! The fixes between 1.9 and 1.12 (502 to 1125) of entities, block entities and item stacks. Only
//! single records of those versions get here (structure files without a `DataVersion` count as
//! 500, player data); worlds of them are refused.

use soulshale_nbt::{Compound, Tag};

use crate::{Ctx, bool_or, compound_mut, get_str, int_or, number};

/// `BlockEntityIdFix.ID_MAP` (704).
const BLOCK_ENTITY_IDS: &[(&str, &str)] = &[
    ("Airportal", "minecraft:end_portal"),
    ("Banner", "minecraft:banner"),
    ("Beacon", "minecraft:beacon"),
    ("Cauldron", "minecraft:brewing_stand"),
    ("Chest", "minecraft:chest"),
    ("Comparator", "minecraft:comparator"),
    ("Control", "minecraft:command_block"),
    ("DLDetector", "minecraft:daylight_detector"),
    ("Dropper", "minecraft:dropper"),
    ("EnchantTable", "minecraft:enchanting_table"),
    ("EndGateway", "minecraft:end_gateway"),
    ("EnderChest", "minecraft:ender_chest"),
    ("FlowerPot", "minecraft:flower_pot"),
    ("Furnace", "minecraft:furnace"),
    ("Hopper", "minecraft:hopper"),
    ("MobSpawner", "minecraft:mob_spawner"),
    ("Music", "minecraft:noteblock"),
    ("Piston", "minecraft:piston"),
    ("RecordPlayer", "minecraft:jukebox"),
    ("Sign", "minecraft:sign"),
    ("Skull", "minecraft:skull"),
    ("Structure", "minecraft:structure_block"),
    ("Trap", "minecraft:dispenser"),
];

/// `EntityIdFix.ID_MAP` (705).
const ENTITY_IDS: &[(&str, &str)] = &[
    ("AreaEffectCloud", "minecraft:area_effect_cloud"),
    ("ArmorStand", "minecraft:armor_stand"),
    ("Arrow", "minecraft:arrow"),
    ("Bat", "minecraft:bat"),
    ("Blaze", "minecraft:blaze"),
    ("Boat", "minecraft:boat"),
    ("CaveSpider", "minecraft:cave_spider"),
    ("Chicken", "minecraft:chicken"),
    ("Cow", "minecraft:cow"),
    ("Creeper", "minecraft:creeper"),
    ("Donkey", "minecraft:donkey"),
    ("DragonFireball", "minecraft:dragon_fireball"),
    ("ElderGuardian", "minecraft:elder_guardian"),
    ("EnderCrystal", "minecraft:ender_crystal"),
    ("EnderDragon", "minecraft:ender_dragon"),
    ("Enderman", "minecraft:enderman"),
    ("Endermite", "minecraft:endermite"),
    ("EyeOfEnderSignal", "minecraft:eye_of_ender_signal"),
    ("FallingSand", "minecraft:falling_block"),
    ("Fireball", "minecraft:fireball"),
    ("FireworksRocketEntity", "minecraft:fireworks_rocket"),
    ("Ghast", "minecraft:ghast"),
    ("Giant", "minecraft:giant"),
    ("Guardian", "minecraft:guardian"),
    ("Horse", "minecraft:horse"),
    ("Husk", "minecraft:husk"),
    ("Item", "minecraft:item"),
    ("ItemFrame", "minecraft:item_frame"),
    ("LavaSlime", "minecraft:magma_cube"),
    ("LeashKnot", "minecraft:leash_knot"),
    ("MinecartChest", "minecraft:chest_minecart"),
    ("MinecartCommandBlock", "minecraft:commandblock_minecart"),
    ("MinecartFurnace", "minecraft:furnace_minecart"),
    ("MinecartHopper", "minecraft:hopper_minecart"),
    ("MinecartRideable", "minecraft:minecart"),
    ("MinecartSpawner", "minecraft:spawner_minecart"),
    ("MinecartTNT", "minecraft:tnt_minecart"),
    ("Mule", "minecraft:mule"),
    ("MushroomCow", "minecraft:mooshroom"),
    ("Ozelot", "minecraft:ocelot"),
    ("Painting", "minecraft:painting"),
    ("Pig", "minecraft:pig"),
    ("PigZombie", "minecraft:zombie_pigman"),
    ("PolarBear", "minecraft:polar_bear"),
    ("PrimedTnt", "minecraft:tnt"),
    ("Rabbit", "minecraft:rabbit"),
    ("Sheep", "minecraft:sheep"),
    ("Shulker", "minecraft:shulker"),
    ("ShulkerBullet", "minecraft:shulker_bullet"),
    ("Silverfish", "minecraft:silverfish"),
    ("Skeleton", "minecraft:skeleton"),
    ("SkeletonHorse", "minecraft:skeleton_horse"),
    ("Slime", "minecraft:slime"),
    ("SmallFireball", "minecraft:small_fireball"),
    ("SnowMan", "minecraft:snowman"),
    ("Snowball", "minecraft:snowball"),
    ("SpectralArrow", "minecraft:spectral_arrow"),
    ("Spider", "minecraft:spider"),
    ("Squid", "minecraft:squid"),
    ("Stray", "minecraft:stray"),
    ("ThrownEgg", "minecraft:egg"),
    ("ThrownEnderpearl", "minecraft:ender_pearl"),
    ("ThrownExpBottle", "minecraft:xp_bottle"),
    ("ThrownPotion", "minecraft:potion"),
    ("Villager", "minecraft:villager"),
    ("VillagerGolem", "minecraft:villager_golem"),
    ("Witch", "minecraft:witch"),
    ("WitherBoss", "minecraft:wither"),
    ("WitherSkeleton", "minecraft:wither_skeleton"),
    ("WitherSkull", "minecraft:wither_skull"),
    ("Wolf", "minecraft:wolf"),
    ("XPOrb", "minecraft:xp_orb"),
    ("Zombie", "minecraft:zombie"),
    ("ZombieHorse", "minecraft:zombie_horse"),
    ("ZombieVillager", "minecraft:zombie_villager"),
];

/// `ItemShulkerBoxColorFix.NAMES_BY_COLOR` (813).
const SHULKER_BOXES: [&str; 16] = [
    "minecraft:white_shulker_box",
    "minecraft:orange_shulker_box",
    "minecraft:magenta_shulker_box",
    "minecraft:light_blue_shulker_box",
    "minecraft:yellow_shulker_box",
    "minecraft:lime_shulker_box",
    "minecraft:pink_shulker_box",
    "minecraft:gray_shulker_box",
    "minecraft:silver_shulker_box",
    "minecraft:cyan_shulker_box",
    "minecraft:purple_shulker_box",
    "minecraft:blue_shulker_box",
    "minecraft:brown_shulker_box",
    "minecraft:green_shulker_box",
    "minecraft:red_shulker_box",
    "minecraft:black_shulker_box",
];

fn new_id(ids: &[(&str, &'static str)], old: &str) -> Option<&'static str> {
    ids.iter().find(|(id, _)| *id == old).map(|(_, new)| *new)
}

/// Whether Vanilla reads a block entity with this id at `cx`: before 704 only the old ids exist,
/// and a record of another one stays as it is.
pub(super) fn knows_block_entity(c: &Compound, cx: Ctx) -> bool {
    !cx.runs(704_0) || get_str(c, "id").is_some_and(|id| new_id(BLOCK_ENTITY_IDS, id).is_some())
}

/// [`knows_block_entity`] of an entity (before 705).
pub(super) fn knows_entity(c: &Compound, cx: Ctx) -> bool {
    !cx.runs(705_0)
        || get_str(c, "id").is_some_and(|id| {
            let since = match id {
                "PolarBear" => 501_0,
                "ElderGuardian" => 700_0,
                "Stray" | "WitherSkeleton" => 701_0,
                "Husk" | "ZombieVillager" => 702_0,
                "Donkey" | "Horse" | "Mule" | "SkeletonHorse" | "ZombieHorse" => 703_0,
                "EntityHorse" => return cx.runs(703_0),
                id => return new_id(ENTITY_IDS, id).is_some(),
            };
            !cx.runs(since)
        })
}

/// `BlockEntityIdFix`: runs before the id is namespaced.
pub(super) fn block_entity_id(c: &mut Compound, cx: Ctx) {
    if cx.runs(704_0)
        && let Some(id) = get_str(c, "id").and_then(|id| new_id(BLOCK_ENTITY_IDS, id))
    {
        c.insert("id", id);
    }
}

/// The entity fixes up to `EntityIdFix` (705), which read the old ids: they run before the id is
/// namespaced.
pub(super) fn entity_id(c: &mut Compound, cx: Ctx) {
    if !cx.runs(705_0) {
        return;
    }
    let Some(mut id) = get_str(c, "id").map(str::to_owned) else {
        return;
    };
    // `EntityZombieVillagerTypeFix`.
    if cx.runs(502_0) && id == "Zombie" && bool_or(c.get("IsVillager"), false) {
        if c.get("ZombieType").is_none() {
            let kind = match int_or(c.get("VillagerProfession"), 0) {
                profession @ 0..=4 => profession.saturating_add(1),
                _ => 0,
            };
            c.insert("ZombieType", kind);
        }
        c.remove("IsVillager");
    }
    let split = |id: &mut String, new: &str| new.clone_into(id);
    // `EntityElderGuardianSplitFix`.
    if cx.runs(700_0) && id == "Guardian" && bool_or(c.get("Elder"), false) {
        split(&mut id, "ElderGuardian");
    }
    // `EntitySkeletonSplitFix`.
    if cx.runs(701_0) && id == "Skeleton" {
        match int_or(c.get("SkeletonType"), 0) {
            1 => split(&mut id, "WitherSkeleton"),
            2 => split(&mut id, "Stray"),
            _ => {}
        }
    }
    // `EntityZombieSplitFix`.
    if cx.runs(702_0) && id == "Zombie" {
        match int_or(c.remove("ZombieType").as_ref(), 0) {
            kind @ 1..=5 => {
                split(&mut id, "ZombieVillager");
                c.insert("Profession", kind.saturating_sub(1));
            }
            6 => split(&mut id, "Husk"),
            _ => {}
        }
    }
    // `EntityHorseSplitFix`.
    if cx.runs(703_0) && id == "EntityHorse" {
        let new = match int_or(c.remove("Type").as_ref(), 0) {
            1 => "Donkey",
            2 => "Mule",
            3 => "ZombieHorse",
            4 => "SkeletonHorse",
            _ => "Horse",
        };
        split(&mut id, new);
    }
    match new_id(ENTITY_IDS, &id) {
        Some(new) => c.insert("id", new),
        None => c.insert("id", id),
    }
}

/// The item fixes of these versions (`id` is namespaced).
pub(super) fn item(c: &mut Compound, key: i32) {
    let Some(id) = get_str(c, "id").map(str::to_owned) else {
        return;
    };
    match (key, id.as_str()) {
        (502_0, "minecraft:cooked_fished") => c.insert("id", "minecraft:cooked_fish"),
        (804_0, "minecraft:banner") => banner_color(c),
        // `ItemWaterPotionFix`.
        (
            806_0,
            "minecraft:potion"
            | "minecraft:splash_potion"
            | "minecraft:lingering_potion"
            | "minecraft:tipped_arrow",
        ) => {
            if c.get("tag").is_none() {
                c.insert("tag", Compound::new());
            }
            if let Some(tag) = compound_mut(c, "tag")
                && get_str(tag, "Potion").is_none()
            {
                tag.insert("Potion", "minecraft:water");
            }
        }
        // `ItemShulkerBoxColorFix`.
        (813_0, "minecraft:shulker_box") => {
            if let Some(tag) = compound_mut(c, "tag")
                && let Some(block_entity) = compound_mut(tag, "BlockEntityTag")
                && let Some(color) = block_entity.remove("Color")
                && let Some(name) = usize::try_from(int_or(Some(&color), 0).rem_euclid(16))
                    .ok()
                    .and_then(|color| SHULKER_BOXES.get(color))
            {
                c.insert("id", *name);
            }
        }
        (820_0, "minecraft:totem") => c.insert("id", "minecraft:totem_of_undying"),
        // `BedItemColorFix`.
        (1125_0, "minecraft:bed") if int_or(c.get("Damage"), 0) == 0 => c.insert("Damage", 14i16),
        _ => {}
    }
}

/// `ItemBannerColorFix`: the base color of the block entity becomes the damage value.
fn banner_color(c: &mut Compound) {
    let Some(tag) = compound_mut(c, "tag") else {
        return;
    };
    // Items the inventory's middle click made (`(+NBT)`) keep the base color.
    let picked = match tag.get("display") {
        Some(Tag::Compound(display)) if display.len() == 1 => match display.get("Lore") {
            Some(Tag::List(lore)) => {
                matches!(lore.0.as_slice(), [Tag::String(line)] if line == "(+NBT")
            }
            _ => false,
        },
        _ => false,
    };
    let Some(block_entity) = compound_mut(tag, "BlockEntityTag") else {
        return;
    };
    let Some(base) = block_entity
        .get("Base")
        .filter(|base| number(base).is_some())
    else {
        return;
    };
    let damage = i16::try_from(int_or(Some(base), 0) & 15).unwrap_or(0);
    if !picked {
        block_entity.remove("Base");
    }
    c.insert("Damage", damage);
}
