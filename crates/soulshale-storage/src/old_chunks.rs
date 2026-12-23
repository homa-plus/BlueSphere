//! Single records from before 1.20 in worlds a newer version has opened since: Vanilla upgrades
//! them when they load, and so does the codec, on the compute pool. They take the two stages of
//! the upgrade of whole worlds ([`crate::old_world`], `docs/architecture/world-upgrade.md`).
//!
//! What cannot be converted safely fails with [`TooOldRecord`]: the chunk stays unloaded and its
//! records stay on disk as they are.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_chunk::store::TooOldRecord;
use soulshale_data::names;
use soulshale_data::registry::{BLOCK, BLOCK_ENTITY_TYPE, ENTITY_TYPE};
use soulshale_nbt::{Compound, Tag};

use crate::datafix::pre120::{self, ChunkContext, Fix, Refusal};
use crate::datafix::{self, data_version};

/// Whether chunks from before 1.20 are upgraded when they load (`storage.upgrade-old-worlds`),
/// and the generator types their fixes need. The default refuses them.
///
/// Entity and POI records follow their chunk and have no switch: a chunk of a newer version may
/// have older ones, which Vanilla only writes again when they change.
#[derive(Clone, Debug, Default)]
pub struct OldChunks {
    generators: Option<Arc<BTreeMap<String, String>>>,
}

impl OldChunks {
    /// Old chunks are upgraded. `generators`: the generator type of each dimension
    /// (`minecraft:noise`, ...); one that is missing counts as `minecraft:noise`.
    pub fn upgraded(generators: impl IntoIterator<Item = (String, String)>) -> OldChunks {
        OldChunks {
            generators: Some(Arc::new(generators.into_iter().collect())),
        }
    }

    /// Upgrades the chunk record `root` from before 1.20 to this version, or refuses it.
    pub(crate) fn upgrade(
        &self,
        pos: ChunkPos,
        root: &mut Compound,
        dimension: &str,
    ) -> io::Result<()> {
        let version = data_version(root);
        self.fix(root, dimension)
            .map_err(|refusal| refused(pos, version, refusal))
    }

    fn fix(&self, root: &mut Compound, dimension: &str) -> Fix {
        let Some(generators) = &self.generators else {
            return Err(Refusal(
                "chunks from before 1.20 are not upgraded while `storage.upgrade-old-worlds` is off"
                    .to_owned(),
            ));
        };
        let generator = generators
            .get(dimension)
            .map_or(names::worldgen::chunk_generator::NOISE, String::as_str);
        let context = ChunkContext {
            dimension,
            generator,
        };
        pre120::upgrade_chunk(root, context)?;
        datafix::upgrade_chunk(root, dimension);
        check_chunk(root)
    }
}

/// Upgrades an entity record from before 1.20 to this version, or refuses it.
pub(crate) fn upgrade_entities(pos: ChunkPos, root: &mut Compound) -> io::Result<()> {
    let version = data_version(root);
    pre120::upgrade_entity_chunk(root)
        .and_then(|()| {
            datafix::upgrade_entity_chunk(root);
            check_entities(list(root, "Entities"))
        })
        .map_err(|refusal| refused(pos, version, refusal))
}

/// Upgrades a POI record from before 1.20 to 1.20, after which no fix changes POI, or refuses
/// it.
pub(crate) fn upgrade_poi(pos: ChunkPos, root: &mut Compound) -> io::Result<()> {
    let version = poi_version(root);
    pre120::upgrade_poi_chunk(root).map_err(|refusal| refused(pos, version, refusal))
}

/// The data version of a POI record; one without counts as 1945, like in `SectionStorage`.
pub(crate) fn poi_version(root: &Compound) -> i64 {
    root.get("DataVersion")
        .and_then(Tag::as_i64)
        .unwrap_or(1945)
}

fn refused(pos: ChunkPos, data_version: i64, refusal: Refusal) -> io::Error {
    TooOldRecord {
        pos,
        data_version,
        reason: refusal.0,
    }
    .into_error()
}

pub(crate) fn list<'a>(c: &'a Compound, key: &str) -> &'a [Tag] {
    match c.get(key) {
        Some(Tag::List(list)) => &list.0,
        _ => &[],
    }
}

/// The name of a block state, entity or block entity id (`id`, before 26.2 `Name`).
fn name_of<'a>(c: &'a Compound, key: &str) -> &'a str {
    c.get(key).and_then(Tag::as_str).unwrap_or("")
}

/// Refuses a chunk of the current version with blocks, block entities or entities this server
/// does not know: they would be lost (a modded world, or data no fix covers).
pub(crate) fn check_chunk(root: &Compound) -> Result<(), Refusal> {
    for section in list(root, "sections").iter().filter_map(Tag::as_compound) {
        let palette = section
            .get("block_states")
            .and_then(Tag::as_compound)
            .map_or(&[][..], |states| list(states, "palette"));
        for state in palette.iter().filter_map(Tag::as_compound) {
            let name = match name_of(state, "id") {
                "" => name_of(state, "Name"),
                name => name,
            };
            if BLOCK.id(name).is_none() {
                return Err(Refusal(format!("unknown block {name:?}")));
            }
        }
    }
    for block_entity in list(root, "block_entities")
        .iter()
        .filter_map(Tag::as_compound)
    {
        let id = name_of(block_entity, "id");
        // `DUMMY` marks a block entity a proto chunk creates from its block later.
        if id != "DUMMY" && BLOCK_ENTITY_TYPE.id(id).is_none() {
            return Err(Refusal(format!("unknown block entity {id:?}")));
        }
    }
    check_entities(list(root, "entities"))
}

/// Refuses entities (with their passengers) of types this server does not know.
pub(crate) fn check_entities(entities: &[Tag]) -> Result<(), Refusal> {
    for entity in entities.iter().filter_map(Tag::as_compound) {
        let id = name_of(entity, "id");
        if ENTITY_TYPE.id(id).is_none() {
            return Err(Refusal(format!("unknown entity {id:?}")));
        }
        check_entities(list(entity, "Passengers"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk_nbt::{read_entities, read_poi, tests::codec};
    use soulshale_nbt::List;

    const POS: ChunkPos = ChunkPos { x: 3, z: -2 };

    fn chunk(version: i32, block: &str) -> Compound {
        let states = Compound::new().with(
            "palette",
            List(vec![Tag::Compound(Compound::new().with("Name", block))]),
        );
        let section = Compound::new()
            .with("Y", 4_i32)
            .with("block_states", states);
        Compound::new()
            .with("DataVersion", version)
            .with("xPos", POS.x)
            .with("zPos", POS.z)
            .with("Status", "full")
            .with("sections", List(vec![Tag::Compound(section)]))
    }

    fn reason<T>(result: io::Result<T>) -> String {
        let error = result.err().expect("refused");
        TooOldRecord::of(&error).expect("old").reason.clone()
    }

    /// A 1.19.4 chunk loads upgraded; with the switch off, from before 1.12 or with a block of
    /// a mod it is refused.
    #[test]
    fn old_chunks_are_upgraded_or_refused() {
        let refusing = codec(&[]);
        let codec = codec(&[]).with_old_chunks(OldChunks::upgraded([]));
        let grass = chunk(3337, "minecraft:grass_block");
        let mut nbt = Vec::new();
        soulshale_nbt::write::write_named("", &grass, &mut nbt).unwrap();
        let read = codec.read_bytes(POS, &nbt).unwrap();
        assert!(read.upgraded);
        assert_eq!(read.value.status, soulshale_chunk::ChunkStatus::Full);
        let written = codec.write(&read.value).unwrap();
        assert!(format!("{written:?}").contains("minecraft:grass_block"));
        assert!(reason(refusing.read(POS, &grass)).contains("upgrade-old-worlds"));
        assert!(reason(codec.read(POS, &chunk(922, "minecraft:stone"))).contains("922"));
        assert!(reason(codec.read(POS, &chunk(3337, "mod:ore"))).contains("mod:ore"));
    }

    /// Entities of a mod refuse an old record; an old POI record gets the fixes, also without
    /// a `DataVersion`.
    #[test]
    fn old_entities_and_poi_are_upgraded_or_refused() {
        let entities = |id: &str| {
            Compound::new().with("DataVersion", 3337_i32).with(
                "Entities",
                List(vec![Tag::Compound(Compound::new().with("id", id))]),
            )
        };
        let read = read_entities(POS, &entities("minecraft:cow")).unwrap();
        assert!(read.upgraded && read.value.len() == 1);
        assert!(reason(read_entities(POS, &entities("mod:cow"))).contains("mod:cow"));

        let record = Compound::new()
            .with("type", "minecraft:bee_hive")
            .with("free_tickets", 0_i32)
            .with("pos", vec![1, 2, 3]);
        let root = Compound::new().with("4", List(vec![Tag::Compound(record)]));
        let poi = read_poi(POS, root).unwrap();
        assert!(poi.upgraded);
        assert!(poi.value.windows(7).any(|w| w == b"beehive"));
    }
}
