//! [`MapCanvas`]: what a plugin draws on a map ([`PlayerView::map`]).

use soulshale_abi as abi;
use soulshale_abi::client::{self as raw_client, MapUpdate, map_update_flag};

use crate::error::Result;
use crate::key::Key;
use crate::raw;
use crate::text::Text;
use crate::view::PlayerView;

/// A cursor on a map.
#[derive(Clone, Debug)]
pub struct MapCursor {
    /// Its type (`minecraft:map_decoration_type`, e.g. `minecraft:player`).
    pub kind: Key,
    /// X on the map, -128 to 127 (two steps per pixel).
    pub x: i32,
    /// Z on the map, -128 to 127.
    pub z: i32,
    /// Its rotation in 16ths of a full turn, 0 to 15.
    pub rotation: u32,
    /// Its label; an empty text for none.
    pub name: Text,
}

/// The pixels and cursors a plugin draws on a map (Bukkit's `MapRenderer`s). What is not set
/// stays as the client has it.
///
/// ```no_run
/// # use soulshale_plugin::{MapCanvas, prelude::*};
/// # fn f(player: Player, map: i32) -> Result<()> {
/// let red = [18; 16 * 16];
/// player.view().map(map, &MapCanvas::new().pixels(0, 0, 16, &red))
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct MapCanvas<'a> {
    scale: u32,
    locked: bool,
    corner: (u32, u32),
    width: u32,
    colors: &'a [u8],
    cursors: Option<&'a [MapCursor]>,
}

impl<'a> MapCanvas<'a> {
    /// An empty update of a map of scale 0.
    #[must_use]
    pub fn new() -> MapCanvas<'a> {
        MapCanvas::default()
    }

    /// The scale the client shows, 0 to 4.
    #[must_use]
    pub const fn scale(mut self, scale: u32) -> MapCanvas<'a> {
        self.scale = scale;
        self
    }

    /// Whether the client shows the map as locked.
    #[must_use]
    pub const fn locked(mut self, locked: bool) -> MapCanvas<'a> {
        self.locked = locked;
        self
    }

    /// The pixels of an area from the column `x` and the row `z` (0 to 127): map colour ids, row
    /// by row, `width` to a row. A last row that is not full is refused with
    /// [`ErrorCode::InvalidArgument`](crate::ErrorCode::InvalidArgument), and so is an area
    /// beyond the map.
    #[must_use]
    pub const fn pixels(mut self, x: u32, z: u32, width: u32, colors: &'a [u8]) -> MapCanvas<'a> {
        self.corner = (x, z);
        self.width = width;
        self.colors = colors;
        self
    }

    /// The cursors that replace the client's; an empty list removes them.
    #[must_use]
    pub const fn cursors(mut self, cursors: &'a [MapCursor]) -> MapCanvas<'a> {
        self.cursors = Some(cursors);
        self
    }
}

impl PlayerView<'_> {
    /// Shows what the plugin draws on the map with id `map`. The server's own updates overwrite
    /// it unless the plugin draws that map ([`raw::maps::set_plugin_drawn`]).
    pub fn map(&self, map: i32, canvas: &MapCanvas<'_>) -> Result<()> {
        let cursors: Vec<raw_client::MapCursor> = canvas
            .cursors
            .unwrap_or_default()
            .iter()
            .map(|c| raw_client::MapCursor {
                kind: c.kind.raw(),
                x: c.x,
                z: c.z,
                rotation: c.rotation,
                name: c.name.raw(),
            })
            .collect();
        let mut flags = 0;
        if canvas.locked {
            flags |= map_update_flag::LOCKED;
        }
        if !canvas.colors.is_empty() {
            flags |= map_update_flag::COLORS;
        }
        if canvas.cursors.is_some() {
            flags |= map_update_flag::CURSORS;
        }
        let rows = canvas.colors.len() / (canvas.width.max(1) as usize);
        let spec = MapUpdate {
            size: abi::size_of::<MapUpdate>(),
            flags,
            scale: canvas.scale,
            x: canvas.corner.0,
            z: canvas.corner.1,
            width: canvas.width,
            height: u32::try_from(rows).unwrap_or(u32::MAX),
            colors: abi::Items::new(canvas.colors),
            cursors: abi::Items::new(&cursors),
        };
        // SAFETY: every pointer in the record is borrowed for the call.
        self.with_viewers(|viewers| unsafe { raw::client::map_update(map, &spec, viewers) })
    }
}
