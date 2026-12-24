//! A menu that a plugin's command opens after an event of the same command moved the player's
//! items: each item is there once, wherever the command, a death or a journey leaves the player.

use std::sync::Mutex;

use soulshale_abi::item_stack::EMPTY;
use soulshale_game::item::ItemStack as Item;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{BlockState, Concurrent, ConcurrentPlugin, World, abi, event, raw};

use super::player_commands::{PLAYER, types, with_plugin};
use super::*;

const COUNT: i32 = 7;

/// What opening the menu answered.
static OPENED: Mutex<Option<Result<()>>> = Mutex::new(None);

/// The blocks a command uses above the player's place.
struct Site {
    world: abi::WorldHandle,
    column: BlockPos,
}

impl Site {
    fn at(ctx: &Ctx<'_>, player: Uuid) -> Result<Site> {
        let at = ctx.entity(player).location()?;
        let pos = soulshale_base::BlockPos::containing(at.pos.x, 200.0, at.pos.z);
        let (x, y, z) = (pos.x, pos.y, pos.z);
        Ok(Site {
            world: at.world,
            column: BlockPos { x, y, z },
        })
    }

    fn above(&self, dy: i32) -> BlockPos {
        BlockPos {
            y: self.column.y + dy,
            ..self.column
        }
    }

    /// Wheat for [`Self::fertilize`], and glass for [`Self::explode`].
    fn build(&self, ctx: &Ctx<'_>) -> Result<()> {
        use soulshale_data::block::ids;
        for (dy, block) in [(0, ids::FARMLAND), (1, ids::WHEAT), (20, ids::GLASS)] {
            let state = BlockState(u32::from(block.default_state().0));
            let world = ctx.world(self.world);
            world.set_block_quietly(self.above(dy), state)?;
        }
        Ok(())
    }

    /// Bone meal on the wheat: the plugin's handler moves the player's cursor into a slot.
    fn fertilize(&self, ctx: &Ctx<'_>) -> Result<()> {
        assert!(raw::blocks::bone_meal(ctx, self.world, self.above(1), 1)?);
        Ok(())
    }

    /// An explosion at the glass, which waits for the whole world.
    fn explode(&self, ctx: &Ctx<'_>) -> Result<()> {
        let glass = self.above(20);
        let center = abi::Vec3 {
            x: f64::from(glass.x) + 0.5,
            y: f64::from(glass.y) + 0.5,
            z: f64::from(glass.z) + 0.5,
        };
        let flags = abi::worlds::explode_flag::BREAK_BLOCKS;
        let world = ctx.world(self.world);
        world.explode(center, 2.0, flags, Uuid::from_u128(0))
    }
}

fn open(ctx: &Ctx<'_>, player: Uuid) {
    let menu = Menu::chest(1, Text::plain("Menu"));
    let opened = ctx.player(player).open(&menu).map(drop);
    *OPENED.lock().unwrap() = Some(opened);
}

struct Mover;

impl ConcurrentPlugin for Mover {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        load.on::<event::BlockFertilize>()
            .nested()
            .handle(|_, ctx, _| {
                let player = Uuid::from_u128(PLAYER);
                raw::inventories::set_menu_cursor(ctx, player, EMPTY)?;
                let dirt = ItemStack::of("minecraft:dirt", COUNT.unsigned_abs())?;
                ctx.entity(player).set_slot("container.5", &dirt)
            })?;
        load.command(Command::literal("moves").executes(|_, ctx, inv| {
            let player = inv.player()?.uuid();
            let site = Site::at(ctx, player)?;
            site.build(ctx)?;
            site.fertilize(ctx)?;
            open(ctx, player);
            Ok(1)
        }))?;
        load.command(Command::literal("explodes").executes(|_, ctx, inv| {
            let player = inv.player()?.uuid();
            let site = Site::at(ctx, player)?;
            site.build(ctx)?;
            site.explode(ctx)?;
            site.fertilize(ctx)?;
            open(ctx, player);
            Ok(1)
        }))?;
        load.command(Command::literal("travels").executes(|_, ctx, inv| {
            let player = inv.player()?.uuid();
            let site = Site::at(ctx, player)?;
            site.build(ctx)?;
            site.fertilize(ctx)?;
            let entity = ctx.entity(player);
            let mut to = entity.location()?;
            to.world = World::find("world_nether")?.0;
            entity.teleport(&to)?;
            open(ctx, player);
            Ok(1)
        }))?;
        Ok(Self)
    }
}

extern "C" fn mover() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Mover>>()
}

/// The dirt of the player of `world`: on its cursor, by inventory slot, and lying in the world.
fn dirt(server: &mut Server, world: WorldId) -> (i32, Vec<(usize, i32)>, i32) {
    travel::on(server, world, |w| {
        let entities = w.entities_mut();
        let id = entities.player_by_uuid(PLAYER).unwrap();
        let dirt = soulshale_data::item::ids::DIRT.0;
        let count = |s: &Item| if s.item == dirt { s.count } else { 0 };
        let cursor = count(&soulshale_game::menu::cursor(entities, id).unwrap());
        let items = &entities.player(id).unwrap().inventory.items;
        let slots = items.iter().map(count).enumerate();
        let slots = slots.filter(|(_, n)| *n > 0).collect();
        let lying = entities.all_items().map(|(_, item)| count(&item.stack));
        (cursor, slots, lying.sum())
    })
}

/// The player holds the dirt on its cursor and nothing else; `alive`, or dead.
fn hold_dirt(server: &mut Server, alive: bool) {
    travel::on(server, WorldId(0), |w| {
        let (level, _) = w.level_and_frame();
        let id = level.entities.player_by_uuid(PLAYER).unwrap();
        let player = level.entities.player_mut(id).unwrap();
        player
            .inventory
            .items
            .iter_mut()
            .for_each(|s| *s = Item::EMPTY);
        player.survival.health = if alive { 20.0 } else { 0.0 };
        let stack = Item::new(soulshale_data::item::ids::DIRT.0, COUNT);
        soulshale_game::menu::set_cursor(level, id, stack).unwrap();
    });
}

#[test]
fn a_menu_opened_behind_waiting_writes_leaves_each_item_once() {
    if !own_process::is_own(
        module_path!(),
        "a_menu_opened_behind_waiting_writes_leaves_each_item_once",
    ) {
        return;
    }
    let (dir, mut server, inbound) = with_plugin("command-writes", "mover", mover);
    let opened = || OPENED.lock().unwrap().take().expect("the command ran");
    let moved = (0, vec![(5, COUNT)], 0);

    hold_dirt(&mut server, true);
    types(&mut server, &inbound, "moves");
    opened().expect("the menu opens");
    assert_eq!(dirt(&mut server, WorldId(0)), moved);

    // The explosion waits for the whole world and the moved dirt behind it: the menu, which would
    // give the dirt back before it moves, does not open, and neither write is lost.
    hold_dirt(&mut server, true);
    types(&mut server, &inbound, "explodes");
    let refused = opened().expect_err("the dirt still has to move");
    assert_eq!(refused.code(), soulshale_plugin::ErrorCode::WrongOwner);
    server.step_once();
    assert_eq!(dirt(&mut server, WorldId(0)), moved);
    let glass = travel::on(&mut server, WorldId(0), |w| {
        let (level, _) = w.level_and_frame();
        let id = level.entities.player_by_uuid(PLAYER).unwrap();
        let at = level.entities.store.get(id).unwrap().pos();
        let pos = soulshale_base::BlockPos::containing(at.x, 220.0, at.z);
        level.block(pos).block() == soulshale_data::block::ids::GLASS
    });
    assert!(!glass, "the explosion broke the glass");

    hold_dirt(&mut server, false);
    types(&mut server, &inbound, "moves");
    opened().expect("the menu of a dead player opens");
    assert_eq!(dirt(&mut server, WorldId(0)), moved);

    hold_dirt(&mut server, true);
    types(&mut server, &inbound, "travels");
    opened().expect("the menu opens before the player goes");
    server.step_until_held(WorldId(1), PLAYER);
    assert_eq!(dirt(&mut server, WorldId(1)), moved);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
