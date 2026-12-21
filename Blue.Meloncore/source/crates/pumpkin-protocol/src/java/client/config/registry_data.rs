use std::io::{Cursor, Write};

use crate::{
    ClientPacket,
    codec::var_int::VarInt,
    packet::MultiVersionJavaPacket,
    ser::{NetworkWriteExt, WritingError},
};
use pumpkin_data::registry::RegistryEntryData;
use pumpkin_nbt::{Nbt, NbtCompound, tag::NbtTag};
use pumpkin_util::{resource_location::ResourceLocation, version::JavaMinecraftVersion};

pub struct CRegistryData<'a> {
    pub registry_id: &'a ResourceLocation,
    pub entries: &'a [RegistryEntryData],
}

impl MultiVersionJavaPacket for CRegistryData<'_> {
    fn to_id(version: JavaMinecraftVersion) -> i32 {
        if version >= JavaMinecraftVersion::V_1_20_5 {
            7
        } else {
            5
        }
    }
}

impl<'a> CRegistryData<'a> {
    #[must_use]
    pub const fn new(registry_id: &'a ResourceLocation, entries: &'a [RegistryEntryData]) -> Self {
        Self {
            registry_id,
            entries,
        }
    }
}

impl ClientPacket for CRegistryData<'_> {
    fn write_packet_data(
        &self,
        write: impl Write,
        version: &JavaMinecraftVersion,
    ) -> Result<(), WritingError> {
        let mut write = write;

        write.write_string(&self.registry_id.clone())?;
        write.write_var_int(&VarInt(self.entries.len() as i32))?;

        let registry = self.registry_id.as_str();
        let old_format = version < &JavaMinecraftVersion::V_26_3;

        for entry in self.entries {
            write.write_string(&entry.entry_id.clone())?;

            if let Some(data) = &entry.data {
                write.write_bool(true)?;
                if old_format {
                    let transformed =
                        transform_for_old_client(registry, entry.entry_id.as_str(), data);
                    write.write_all(&transformed).map_err(WritingError::IoError)?;
                } else {
                    write.write_all(data).map_err(WritingError::IoError)?;
                }
            } else {
                write.write_bool(false)?;
            }
        }

        Ok(())
    }
}

fn read_nbt(data: &[u8]) -> Option<Nbt> {
    let mut cursor = Cursor::new(data);
    let mut helper = pumpkin_nbt::deserializer::NbtReadHelperJava::new(&mut cursor);
    Nbt::read_unnamed(&mut helper).ok()
}

fn transform_for_old_client(registry: &str, entry_id: &str, data: &[u8]) -> bytes::Bytes {
    let r = registry.trim_start_matches("minecraft:");
    match r {
        "worldgen/biome" => transform_biome(data),
        "dimension_type" => transform_dimension_type(entry_id, data),
        "wolf_sound_variant" => transform_wolf_sound_variant(data),
        "trim_material" => transform_trim_material(entry_id, data),
        "enchantment" => transform_doubles_to_floats(data),
        "jukebox_song" => transform_doubles_to_floats(data),
        _ => bytes::Bytes::copy_from_slice(data),
    }
}

fn transform_biome(data: &[u8]) -> bytes::Bytes {
    let Some(mut doc) = read_nbt(data) else {
        return bytes::Bytes::copy_from_slice(data);
    };
    let root = &mut doc.root_tag;

    root.child_tags.remove("attributes");

    if let Some(NbtTag::Compound(effects)) = root.child_tags.get_mut("effects") {
        effects.child_tags.remove("dry_foliage_color");
    }

    doc.write_unnamed()
}

fn transform_dimension_type(entry_id: &str, data: &[u8]) -> bytes::Bytes {
    let Some(doc) = read_nbt(data) else {
        return bytes::Bytes::copy_from_slice(data);
    };
    let root = &doc.root_tag;
    let mut new = NbtCompound::new();

    for field in &[
        "ambient_light",
        "coordinate_scale",
        "has_ceiling",
        "has_skylight",
        "height",
        "infiniburn",
        "logical_height",
        "min_y",
        "monster_spawn_block_light_limit",
        "monster_spawn_light_level",
        "has_ender_dragon_fight",
    ] {
        if let Some(tag) = root.child_tags.get(*field) {
            new.child_tags.insert((*field).into(), tag.clone());
        }
    }

    if let Some(tag) = root.child_tags.get("has_fixed_time") {
        new.child_tags.insert("has_fixed_time".into(), tag.clone());
    }
    if let Some(tag) = root.child_tags.get("fixed_time") {
        new.child_tags.insert("fixed_time".into(), tag.clone());
    }

    let dim = entry_id.trim_start_matches("minecraft:");
    let (effects_str, natural, has_raids, piglin_safe, bed_works, respawn_anchor_works, ultrawarm) =
        match dim {
            "overworld" | "overworld_caves" => {
                ("minecraft:overworld", true, true, false, true, false, false)
            }
            "the_nether" => ("minecraft:nether", false, false, true, false, true, true),
            "the_end" => ("minecraft:the_end", false, false, false, false, false, false),
            _ => ("minecraft:overworld", true, true, false, true, false, false),
        };

    new.child_tags
        .insert("effects".into(), NbtTag::String(effects_str.into()));
    new.child_tags
        .insert("natural".into(), NbtTag::Byte(natural as i8));
    new.child_tags
        .insert("has_raids".into(), NbtTag::Byte(has_raids as i8));
    new.child_tags
        .insert("piglin_safe".into(), NbtTag::Byte(piglin_safe as i8));
    new.child_tags
        .insert("bed_works".into(), NbtTag::Byte(bed_works as i8));
    new.child_tags.insert(
        "respawn_anchor_works".into(),
        NbtTag::Byte(respawn_anchor_works as i8),
    );
    new.child_tags
        .insert("ultrawarm".into(), NbtTag::Byte(ultrawarm as i8));

    if !new.child_tags.contains_key("has_fixed_time") {
        let has_fixed = matches!(dim, "the_nether" | "the_end");
        new.child_tags
            .insert("has_fixed_time".into(), NbtTag::Byte(has_fixed as i8));
    }
    if !new.child_tags.contains_key("fixed_time") {
        let fixed: Option<i64> = match dim {
            "the_nether" => Some(18000),
            "the_end" => Some(6000),
            _ => None,
        };
        if let Some(ft) = fixed {
            new.child_tags
                .insert("fixed_time".into(), NbtTag::Long(ft));
        }
    }

    convert_doubles_in_compound(&mut new);
    Nbt::from(new).write_unnamed()
}

fn transform_wolf_sound_variant(data: &[u8]) -> bytes::Bytes {
    let Some(doc) = read_nbt(data) else {
        return bytes::Bytes::copy_from_slice(data);
    };
    let root = &doc.root_tag;
    let mut new = NbtCompound::new();

    if let Some(NbtTag::Compound(adult)) = root.child_tags.get("adult_sounds") {
        for (k, v) in &adult.child_tags {
            new.child_tags.insert(k.clone(), v.clone());
        }
    }

    Nbt::from(new).write_unnamed()
}

fn transform_trim_material(entry_id: &str, data: &[u8]) -> bytes::Bytes {
    let Some(doc) = read_nbt(data) else {
        return bytes::Bytes::copy_from_slice(data);
    };
    let root = &doc.root_tag;
    let mut new = NbtCompound::new();

    let asset_name = if let Some(NbtTag::String(palette_id)) = root.child_tags.get("palette_id") {
        palette_id
            .trim_start_matches("minecraft:trim/")
            .to_string()
    } else {
        entry_id.trim_start_matches("minecraft:").to_string()
    };

    new.child_tags
        .insert("asset_name".into(), NbtTag::String(asset_name.into()));

    if let Some(desc) = root.child_tags.get("description") {
        new.child_tags
            .insert("description".into(), desc.clone());
    }

    new.child_tags
        .insert("ingredient".into(), NbtTag::String("minecraft:air".into()));
    new.child_tags.insert(
        "override_armor_materials".into(),
        NbtTag::Compound(NbtCompound::new()),
    );

    Nbt::from(new).write_unnamed()
}

fn transform_doubles_to_floats(data: &[u8]) -> bytes::Bytes {
    let Some(mut doc) = read_nbt(data) else {
        return bytes::Bytes::copy_from_slice(data);
    };
    convert_doubles_in_compound(&mut doc.root_tag);
    doc.write_unnamed()
}

fn convert_doubles_in_compound(compound: &mut NbtCompound) {
    for tag in compound.child_tags.values_mut() {
        convert_doubles_in_tag(tag);
    }
}

fn convert_doubles_in_tag(tag: &mut NbtTag) {
    match tag {
        NbtTag::Double(v) => *tag = NbtTag::Float(*v as f32),
        NbtTag::Compound(c) => convert_doubles_in_compound(c),
        NbtTag::List(list) => {
            for item in list.iter_mut() {
                convert_doubles_in_tag(item);
            }
        }
        _ => {}
    }
}
