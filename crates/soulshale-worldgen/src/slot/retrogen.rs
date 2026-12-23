//! The structures of a chunk of an older version while its steps build below its terrain
//! ([`Retrogen`]). Their starts are kept as they are stored: today's generator would place others.

use soulshale_chunk::slots::{self, Retrogen};
use soulshale_nbt::{Compound, List, Tag};

use soulshale_base::ChunkPos;

use super::{Neighbours, VanillaChunkGenerator, extra};
use crate::proto::ProtoChunk;
use crate::structure::StructureId;
use crate::structure::start::REFERENCE_RANGE;
use crate::template::BoundingBox;

impl VanillaChunkGenerator {
    /// The structures that start in the old terrain of a chunk, by its stored tags.
    pub(super) fn old_structures(&self, chunk: &slots::ProtoChunk) -> Vec<StructureId> {
        let tags = extra(chunk);
        let generator = self.terrain.get();
        starts_in(tags.get("structures"))
            .into_iter()
            .flat_map(Compound::iter)
            .filter(|(_, start)| is_old(start))
            .filter_map(|(name, _)| generator.structures().structure_id(name))
            .collect()
    }

    /// `createReferences` for the starts old terrain around `target` still has: they are only
    /// known as stored, so the step over the generated starts does not see them.
    pub(super) fn refer_to_old_starts(
        &self,
        target: &slots::ProtoChunk,
        neighbours: &Neighbours<'_>,
        proto: &mut ProtoChunk,
    ) {
        let center = target.pos;
        let generator = self.terrain.get();
        let structures = generator.structures();
        for dx in -REFERENCE_RANGE..=REFERENCE_RANGE {
            for dz in -REFERENCE_RANGE..=REFERENCE_RANGE {
                let source = ChunkPos::new(center.x + dx, center.z + dz);
                let chunk = match (dx, dz) {
                    (0, 0) => Some(target),
                    _ => neighbours.get(source),
                };
                let Some(chunk) = chunk.filter(|chunk| ends_at_zero(chunk) && has_pieces(chunk))
                else {
                    continue;
                };
                let tags = extra(chunk);
                for (name, start) in starts_in(tags.get("structures"))
                    .into_iter()
                    .flat_map(Compound::iter)
                    .filter(|(_, start)| is_old(start))
                {
                    let (Some(id), Some(bounds)) = (structures.structure_id(name), bounds(start))
                    else {
                        continue;
                    };
                    let (min_x, min_z) = (center.min_block_x(), center.min_block_z());
                    if structures
                        .structure(id)
                        .adjust_bounding_box(bounds)
                        .intersects_xz(min_x, min_z, min_x + 15, min_z + 15)
                    {
                        proto.add_reference(id, source.as_long());
                    }
                }
            }
        }
    }
}

/// Whether the stored tags can hold a start with pieces, without parsing them: most chunks have
/// none.
fn has_pieces(chunk: &slots::ProtoChunk) -> bool {
    const CHILDREN: &[u8] = b"Children";
    chunk
        .extra
        .as_ref()
        .is_some_and(|bytes| bytes.windows(CHILDREN.len()).any(|name| name == CHILDREN))
}

/// The box around the pieces of a stored start.
fn bounds(start: &Tag) -> Option<BoundingBox> {
    pieces(start)?
        .iter()
        .filter_map(piece_box)
        .map(|[min_x, min_y, min_z, max_x, max_y, max_z]| {
            BoundingBox::new(min_x, min_y, min_z, max_x, max_y, max_z)
        })
        .reduce(|mut all, piece| {
            all.encapsulate(&piece);
            all
        })
}

/// Whether the terrain of a chunk came from a version whose overworld ended at Y 0. The pieces
/// of the structures that start in it are not known: only starts below it can be made again.
pub(super) fn ends_at_zero(chunk: &slots::ProtoChunk) -> bool {
    chunk.retrogen.is_some()
        || chunk
            .blending
            .as_ref()
            .is_some_and(|old| old.min_section == 0)
}

/// Adds the starts of `stored` (a chunk's `structures`) that `structures` lacks.
pub(super) fn keep_old_starts(structures: &mut Compound, stored: Option<&Tag>) {
    let Some(Tag::Compound(mut starts)) = structures.remove("starts") else {
        return;
    };
    for (name, start) in starts_in(stored).into_iter().flat_map(Compound::iter) {
        if starts.get(name).is_none() && is_old(start) {
            starts.insert(name, start.clone());
        }
    }
    structures.insert("starts", starts);
}

/// The `starts` of a stored `structures` tag.
fn starts_in(structures: Option<&Tag>) -> Option<&Compound> {
    structures?.as_compound()?.get("starts")?.as_compound()
}

/// Whether a stored start has pieces that are not whole below Y 0, where a chunk's old terrain
/// begins.
fn is_old(start: &Tag) -> bool {
    pieces(start).is_some_and(|pieces| {
        pieces.iter().any(|piece| {
            !matches!(piece_box(piece), Some([_, min_y, _, _, max_y, _])
                if min_y >= Retrogen::MIN_Y && max_y <= Retrogen::MAX_Y)
        })
    })
}

/// The pieces of a stored start (`Children`).
fn pieces(start: &Tag) -> Option<&[Tag]> {
    match start.as_compound()?.get("Children")? {
        Tag::List(List(pieces)) => Some(pieces),
        _ => None,
    }
}

/// The bounding box of a stored piece: its lowest and its highest corner.
fn piece_box(piece: &Tag) -> Option<[i32; 6]> {
    match piece.as_compound()?.get("BB")? {
        Tag::IntArray(bb) => bb.as_slice().try_into().ok(),
        _ => None,
    }
}
