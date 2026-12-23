// Copyright Hannes Thöne. Licensed under the Apache License, Version 2.0.
package dev.soulshale.extractor.golden;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtUtils;
import net.minecraft.nbt.TagParser;
import net.minecraft.util.datafix.DataFixTypes;
import net.minecraft.util.datafix.DataFixers;

/**
 * Structure files of old versions ({@code file}, SNBT) and what the data fixers make of them when
 * {@code StructureTemplateManager} reads them ({@code upgraded}). The old equipment lists are left
 * out: the fixers keep them unread beside the new {@code equipment}.
 */
public final class StructureUpgradeGoldens {
  /** Without a data version, as the files inside Minecraft up to 1.12 (counts as 500). */
  private static final String NO_VERSION = """
      {size:[1,1,1],palette:[{Name:"minecraft:stone_slab",Properties:{variant:"stone",half:"bottom"}},
      {Name:"minecraft:planks",Properties:{variant:"birch"}},
      {Name:"minecraft:standing_sign",Properties:{rotation:"3"}}],
      blocks:[{pos:[0,0,0],state:0,nbt:{id:"Chest",CustomName:"Old",Items:[
      {Slot:0b,id:"minecraft:banner",Count:1b,Damage:0s,tag:{BlockEntityTag:{Base:4,Patterns:[{Pattern:"cr",Color:1}]}}},
      {Slot:1b,id:"minecraft:potion",Count:1b,Damage:0s},{Slot:2b,id:"minecraft:bed",Count:1b,Damage:0s},
      {Slot:3b,id:"minecraft:cooked_fished",Count:1b},{Slot:4b,id:"minecraft:stone",Count:2b,Damage:3s},
      {Slot:5b,id:"minecraft:spawn_egg",Count:1b,tag:{EntityTag:{id:"Pig"}}}]}},
      {pos:[0,0,0],state:0,nbt:{id:"MobSpawner",SpawnData:{id:"Zombie",ZombieType:6},
      SpawnPotentials:[{Weight:1,Entity:{id:"Skeleton",SkeletonType:2b}},{Weight:2,Entity:{id:"Guardian",Elder:1b}}]}},
      {pos:[0,0,0],state:0,nbt:{id:"RecordPlayer",RecordItem:{id:"minecraft:record_cat",Count:1b}}},
      {pos:[0,0,0],state:0,nbt:{id:"FlowerPot",Item:"minecraft:sapling",Data:1}},
      {pos:[0,0,0],state:0,nbt:{id:"Sign",Text1:'{"text":"hi"}'}},
      {pos:[0,0,0],state:0,nbt:{id:"minecraft:hopper",Items:[{Slot:0b,id:"minecraft:bed",Count:1b}]}}],
      entities:[{pos:[0d,0d,0d],nbt:{id:"Zombie",IsVillager:1b,VillagerProfession:2}},
      {pos:[0d,0d,0d],nbt:{id:"Zombie",ZombieType:6}},{pos:[0d,0d,0d],nbt:{id:"Skeleton",SkeletonType:1b}},
      {pos:[0d,0d,0d],nbt:{id:"Guardian",Elder:1b}},
      {pos:[0d,0d,0d],nbt:{id:"EntityHorse",Type:1,ChestedHorse:1b,Items:[{Slot:2b,id:"minecraft:bed",Count:1b}]}},
      {pos:[0d,0d,0d],nbt:{id:"Shulker",AttachFace:1b}},{pos:[0d,0d,0d],nbt:{id:"PigZombie"}},
      {pos:[0d,0d,0d],nbt:{id:"MinecartChest",Items:[{Slot:0b,id:"minecraft:potion",Count:1b}]}},
      {pos:[0d,0d,0d],nbt:{id:"minecraft:pig"}}]}""";

  private static final String V1_11 = """
      {DataVersion:819,size:[1,1,1],palette:[{Name:"minecraft:purple_shulker_box",Properties:{facing:"up"}}],
      blocks:[{pos:[0,0,0],state:0,nbt:{id:"minecraft:shulker_box",Items:[{Slot:0b,id:"minecraft:totem",Count:1b}]}}],
      entities:[]}""";

  private static final String V1_12 = """
      {DataVersion:1343,size:[1,1,1],palettes:[[{Name:"minecraft:wool",Properties:{color:"red"}},{Name:"minecraft:bed"}],
      [{Name:"minecraft:wall_sign",Properties:{facing:"north"}},{Name:"minecraft:portal",Properties:{axis:"x"}}]],
      blocks:[{pos:[0,0,0],state:0,nbt:{id:"minecraft:bed",color:14}},{pos:[0,0,0],state:0,nbt:{id:"minecraft:noteblock",note:7b}},
      {pos:[0,0,0],state:0,nbt:{id:"minecraft:banner",Base:4,Patterns:[{Pattern:"cr",Color:1}],CustomName:"Flag"}},
      {pos:[0,0,0],state:0,nbt:{id:"minecraft:chest",Items:[{Slot:0b,id:"minecraft:dye",Damage:4s,Count:8b},
      {Slot:1b,id:"minecraft:diamond_sword",Damage:5s,Count:1b,tag:{display:{Name:"Blade"},ench:[{id:16s,lvl:5s}]}}]}}],
      entities:[{pos:[0d,0d,0d],nbt:{id:"minecraft:item_frame",Facing:1b,Item:{id:"minecraft:wool",Damage:14s,Count:1b}}},
      {pos:[0d,0d,0d],nbt:{id:"minecraft:villager_golem",CustomName:"Iron"}},
      {pos:[0d,0d,0d],nbt:{id:"minecraft:falling_block",Block:"minecraft:concrete_powder",Data:3b}}]}""";

  /** 1.13.2 to 1.15.2: the sign and the slab are renamed by 1.14. */
  private static final String[] FLATTENED = {
    """
      {DataVersion:1631,size:[1,1,1],palette:[{Name:"minecraft:sign",Properties:{rotation:"3"}},
      {Name:"minecraft:stone_slab",Properties:{type:"bottom"}},{Name:"minecraft:stone"}],
      blocks:[{pos:[0,0,0],state:0,nbt:{id:"minecraft:sign",Text1:'{"text":"hi"}'}},
      {pos:[0,0,0],state:1,nbt:{id:"minecraft:chest",Items:[{Slot:0b,id:"minecraft:sign",Count:1b},
      {Slot:1b,id:"minecraft:cactus_green",Count:1b,tag:{display:{Lore:["old"]}}}]}}],
      entities:[{pos:[0d,0d,0d],nbt:{id:"minecraft:ocelot",CatType:1}},
      {pos:[0d,0d,0d],nbt:{id:"minecraft:villager",Profession:1,Career:1,CareerLevel:2}}]}""",
    """
      {DataVersion:1976,size:[1,1,1],palette:[{Name:"minecraft:cobblestone_wall",Properties:{east:"true",west:"false",up:"true"}},
      {Name:"minecraft:jigsaw",Properties:{facing:"up"}},{Name:"minecraft:grass_path"}],
      blocks:[{pos:[0,0,0],state:1,nbt:{id:"minecraft:jigsaw",attachement_type:"minecraft:bottom",
      target_pool:"minecraft:empty",final_state:"minecraft:grass_path"}}],
      entities:[{pos:[0d,0d,0d],nbt:{id:"minecraft:zombie_pigman",Anger:0s}}]}""",
    """
      {DataVersion:2230,size:[1,1,1],palette:[{Name:"minecraft:redstone_wire",Properties:{east:"none",west:"none",north:"up",south:"none"}},
      {Name:"minecraft:cauldron",Properties:{level:"2"}}],
      blocks:[{pos:[0,0,0],state:0,nbt:{id:"minecraft:skull",Owner:{Name:"N",Id:"069a79f4-44e9-4726-a5be-fca90e38aaf5"}}},
      {pos:[0,0,0],state:0,nbt:{id:"minecraft:beehive",Bees:[{EntityData:{id:"minecraft:bee"},TicksInHive:0,MinOccupationTicks:100}]}}],
      entities:[{pos:[0d,0d,0d],nbt:{id:"minecraft:wolf",UUIDMost:5L,UUIDLeast:6L,OwnerUUID:"069a79f4-44e9-4726-a5be-fca90e38aaf5"}}]}"""
  };

  private StructureUpgradeGoldens() {}

  public static JsonElement extract() throws Exception {
    JsonArray files = new JsonArray();
    files.add(upgrade(NO_VERSION));
    files.add(upgrade(V1_11));
    files.add(upgrade(V1_12));
    for (String file : FLATTENED) {
      files.add(upgrade(file));
    }
    return files;
  }

  private static JsonObject upgrade(String snbt) throws Exception {
    CompoundTag file = TagParser.parseCompoundFully(snbt);
    JsonObject out = new JsonObject();
    out.addProperty("file", file.toString());
    out.addProperty("upgraded", DataFixTypes.STRUCTURE.updateToCurrentVersion(
        DataFixers.getDataFixer(), file, NbtUtils.getDataVersion(file, 500)).toString());
    return out;
  }
}
