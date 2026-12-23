//! The transformers a `STRUCTURE_GENERATE` handler adds to the structure's part in the chunk.

use std::ffi::c_void;

use soulshale_abi::worldgen::StructureTransformer;
use soulshale_abi::{self as abi, BlockPos, Bool, Status, Str, TextOut, status};

use super::StructureGenerateEvent;
use crate::entry::{Handover, drop_box, guard};
use crate::error::Result;
use crate::text::str;
use crate::{BlockState, raw};

/// What happens with an entity a structure is about to add
/// ([`StructureGenerateEvent::transform_entities`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntityChange {
    /// It is added as it is.
    Keep,
    /// It is left out.
    Remove,
    /// It is added with this SNBT instead.
    Replace(String),
}

type Block = dyn Fn(BlockPos, BlockState, BlockState) -> BlockState + Send + Sync;
type Entity = dyn Fn(&str) -> EntityChange + Send + Sync;

unsafe extern "C" fn block(
    user: *mut c_void,
    pos: BlockPos,
    current: abi::BlockState,
    world: abi::BlockState,
    out: *mut abi::BlockState,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the function's box; `out` is valid for the call.
        let (f, out) = unsafe { (&*user.cast::<Box<Block>>(), out.as_mut()) };
        let Some(out) = out else {
            return status::INVALID_ARGUMENT;
        };
        *out = f(pos, BlockState(current), BlockState(world)).0;
        status::OK
    })
}

unsafe extern "C" fn entity(
    user: *mut c_void,
    data: Str,
    data_out: *const TextOut,
    keep: *mut Bool,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the function's box; the text and the out records are valid for the
        // call.
        let (f, data, data_out, keep) = unsafe {
            (
                &*user.cast::<Box<Entity>>(),
                str(data),
                data_out.as_ref(),
                keep.as_mut(),
            )
        };
        let (Some(data_out), Some(keep)) = (data_out, keep) else {
            return status::INVALID_ARGUMENT;
        };
        match f(data) {
            EntityChange::Keep => {}
            EntityChange::Remove => *keep = Bool::from(false),
            EntityChange::Replace(data) => {
                let (data, format) = (Str::new(&data), abi::text_format::PLAIN);
                // SAFETY: the host's function takes its own state and the text for the call.
                unsafe { (data_out.set)(data_out.state, data, format) };
            }
        }
        status::OK
    })
}

fn transform<T>(f: T, set: impl FnOnce(&mut StructureTransformer)) -> Result<()> {
    let user = Handover::new(f);
    let mut spec = StructureTransformer {
        size: abi::size_of::<StructureTransformer>(),
        user: user.user(),
        block: None,
        entity: None,
        drop: Some(drop_box::<T>),
    };
    set(&mut spec);
    // SAFETY: the functions match `user`, which stays valid until the host drops it.
    user.settle(unsafe { raw::worldgen::transform(&spec) })
}

impl StructureGenerateEvent<'_> {
    /// Changes the blocks the structure places in this chunk: `f` gets the position, the block
    /// about to be placed (after the transformers added before) and the one that is there now,
    /// and returns the block to place. It runs on the world generation threads, on many at once,
    /// without a world: calls that need one are refused there.
    pub fn transform_blocks(
        &mut self,
        f: impl Fn(BlockPos, BlockState, BlockState) -> BlockState + Send + Sync + 'static,
    ) -> Result<()> {
        let f: Box<Block> = Box::new(f);
        transform(f, |spec| spec.block = Some(block))
    }

    /// Changes the entities the structure adds in this chunk: `f` gets the SNBT of each, with
    /// `id` and `Pos`. It runs as the function of [`Self::transform_blocks`] does.
    pub fn transform_entities(
        &mut self,
        f: impl Fn(&str) -> EntityChange + Send + Sync + 'static,
    ) -> Result<()> {
        let f: Box<Entity> = Box::new(f);
        transform(f, |spec| spec.entity = Some(entity))
    }
}
