//! A native plugin copies the item a player uses and clears or refills its slot in the events of
//! the use: the game uses the item up in the same step, and no item is lost or there twice.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_game::item::ItemStack as Item;
use soulshale_plugin::{Ctx, EventKind, ItemStack, Load, Owner, Plugin, event};
use soulshale_protocol::packets::play::serverbound::{
    AcceptTeleportation, Hand, PlayerLoaded, UseItem, UseItemOn,
};
use soulshale_protocol::sets::ServerboundPlay;
use soulshale_protocol::{Inbound, InboundSender};

use super::player_commands::{PLAYER, with_plugin};
use super::travel::on;
use super::*;

const CHEST: soulshale_abi::BlockPos = soulshale_abi::BlockPos { x: 8, y: 180, z: 8 };

/// What the plugin does with the item in the player's hand.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    /// It remembers the stack and clears the slot.
    Take,
    /// It puts three dirt there instead.
    Swap,
    /// It moves the stack into the chest.
    Store,
}

/// The event the plugin acts in, once, and how.
static ACT: Mutex<Option<(&'static str, How)>> = Mutex::new(None);
/// How many items the plugin remembers.
static TOOK: AtomicU32 = AtomicU32::new(0);

fn act(name: &'static str, ctx: &Ctx<'_>) -> soulshale_plugin::Result<()> {
    let mut plan = ACT.lock().unwrap();
    let Some((_, how)) = plan.take_if(|(event, _)| *event == name) else {
        return Ok(());
    };
    drop(plan);
    let player = ctx.entity(Uuid::from_u128(PLAYER));
    let stack = player.slot("weapon.mainhand")?;
    let count = if stack.is_empty() { 0 } else { stack.count()? };
    let empty = ItemStack::from_handle(soulshale_abi::item_stack::EMPTY);
    match how {
        How::Store => {
            let Owner::World(world) = ctx.owner()? else {
                panic!("the event has a world");
            };
            let chest = ctx.world(world).block_entity_at(CHEST);
            chest.set_contents(0, &[stack])?;
            player.set_slot("weapon.mainhand", &empty)
        }
        How::Take => {
            TOOK.store(count, Ordering::Relaxed);
            player.set_slot("weapon.mainhand", &empty)
        }
        How::Swap => {
            TOOK.store(count, Ordering::Relaxed);
            player.set_slot("weapon.mainhand", &ItemStack::of("minecraft:dirt", 3)?)
        }
    }
}

struct Taker;

fn listen<E: EventKind>(
    load: &mut Load<Taker>,
    name: &'static str,
) -> soulshale_plugin::Result<()> {
    load.on::<E>().handle(move |_, ctx, _| act(name, ctx))?;
    Ok(())
}

impl Plugin for Taker {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        listen::<event::PlayerItemConsume>(load, "consume")?;
        listen::<event::PlayerFoodLevelChange>(load, "food")?;
        listen::<event::PlayerLaunchProjectile>(load, "launch")?;
        listen::<event::ProjectileLaunch>(load, "launched")?;
        listen::<event::PlayerBucket>(load, "bucket")?;
        listen::<event::BlockFertilize>(load, "fertilize")?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Taker>>()
}

/// How the player uses the item.
#[derive(Clone, Copy)]
enum Use {
    /// A click into the air.
    Air,
    /// A click into the air with water below the feet, which a bucket looks for itself.
    Water,
    /// The last tick of an item used over time.
    Finish,
    /// The release of a charged item.
    Release,
    /// A click on the block below.
    Block(soulshale_data::block::BlockState),
}

/// The slot, the chest and what the plugin remembers, as counts, and the thrown tridents.
type Left = ([(&'static str, i32); 1], i32, u32, usize);

const NONE: (&str, i32) = ("minecraft:air", 0);
const DIRT: (&str, i32) = ("minecraft:dirt", 3);

fn use_item(server: &mut Server, inbound: &InboundSender, how: Use) {
    let floor = on(server, WorldId(0), |w| {
        let id = w.entities().player_by_uuid(PLAYER).unwrap();
        w.entities().store.get(id).unwrap().pos()
    });
    let floor = soulshale_base::BlockPos::containing(floor.x, floor.y - 1.0, floor.z);
    let packet = match how {
        Use::Air | Use::Water => {
            let down = matches!(how, Use::Water);
            if down {
                on(server, WorldId(0), |w| {
                    let water = soulshale_data::block::ids::WATER.default_state();
                    w.level_mut().set_block_and_update(floor, water);
                });
            }
            ServerboundPlay::UseItem(UseItem {
                hand: Hand::MainHand,
                sequence: 1,
                y_rot: 0.0,
                x_rot: if down { 90.0 } else { 0.0 },
            })
        }
        Use::Block(state) => {
            on(server, WorldId(0), |w| {
                w.level_mut().set_block_and_update(floor, state);
            });
            ServerboundPlay::UseItemOn(UseItemOn {
                hand: Hand::MainHand,
                pos: floor,
                face: 1,
                cursor_x: 0.5,
                cursor_y: 1.0,
                cursor_z: 0.5,
                inside: false,
                world_border_hit: false,
                sequence: 1,
            })
        }
        Use::Finish | Use::Release => {
            on(server, WorldId(0), |w| {
                let entities = w.entities_mut();
                let id = entities.player_by_uuid(PLAYER).unwrap();
                let (pos, on_ground) = (entities.store.get(id).unwrap().pos(), true);
                let p = entities.player_mut(id).unwrap();
                let finish = matches!(how, Use::Finish);
                p.survival.using_item = Some(soulshale_game::player::using::UsingItem {
                    hand: Hand::MainHand,
                    item: p.inventory.selected_item().item,
                    ticks: 31,
                    duration: if finish { 32 } else { 72000 },
                    crossbow: soulshale_game::crossbow::UseFlags::default(),
                    emptied: false,
                });
                if !finish {
                    let held = soulshale_game::player::HeldAt::new(p.inventory.selected);
                    let action = soulshale_game::player::EntityAction::ReleaseUseItem {
                        held,
                        known_movement: soulshale_base::Vec3::ZERO,
                        pos,
                        rot: (0.0, 0.0),
                        on_ground,
                    };
                    p.connection.entity_actions.push(action);
                }
            });
            server.step_once();
            return;
        }
    };
    assert!(inbound.try_send(Inbound { seq: 0, packet }));
    server.step_once();
}

#[test]
fn an_item_a_plugin_takes_while_it_is_used_exists_once() {
    use How::{Store, Swap, Take};
    use soulshale_data::block::ids as blocks;
    use soulshale_data::entity::ids as entities_of;
    use soulshale_data::item::{ItemId, ids};
    if !own_process::is_own(
        module_path!(),
        "an_item_a_plugin_takes_while_it_is_used_exists_once",
    ) {
        return;
    }
    let (dir, mut server, inbound) = with_plugin("used-items", "taker", entry);
    let (id, to) = on(&mut server, WorldId(0), |w| {
        let id = w.entities().player_by_uuid(PLAYER).unwrap();
        let player = w.entities().player(id).unwrap();
        player.connection.movement.pending_teleport().unwrap()
    });
    let arrived = AcceptTeleportation {
        id,
        x: to.x,
        y: to.y,
        z: to.z,
        y_rot: 0.0,
        x_rot: 0.0,
    };
    let arrived = ServerboundPlay::AcceptTeleportation(arrived);
    for packet in [arrived, ServerboundPlay::PlayerLoaded(PlayerLoaded)] {
        assert!(inbound.try_send(Inbound { seq: 0, packet }));
    }
    server.step_once();
    let grass = Use::Block(blocks::GRASS_BLOCK.default_state());
    // The item and its count, its use, the event, what the plugin does there, and what is left.
    #[rustfmt::skip]
    let cases: Vec<(ItemId, i32, Use, &'static str, How, Left)> = vec![
        (ids::BREAD, 8, Use::Finish, "consume", Take, ([NONE], 0, 8, 0)),
        (ids::BREAD, 8, Use::Finish, "consume", Swap, ([DIRT], 0, 8, 0)),
        (ids::BREAD, 8, Use::Finish, "consume", Store, ([NONE], 8, 0, 0)),
        (ids::BREAD, 1, Use::Finish, "consume", Swap, ([DIRT], 0, 1, 0)),
        (ids::BREAD, 8, Use::Finish, "food", Take, ([NONE], 0, 8, 0)),
        (ids::SNOWBALL, 8, Use::Air, "launch", Take, ([NONE], 0, 8, 0)),
        (ids::SNOWBALL, 8, Use::Air, "launched", Swap, ([DIRT], 0, 8, 0)),
        (ids::SNOWBALL, 8, Use::Air, "launched", Store, ([NONE], 8, 0, 0)),
        (ids::ENDER_PEARL, 8, Use::Air, "launch", Swap, ([DIRT], 0, 8, 0)),
        (ids::BONE_MEAL, 8, grass, "fertilize", Take, ([NONE], 0, 8, 0)),
        (ids::BONE_MEAL, 8, grass, "fertilize", Swap, ([DIRT], 0, 8, 0)),
        (ids::BUCKET, 8, Use::Water, "bucket", Take, ([NONE], 0, 8, 0)),
        // The thrown trident is an item that stays: it is not in the chest as well.
        (ids::TRIDENT, 1, Use::Release, "launch", Store, ([NONE], 0, 0, 1)),
        (ids::BOW, 1, Use::Release, "launched", Take, ([NONE], 0, 1, 0)),
        (ids::TRIDENT, 1, Use::Release, "launched", Store, ([NONE], 0, 0, 1)),
    ];
    let (mut seen, mut want) = (Vec::new(), Vec::new());
    for (item, count, used, event, how, left) in cases {
        // The throttle of item uses is not what this is about.
        on(&mut server, WorldId(0), |w| {
            let level = w.level_mut();
            let at = soulshale_base::BlockPos::new(CHEST.x, CHEST.y, CHEST.z);
            level.set_block(at, blocks::STONE.default_state(), 0);
            level.set_block(at, blocks::CHEST.default_state(), 0);
            let p = level.entities.player_by_uuid(PLAYER).unwrap();
            let p = level.entities.player_mut(p).unwrap();
            p.game_mode = soulshale_config::GameMode::Survival;
            p.survival.food.food_level = 10;
            p.connection.guard.throttle = false;
            p.inventory.items = [const { Item::EMPTY }; 36];
            p.inventory
                .set(p.inventory.selected, Item::new(item.0, count));
            p.inventory.set(9, Item::new(ids::ARROW.0, 1));
            let gone: Vec<_> = level.entities.store.ids().collect();
            for id in gone {
                if level
                    .entities
                    .store
                    .get(id)
                    .is_some_and(|e| e.kind() != entities_of::PLAYER)
                {
                    level.entities.despawn(id);
                }
            }
        });
        TOOK.store(0, Ordering::Relaxed);
        *ACT.lock().unwrap() = Some((event, how));
        use_item(&mut server, &inbound, used);
        server.step_once();
        let case = (item.name(), count, event, how);
        assert_eq!(*ACT.lock().unwrap(), None, "{case:?}: the event came");
        let now: Left = on(&mut server, WorldId(0), |w| {
            let entities = w.entities();
            let p = entities
                .player(entities.player_by_uuid(PLAYER).unwrap())
                .unwrap();
            let held = p.inventory.selected_item();
            let name = soulshale_game::item::item_id(held).name();
            let slot = if held.is_empty() {
                NONE
            } else {
                (name, held.count)
            };
            let at = soulshale_base::BlockPos::new(CHEST.x, CHEST.y, CHEST.z);
            let stored = soulshale_game::block::container_items(w.level(), at)
                .map_or(0, |items| items[0].count);
            let tridents = |&id: &_| {
                let e = entities.store.get(id);
                e.is_some_and(|e| e.kind() == entities_of::TRIDENT)
            };
            let shot = entities.store.ids().filter(tridents).count();
            ([slot], stored, TOOK.load(Ordering::Relaxed), shot)
        });
        seen.push((case, now));
        want.push((case, left));
    }
    assert_eq!(seen, want);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
