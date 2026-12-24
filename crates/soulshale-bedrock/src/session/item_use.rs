//! Uses of the held item on a block, as the Java client makes them.
//!
//! A Java client sends `use_item_on` for the block and, if neither the block nor the item took
//! that click, `use_item` right behind it: buckets, glass bottles, lily pads, frogspawn, boats
//! and spawn eggs in a liquid work only there. Bedrock makes one click on the block of it, so
//! the second packet comes from here. Other items (food, bows, thrown items) get a click in the
//! air of their own from the Bedrock client.

use soulshale_data::block::{BlockKind, BlockState, property};
use soulshale_data::item::{ItemId, ids};
use soulshale_protocol::packets::play::clientbound::GameMode;
use soulshale_protocol::packets::play::serverbound::{self as psb, Hand};
use soulshale_protocol::types::BlockPos;

use super::Session;
use super::combat::interactive;
use crate::entity;
use crate::items::Instance;
use crate::num::f32_of;

/// Client ticks in which another packet belongs to the same click: Bedrock sometimes sends a
/// click twice, or a click in the air behind the one on the block.
const SAME_CLICK_TICKS: u64 = 2;
/// Client ticks between two repeats of a held button.
const REPEAT_TICKS: u64 = 10;
/// Most uses waiting for their acknowledgement.
const PENDING_MAX: usize = 64;
/// How far a click stays away from the edges of the clicked face, so that the server's ray
/// hits the same face.
const EDGE: f32 = 0.01;

/// A click on a block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Click {
    pub pos: [i32; 3],
    pub face: i32,
    pub at: [f32; 3],
}

/// What decides whether a block reacts to the player.
#[derive(Debug, Clone, Copy)]
struct Player {
    mode: GameMode,
    hungry: bool,
}

/// The uses of items on blocks.
#[derive(Debug, Default)]
pub(super) struct BlockUses {
    /// The food bar is full: cake is not eaten.
    pub full: bool,
    /// The last click that used the held item on a block, with the item the client held.
    last: Option<(u64, Click, Instance)>,
    /// The tick of the last click that is done with the block: a click in the air behind it is
    /// no use of its own.
    done: Option<u64>,
    /// Uses whose outcome the client predicted: sequence, click and menu slot.
    pending: Vec<(i32, Click, usize)>,
}

impl BlockUses {
    pub(super) fn clear(&mut self) {
        *self = Self {
            full: self.full,
            ..Self::default()
        };
    }
}

fn bucket(item: ItemId) -> bool {
    item != ids::MILK_BUCKET && item != ids::POWDER_SNOW_BUCKET && item.name().ends_with("bucket")
}

/// Lily pads and frogspawn (`PlaceOnWaterBlockItem`): block items that `use` places.
pub(super) fn placed_on_water(item: ItemId) -> bool {
    item == ids::LILY_PAD || item == ids::FROGSPAWN
}

/// Whether Bedrock's click on a block uses the item for which Java needs `use_item`.
fn used_with_the_block(item: ItemId, liquid: bool) -> bool {
    let name = item.name();
    bucket(item)
        || item == ids::GLASS_BOTTLE
        || placed_on_water(item)
        || name.ends_with("_boat")
        || name.ends_with("_raft")
        // On other blocks `use_item_on` spawns the mob.
        || (liquid && name.ends_with("_spawn_egg"))
}

fn block_state(state: u32) -> Option<BlockState> {
    u16::try_from(state)
        .ok()
        .map(BlockState)
        .filter(|s| s.is_valid())
}

/// Whether the block takes a click with an item it has no special use for (`useWithoutItem`
/// succeeds).
fn reacts(s: BlockState, face: i32, player: Player) -> bool {
    use BlockKind as K;
    match s.block().info().kind {
        K::DoorBlock | K::TrapDoorBlock => !s.block().name().contains("iron_"),
        K::CaveVinesBlock | K::CaveVinesPlantBlock => s.flag(property::BERRIES),
        K::SweetBerryBushBlock => s.get(property::AGE).is_some_and(|a| a > 1),
        K::JukeboxBlock => s.flag(property::HAS_RECORD),
        K::ComposterBlock => s.get(property::LEVEL) == Some(8),
        K::RespawnAnchorBlock => s.get(property::CHARGES).is_some_and(|c| c > 0),
        K::ChiseledBookShelfBlock => at_front(s, face),
        K::CakeBlock | K::CandleCakeBlock => player.hungry,
        K::RepeaterBlock | K::ComparatorBlock | K::DaylightDetectorBlock => {
            player.mode != GameMode::Adventure
        }
        // Operators edit them, for others they are plain blocks.
        K::CommandBlock
        | K::StructureBlock
        | K::JigsawBlock
        | K::TestBlock
        | K::TestInstanceBlock
        | K::LightBlock => player.mode == GameMode::Creative,
        // Its sides ring, top and bottom do not.
        K::BellBlock => face >= 2,
        _ => interactive(u32::from(s.0)),
    }
}

/// Whether the block takes the click with one of the items of [`used_with_the_block`].
fn takes(s: BlockState, item: ItemId, face: i32, player: Player) -> bool {
    use BlockKind as K;
    match s.block().info().kind {
        // Mob buckets are emptied beside it.
        K::CauldronBlock | K::LayeredCauldronBlock | K::LavaCauldronBlock => [
            ids::BUCKET,
            ids::WATER_BUCKET,
            ids::LAVA_BUCKET,
            ids::GLASS_BOTTLE,
        ]
        .contains(&item),
        K::BeehiveBlock => item == ids::GLASS_BOTTLE,
        K::ComposterBlock if item == ids::LILY_PAD => true,
        K::ShelfBlock => at_front(s, face),
        K::CopperGolemStatueBlock | K::WeatheringCopperGolemStatueBlock => true,
        // `RedStoneOreBlock.useItemOn` succeeds for everything but blocks.
        K::RedStoneOreBlock => item.info().block == u16::MAX,
        K::VaultBlock => s.value_by_name("vault_state") == Some("active"),
        _ => reacts(s, face, player),
    }
}

/// Whether `face` is the front of the block.
fn at_front(s: BlockState, face: i32) -> bool {
    s.value_by_name("facing")
        == ["down", "up", "north", "south", "west", "east"]
            .get(usize::try_from(face).unwrap_or(usize::MAX))
            .copied()
}

fn relative(pos: [i32; 3], face: i32) -> [i32; 3] {
    let [x, y, z] = pos;
    match face {
        0 => [x, y.saturating_sub(1), z],
        1 => [x, y.saturating_add(1), z],
        2 => [x, y, z.saturating_sub(1)],
        3 => [x, y, z.saturating_add(1)],
        4 => [x.saturating_sub(1), y, z],
        _ => [x.saturating_add(1), y, z],
    }
}

/// Yaw and pitch of a look along `d`.
pub(super) fn rotation_along(d: [f64; 3]) -> (f32, f32) {
    let horizontal = (d[0] * d[0] + d[2] * d[2]).sqrt();
    (
        f32_of(d[2].atan2(d[0]).to_degrees() - 90.0),
        f32_of(-d[1].atan2(horizontal).to_degrees()),
    )
}

impl Session {
    /// The look from the eyes the server knows to the clicked point. The server finds the block
    /// of a `use_item` with a ray of its own; the look alone would miss it for a touch beside
    /// the middle of the screen, or where Bedrock's eyes are at another height.
    pub(super) fn aim(&self, c: Click) -> (f32, f32) {
        let Some(w) = &self.world else {
            return (0.0, 0.0);
        };
        let height = match w.me.pose {
            entity::POSE_SLEEPING | entity::POSE_DYING => 0.2,
            entity::POSE_FALL_FLYING | entity::POSE_SWIMMING | entity::POSE_SPIN_ATTACK => 0.4,
            entity::POSE_CROUCHING => 1.27,
            _ => super::EYE,
        } * f64::from(self.scale_attribute(w.java_id));
        let normal = match c.face {
            0 | 1 => 1,
            2 | 3 => 2,
            _ => 0,
        };
        let mut d = [0.0; 3];
        for (axis, d) in d.iter_mut().enumerate() {
            let at = c.at.get(axis).copied().unwrap_or(0.5);
            let at = if axis == normal {
                at
            } else {
                at.clamp(EDGE, 1.0 - EDGE)
            };
            let block = c.pos.get(axis).copied().unwrap_or(0);
            let feet = w.pos.get(axis).copied().unwrap_or(0.0);
            let eye = if axis == 1 { feet + height } else { feet };
            *d = f64::from(block) + f64::from(at) - eye;
        }
        rotation_along(d)
    }

    /// A click on a block with the main hand: the block's use, then the item's.
    pub(super) fn use_on_block(&mut self, c: Click, repeat: bool, held: &Instance) {
        let slot = 36 + usize::from(self.inv.selected);
        let stack = self.inv.slots.get(slot).map_or(0, |s| s.stack.item);
        let item = ItemId(stack);
        let state = self.blocks.get(c.pos).and_then(block_state);
        let sneaking = self.world.as_ref().is_some_and(|w| w.sneaking);
        let player = self.reacting_to();
        let liquid = state.is_some_and(|s| s.block().info().kind == BlockKind::LiquidBlock);
        let uses = stack != 0
            && used_with_the_block(item, liquid)
            // A sneaking player's block does not react to a click with an item.
            && state.is_some_and(|s| sneaking || !takes(s, item, c.face, player));
        let now = self.combat.ticks();
        self.block_uses.done = (uses
            || state.is_some_and(|s| (!sneaking || stack == 0) && reacts(s, c.face, player)))
        .then_some(now);
        if uses {
            let last = self.block_uses.last.replace((now, c, *held));
            let again = last.is_some_and(|(at, click, with)| {
                let since = now.saturating_sub(at);
                (since <= SAME_CLICK_TICKS
                    && !repeat
                    && (click.pos, click.face, with) == (c.pos, c.face, *held))
                    // A bucket would take back what the same press just placed.
                    || (repeat && since <= REPEAT_TICKS && bucket(item))
            });
            if again || self.outdated(slot, held) {
                self.correct(c, slot);
                return;
            }
        }
        // The Java client looks through liquids: a click on one is no click on a block.
        if !(uses && liquid) {
            let sequence = self.next_sequence();
            self.java_send(&psb::UseItemOn {
                hand: Hand::MainHand,
                pos: BlockPos {
                    x: c.pos[0],
                    y: c.pos[1],
                    z: c.pos[2],
                },
                face: c.face,
                cursor_x: c.at[0],
                cursor_y: c.at[1],
                cursor_z: c.at[2],
                inside: false,
                world_border_hit: false,
                sequence,
            });
            self.offhand_after_block_use(sequence, c);
        }
        if uses {
            let (y_rot, x_rot) = self.aim(c);
            let sequence = self.next_sequence();
            self.java_send(&psb::UseItem {
                hand: Hand::MainHand,
                sequence,
                y_rot,
                x_rot,
            });
            self.predicted_use(sequence, c, slot);
        }
    }

    fn reacting_to(&self) -> Player {
        let mode = self
            .world
            .as_ref()
            .map_or(GameMode::Survival, |w| w.game_mode);
        Player {
            mode,
            hungry: !self.block_uses.full || mode == GameMode::Creative,
        }
    }

    /// Whether the block of a click with the off hand takes its item.
    pub(super) fn takes_offhand(&self, state: u32, item: ItemId, face: i32) -> bool {
        self.world.as_ref().is_some_and(|w| !w.sneaking)
            && block_state(state).is_some_and(|s| takes(s, item, face, self.reacting_to()))
    }

    /// The client shows what it expects of the use `sequence` until the server answers.
    pub(super) fn predicted_use(&mut self, sequence: i32, c: Click, slot: usize) {
        if self.block_uses.pending.len() < PENDING_MAX {
            self.block_uses.pending.push((sequence, c, slot));
        }
    }

    /// Whether a click in the air belongs to the click on a block just before it, which the
    /// block or the item took already.
    pub(super) fn click_done(&self) -> bool {
        self.block_uses
            .done
            .is_some_and(|t| self.combat.ticks().saturating_sub(t) <= SAME_CLICK_TICKS)
    }

    /// Whether the client holds another item than the server has in the slot.
    fn outdated(&self, slot: usize, held: &Instance) -> bool {
        held.id != 0
            && self.inv.slots.get(slot).is_some_and(|s| {
                self.instance(s)
                    .first_chunk()
                    .map(|b| i16::from_le_bytes(*b))
                    != Some(held.id)
            })
    }

    /// `block_changed_ack`: the client gets what the server made of its predicted uses.
    pub(super) fn block_uses_ack(&mut self, sequence: i32) {
        let mut done = Vec::new();
        self.block_uses.pending.retain(|&(s, c, slot)| {
            if s <= sequence {
                done.push((c, slot));
            }
            s > sequence
        });
        for (c, slot) in done {
            self.correct(c, slot);
        }
    }

    /// Sends the clicked block, the one at its face and the used slot as the server has them:
    /// the client has already changed them.
    fn correct(&mut self, c: Click, slot: usize) {
        for pos in [c.pos, relative(c.pos, c.face)] {
            if let Some(state) = self.blocks.get(pos) {
                self.block_update(pos, state);
            }
        }
        self.send_slot(slot);
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests build input by hand"
)]
mod tests {
    use super::*;
    use crate::chunk::JavaBlocks;
    use crate::packets::Transaction;
    use soulshale_data::block::BlockId;
    use soulshale_data::ident::qualify;
    use soulshale_protocol::codec::Decode;
    use soulshale_protocol::ids::play::serverbound as pid;
    use soulshale_protocol::item::ItemStack;
    use tokio::sync::mpsc::Receiver;

    const POS: [i32; 3] = [2, 1, 0];
    const NONE: [bool; 0] = [];

    fn block(name: &str) -> BlockState {
        BlockId::by_name(&qualify(name)).unwrap().default_state()
    }

    /// A player beside the block `on` with `item` in the hand.
    fn player(item: &str, on: BlockState) -> (Session, Receiver<Vec<u8>>) {
        let mut s = super::super::skins::tests::session();
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        s.java_tx = Some(tx);
        s.blocks.insert(0, 0, 0, vec![Some(JavaBlocks::Single(0))]);
        s.blocks.set(POS, u32::from(on.0));
        s.world.as_mut().unwrap().pos = [0.5, 1.0, 0.5];
        s.inv.slots[36].stack = ItemStack::new(ItemId::by_name(&qualify(item)).unwrap().0, 1);
        (s, rx)
    }

    fn click(s: &mut Session, action: u32, repeat: bool, held: Instance) {
        let (pos, face) = if action == 0 { (POS, 1) } else { ([0; 3], 255) };
        s.transaction(Transaction::UseItem {
            action,
            pos,
            face,
            hotbar: 0,
            click: [0.5, 1.0, 0.5],
            block: 0,
            repeat,
            held,
        });
    }

    /// The uses the Java server gets: on a block (`true`) or in the air.
    fn uses(rx: &mut Receiver<Vec<u8>>) -> Vec<bool> {
        let mut uses = Vec::new();
        while let Ok(body) = rx.try_recv() {
            match i32::from(body[0]) {
                pid::USE_ITEM_ON => uses.push(true),
                pid::USE_ITEM => uses.push(false),
                _ => {}
            }
        }
        uses
    }

    fn sent(item: &str, on: BlockState) -> Vec<bool> {
        let (mut s, mut rx) = player(item, on);
        click(&mut s, 0, false, Instance::default());
        let sent = uses(&mut rx);
        // A click in the air of the same press adds nothing once the click was used.
        if sent.contains(&false) {
            click(&mut s, 1, false, Instance::default());
            assert_eq!(uses(&mut rx), NONE, "{item} is used twice");
        }
        sent
    }

    #[test]
    fn items_of_java_s_second_packet_get_it() {
        let stone = block("stone");
        for item in [
            "bucket",
            "water_bucket",
            "lava_bucket",
            "cod_bucket",
            "axolotl_bucket",
            "glass_bottle",
            "lily_pad",
            "frogspawn",
            "oak_boat",
            "bamboo_chest_raft",
        ] {
            assert_eq!(sent(item, stone), [true, false], "{item}");
        }
        // Blocks and items used on the block; the others get a click of their own.
        for item in [
            "stone",
            "powder_snow_bucket",
            "milk_bucket",
            "pig_spawn_egg",
            "ender_pearl",
            "bow",
            "bread",
            "shield",
        ] {
            assert_eq!(sent(item, stone), [true], "{item}");
        }
        // The Java client looks through the water.
        let water = block("water");
        for item in ["bucket", "glass_bottle", "lily_pad", "pig_spawn_egg"] {
            assert_eq!(sent(item, water), [false], "{item}");
        }
    }

    #[test]
    fn a_block_that_takes_the_click_leaves_the_item() {
        for name in [
            "chest",
            "oak_door",
            "lever",
            "crafting_table",
            "cauldron",
            "water_cauldron",
            "redstone_ore",
            "decorated_pot",
        ] {
            let on = block(name);
            assert_eq!(sent("water_bucket", on), [true], "{name}");
        }
        for name in ["iron_door", "composter", "jukebox", "furnace"] {
            let on = block(name);
            let (mut s, mut rx) = player("water_bucket", on);
            s.world.as_mut().unwrap().sneaking = name == "furnace";
            click(&mut s, 0, false, Instance::default());
            assert_eq!(uses(&mut rx), [true, false], "{name}");
        }
        let cauldron = block("cauldron");
        assert_eq!(sent("cod_bucket", cauldron), [true, false]);
        // Food in the hand is not eaten in front of the opened chest.
        let (mut s, mut rx) = player("bread", block("chest"));
        click(&mut s, 0, false, Instance::default());
        click(&mut s, 1, false, Instance::default());
        assert_eq!(uses(&mut rx), [true]);
        // On stone the click in the air eats it.
        let (mut s, mut rx) = player("bread", block("stone"));
        click(&mut s, 0, false, Instance::default());
        click(&mut s, 1, false, Instance::default());
        assert_eq!(uses(&mut rx), [true, false]);
    }

    #[test]
    fn a_press_empties_a_bucket_once() {
        let (mut s, mut rx) = player("water_bucket", block("stone"));
        click(&mut s, 0, false, Instance::default());
        assert_eq!(uses(&mut rx), [true, false]);
        // The same packet again, and the button still held: the client is only corrected.
        click(&mut s, 0, false, Instance::default());
        for _ in 0..5 {
            s.combat_tick();
        }
        s.inv.slots[36].stack = ItemStack::new(ids::BUCKET.0, 1);
        click(&mut s, 0, true, Instance::default());
        assert_eq!(uses(&mut rx), NONE);
        // A new click with an item the server has replaced.
        for _ in 0..5 {
            s.combat_tick();
        }
        let old = Instance {
            id: i16::MAX,
            count: 1,
            ..Instance::default()
        };
        click(&mut s, 0, false, old);
        assert_eq!(uses(&mut rx), NONE);
        for _ in 0..5 {
            s.combat_tick();
        }
        click(&mut s, 0, false, Instance::default());
        assert_eq!(uses(&mut rx), [true, false]);
        // The acknowledgement answers both uses.
        assert_eq!(s.block_uses.pending.len(), 2);
        s.block_uses_ack(i32::MAX);
        assert_eq!(s.block_uses.pending.len(), 0);
    }

    #[test]
    fn the_use_looks_at_the_clicked_point() {
        let (mut s, mut rx) = player("water_bucket", block("stone"));
        // A touch beside the look (north, up).
        let w = s.world.as_mut().unwrap();
        (w.yaw, w.pitch) = (180.0, -80.0);
        click(&mut s, 0, false, Instance::default());
        let mut look = None;
        while let Ok(body) = rx.try_recv() {
            if i32::from(body[0]) == pid::USE_ITEM {
                let mut r = soulshale_protocol::codec::Reader::new(&body[1..]);
                let p = psb::UseItem::decode(&mut r).unwrap();
                look = Some((p.y_rot, p.x_rot));
            }
        }
        // Two blocks east, from the eyes down to the top of the block at the feet's height + 1.
        let (yaw, pitch) = look.unwrap();
        assert!((yaw + 90.0).abs() < 0.01, "{yaw}");
        let expected = (0.62f32 / 2.0).atan().to_degrees();
        assert!((pitch - expected).abs() < 0.01, "{pitch}");
    }
}
