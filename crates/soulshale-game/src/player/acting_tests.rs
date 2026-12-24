//! The handlers of events around an acting player read every player of its world, also the ones
//! that act: their data is never missing from the level.

use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, Vec3};
use soulshale_config::GameMode;
use soulshale_data::block::ids as blocks;
use soulshale_world::entity::{EntityId, Rotation};

use super::tests::{TestLevel, actor};
use super::{GameData, PlayContext};
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentConnection, LentMenu, LentPlay};
use crate::item::ItemStack;
use crate::level::Level;
use crate::menu::container::{MenuKind, MenuRequest, Opener, Storage};
use crate::player::PlayerData;
use crate::state::Entities;

const PLAYERS: [u128; 2] = [1, 2];
const OWN: BlockPos = BlockPos::new(1, -60, 0);
const OTHER: BlockPos = BlockPos::new(2, -60, 0);

/// Notes the events whose handlers miss a player's data; player 1's break of [`OWN`] makes
/// player 2 break [`OTHER`].
#[derive(Default)]
struct Reads {
    seen: Mutex<Vec<EventKind>>,
    missing: Mutex<Vec<(EventKind, u128, &'static str)>>,
}

impl Reads {
    fn read(&self, kind: EventKind, entities: &Entities) {
        self.seen.lock().unwrap().push(kind);
        for uuid in PLAYERS {
            let player = entities
                .player_by_uuid(uuid)
                .and_then(|id| entities.player(id));
            let mut missing = self.missing.lock().unwrap();
            if player.is_none() && entities.acting_attributes(uuid).is_none() {
                missing.push((kind, uuid, "health"));
            }
            if player.is_none() && entities.acting_inventory(uuid).is_none() {
                missing.push((kind, uuid, "inventory"));
            }
        }
    }

    fn seen(&self, kind: EventKind) -> usize {
        let seen = self.seen.lock().unwrap();
        seen.iter().filter(|&&k| k == kind).count()
    }
}

impl GameHooks for Reads {
    fn wants(&self, kind: EventKind) -> bool {
        matches!(
            kind,
            EventKind::GenericGameEvent
                | EventKind::EntitySpawn
                | EventKind::BlockBreak
                | EventKind::BlockDrop
                | EventKind::InventoryOpen
        )
    }

    fn event(&self, world: HookWorld<'_>, event: &mut Event) {
        self.read(event.kind, world.entities.expect("the level's entities"));
    }

    fn event_play(&self, play: &mut dyn LentPlay, event: &mut Event) {
        if event.kind == EventKind::BlockBreak && event.player == 1 {
            assert_eq!(play.break_block(2, OTHER), Some(true));
        }
    }

    // The open menu's own player comes with the menu.
    fn event_lent(&self, _: HookWorld<'_>, ev: &mut Event, _: u128, lent: &mut dyn LentMenu) {
        let entities = &lent.level().expect("the menu's level").entities;
        assert!(entities.acting_attributes(1).is_some());
        let other = entities.player_by_uuid(2).expect("the other player");
        assert!(entities.player(other).is_some(), "{:?}", ev.kind);
        self.seen.lock().unwrap().push(ev.kind);
    }
}

fn world() -> (Level, Arc<Reads>, [EntityId; 2]) {
    let mut level = crate::level::tests::flat_level();
    let ids = Arc::clone(level.network_ids_arc());
    let players = PLAYERS.map(|uuid| {
        let data = PlayerData::placeholder();
        let at = Vec3::new(4.5, -59.0, 4.5);
        (level.entities).spawn_player(&ids, uuid, at, Rotation::default(), data)
    });
    let hooks = Arc::new(Reads::default());
    level.set_hooks(hooks.clone());
    (level, hooks, players)
}

#[test]
fn nested_breaks_leave_both_players_readable() {
    let (mut level, hooks, [me, other]) = world();
    for (pos, item) in [
        (OWN, soulshale_data::item::ids::DIAMOND),
        (OTHER, soulshale_data::item::ids::EMERALD),
    ] {
        level.set_block_and_update(pos, blocks::BARREL.default_state());
        let slots = crate::block::container::items_mut(&mut level, pos).expect("barrel");
        *slots.first_mut().expect("first slot") = ItemStack::new(item.0, 5);
    }
    let mut taken = level.entities.take_player(me).expect("the player");
    let connection = LentConnection::new(&taken.data.connection, false);
    let player = &mut taken.data;
    player.survival.health = 13.0;
    let mut level = TestLevel::of(level);
    let data = GameData::default();
    let mut ctx = PlayContext {
        hooks: &*hooks,
        survival: Some(&mut player.survival),
        recipe_book: Some(&mut player.recipe_book),
        level: &mut level,
        inventory: &mut player.inventory,
        actor: super::Actor {
            entity: Some(me),
            ..actor(None, GameMode::Survival)
        },
        data: &data,
        spawn_protected: &|_| false,
        drops: &mut Vec::new(),
        swings: &mut Vec::new(),
        stats: Some(std::cell::RefCell::new(&mut player.stats)),
        advancements: None,
        connection: Some(connection),
        moved: Vec::new(),
        stood: None,
    };
    assert!(ctx.destroy_block(OWN, None));
    assert!(ctx.survival.is_some());
    let mut level = *level.world.expect("world");
    assert!(level.entities.acting.is_none());
    assert_eq!(taken.data.survival.health.to_bits(), 13.0_f32.to_bits());
    level.entities.return_player(taken);
    assert!(level.entities.player(other).is_some());
    assert!(level.block(OWN).is_air() && level.block(OTHER).is_air());
    // Each barrel's stack falls once.
    let mut fell: Vec<i32> = (level.entities.all_items())
        .map(|(_, item)| item.stack.count)
        .collect();
    fell.sort_unstable();
    assert_eq!(fell, [5, 5]);
    assert_eq!(*hooks.missing.lock().unwrap(), []);
    assert_eq!(hooks.seen(EventKind::EntitySpawn), 2);
}

#[test]
fn the_menu_of_a_chest_minecart_leaves_the_players_readable() {
    let (mut level, hooks, [me, _]) = world();
    let cart = soulshale_nbt::snbt::parse_compound(
        "{id:\"minecraft:chest_minecart\",Pos:[1.5d,-59.0d,1.5d],UUID:[I;0,0,0,9]}",
    );
    assert!(level.load_entity(cart.expect("snbt")));
    let cart = level.entities.store.by_uuid(9).expect("the minecart");
    let request = MenuRequest {
        player: Some(me),
        menu: MenuKind::Generic { rows: 3 },
        storage: Storage::Entity(cart),
        title: soulshale_protocol::text::Component::text("cart"),
        pos: BlockPos::new(1, -59, 1),
        block: blocks::AIR,
    };
    crate::menu::container::open_requests(&mut level, vec![request]);
    assert_eq!(hooks.seen(EventKind::InventoryOpen), 1);
    let mut taken = level.entities.take_player(me).expect("the player");
    let who = Opener {
        spectator: false,
        infinite: false,
        disconnected: false,
        dead: false,
        enchantment_seed: 0,
        luck: 0.0,
    };
    let mut drops = Vec::new();
    taken.data.acting(&mut level, me, |p, level| {
        crate::menu::container::close(&mut p.inventory, level, who, &mut drops, None);
    });
    level.entities.return_player(taken);
    assert!(hooks.seen(EventKind::GenericGameEvent) >= 1);
    assert_eq!(*hooks.missing.lock().unwrap(), []);
}

/// A handler that teleports the clicking player, and whether a plugin refuses the move.
#[derive(Default)]
struct Move {
    refuse: bool,
    answers: Mutex<Vec<(u32, Option<bool>)>>,
    fired: Mutex<usize>,
}

const TO: Vec3 = Vec3::new(9.5, -59.0, 9.5);

impl GameHooks for Move {
    fn wants(&self, kind: EventKind) -> bool {
        matches!(kind, EventKind::PlayerInteract | EventKind::PlayerTeleport)
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        let mut fired = self.fired.lock().unwrap();
        *fired = fired.saturating_add(1);
        event.cancelled = self.refuse;
    }

    fn player_interact_level(
        &self,
        lent: &mut dyn LentPlay,
        _: u128,
        action: u32,
        _: u32,
        _: &ItemStack,
        _: Option<crate::hooks::InteractBlock>,
        click: crate::hooks::Click,
    ) -> crate::hooks::Click {
        let moved = lent.teleport(crate::hooks::Place::looking(TO, 0.0, 0.0));
        self.answers.lock().unwrap().push((action, moved));
        click
    }
}

/// `ctx.entity(player).teleport()` in `PlayerInteract`: a click on a block moves the player at
/// once. A click in the air and a left click cannot, and answer that the move has to wait (the
/// plugin's call then queues it) instead of a refusal; its event has not fired by then.
#[test]
fn a_teleport_in_every_click_moves_or_waits() {
    use crate::hooks::codes::interact::{LEFT_CLICK_BLOCK, USE_ITEM, USE_ON_BLOCK};
    use soulshale_protocol::packets::play::serverbound::{DigAction, Hand, UseItemOn};

    for refuse in [false, true] {
        let (level, _, [me, _]) = world();
        let mut level = TestLevel::of(level);
        let hooks = Move {
            refuse,
            ..Move::default()
        };
        let (mut movement, start) = (super::super::Movement::new(Vec3::ZERO), Vec3::ZERO);
        let mut body = super::super::Body {
            pos: start,
            velocity: Vec3::ZERO,
            y_rot: 0.0,
            x_rot: 0.0,
            on_ground: true,
            horizontal_collision: false,
            fall_flying: false,
        };
        let sink = crate::player::NoSink;
        let floor = BlockPos::new(4, -61, 4);
        super::tests::with_hooks(
            None,
            &mut level,
            GameMode::Survival,
            ItemStack::EMPTY,
            &hooks,
            |ctx| {
                ctx.actor.entity = Some(me);
                ctx.actor.pos = Vec3::new(4.5, -60.0, 4.5);
                let mut digging = super::Digging::new();
                digging.use_item(ctx, Hand::MainHand, 1, 0.0, 0.0);
                digging.handle_action(ctx, DigAction::StartDestroyBlock, floor, 1, 2, &sink);
                assert_eq!(*hooks.fired.lock().unwrap(), 0);
                let click = UseItemOn {
                    hand: Hand::MainHand,
                    pos: soulshale_protocol::types::BlockPos {
                        x: floor.x,
                        y: floor.y,
                        z: floor.z,
                    },
                    face: 1,
                    cursor_x: 0.5,
                    cursor_y: 1.0,
                    cursor_z: 0.5,
                    inside: false,
                    world_border_hit: false,
                    sequence: 3,
                };
                let motion = super::PacketMotion {
                    movement: &mut movement,
                    body: &mut body,
                    sink: &sink,
                };
                digging.handle_use_item_on(ctx, &click, &sink, false, Some(motion));
            },
        );
        assert_eq!(
            *hooks.answers.lock().unwrap(),
            [
                (USE_ITEM, None),
                (LEFT_CLICK_BLOCK, None),
                (USE_ON_BLOCK, Some(!refuse)),
            ]
        );
        assert_eq!(*hooks.fired.lock().unwrap(), 1);
        assert_eq!(body.pos, if refuse { start } else { TO });
    }
}

/// A handler that runs a command in every event of the acting player: the hand and the carried
/// stack are cleared, two diamonds come and the player is hurt.
#[derive(Default)]
struct Command {
    ran: Mutex<Vec<EventKind>>,
    fails: bool,
}

impl Command {
    fn run(&self, kind: EventKind, play: &mut dyn LentPlay) {
        let mut stands = |uuid| {
            let connection = PlayerData::placeholder().connection;
            (uuid == 1).then(|| crate::hooks::Stand {
                profile: super::super::GameProfile::default(),
                connection,
            })
        };
        let ran = play.stand_in(&mut stands, &mut |level| {
            assert!(level.entities.acting.is_none());
            let id = level.entities.player_by_uuid(1).expect("the player");
            assert!(level.entities.menu_in_use(id));
            let player = level.entities.player_mut(id).expect("the whole player");
            *player.inventory.selected_item_mut().expect("the hand") = ItemStack::EMPTY;
            if let Some(menu) = &mut player.inventory.container {
                menu.state.carried = ItemStack::EMPTY;
            }
            player.inventory.items[7] = ItemStack::new(soulshale_data::item::ids::DIAMOND.0, 2);
            player.survival.health = 7.0;
            self.ran.lock().unwrap().push(kind);
            assert!(!self.fails, "the command fails");
        });
        assert!(ran, "{kind:?}");
        assert_eq!(play.inventory_mut().items[7].count, 2);
    }
}

impl GameHooks for Command {
    fn wants(&self, kind: EventKind) -> bool {
        matches!(kind, EventKind::BlockBreak | EventKind::InventoryClick)
    }

    fn event(&self, _: HookWorld<'_>, _: &mut Event) {}

    fn event_play(&self, play: &mut dyn LentPlay, event: &mut Event) {
        self.run(event.kind, play);
    }

    fn event_lent(&self, _: HookWorld<'_>, ev: &mut Event, _: u128, lent: &mut dyn LentMenu) {
        self.run(ev.kind, lent.play_mut().expect("the clicking player"));
    }
}

/// What a command changed is the player's afterwards, once, also when the command failed.
fn changed(player: &PlayerData) {
    let left = player.inventory.items.iter().filter(|s| !s.is_empty());
    assert_eq!(left.map(|s| s.count).collect::<Vec<_>>(), [2]);
    assert_eq!(player.survival.health.to_bits(), 7.0_f32.to_bits());
}

/// The player whose block break runs a command stands whole in its level meanwhile.
#[test]
fn a_command_in_a_block_break_finds_the_player_in_its_level() {
    for fails in [false, true] {
        let (mut level, _, [me, other]) = world();
        let hooks = Arc::new(Command {
            fails,
            ..Command::default()
        });
        level.set_hooks(hooks.clone());
        level.set_block_and_update(OWN, blocks::DIRT.default_state());
        let mut taken = level.entities.take_player(me).expect("the player");
        let player = &mut taken.data;
        *player.inventory.selected_item_mut().expect("the hand") =
            ItemStack::new(soulshale_data::item::ids::EMERALD.0, 5);
        assert!(player.park(&mut level, me));
        let connection = LentConnection::new(&player.connection, false);
        let mut level = TestLevel::of(level);
        let data = GameData::default();
        let mut ctx = PlayContext {
            hooks: &*hooks,
            survival: Some(&mut player.survival),
            recipe_book: Some(&mut player.recipe_book),
            level: &mut level,
            inventory: &mut player.inventory,
            actor: super::Actor {
                entity: Some(me),
                ..actor(None, GameMode::Survival)
            },
            data: &data,
            spawn_protected: &|_| false,
            drops: &mut Vec::new(),
            swings: &mut Vec::new(),
            stats: Some(std::cell::RefCell::new(&mut player.stats)),
            advancements: Some(&mut player.advancements),
            connection: Some(connection),
            moved: Vec::new(),
            stood: None,
        };
        assert!(ctx.destroy_block(OWN, None));
        assert!(ctx.stood.is_some());
        let mut level = *level.world.expect("world");
        assert!(level.entities.acting.is_none());
        player.unpark(&mut level, me);
        assert!(level.entities.rests.is_empty());
        changed(player);
        level.entities.return_player(taken);
        assert!(level.entities.player(me).is_some() && level.entities.player(other).is_some());
        assert_eq!(*hooks.ran.lock().unwrap(), [EventKind::BlockBreak]);
    }
}

/// The same in a click into an open menu: the carried stack the command cleared is not put
/// into the clicked slot.
#[test]
fn a_command_in_a_click_finds_the_player_in_its_level() {
    let (mut level, _, [me, _]) = world();
    let cart = soulshale_nbt::snbt::parse_compound(
        "{id:\"minecraft:chest_minecart\",Pos:[1.5d,-59.0d,1.5d],UUID:[I;0,0,0,9]}",
    );
    assert!(level.load_entity(cart.expect("snbt")));
    let cart = level.entities.store.by_uuid(9).expect("the minecart");
    let title = soulshale_protocol::text::Component::text("cart");
    assert!(crate::menu::open_entity(&mut level, me, cart, false, title).is_some());
    let hooks = Arc::new(Command::default());
    level.set_hooks(hooks.clone());
    let mut taken = level.entities.take_player(me).expect("the player");
    let emeralds = || ItemStack::new(soulshale_data::item::ids::EMERALD.0, 5);
    let inventory = &mut taken.data.inventory;
    *inventory.selected_item_mut().expect("the hand") = emeralds();
    let menu = inventory.container.as_mut().expect("the open menu");
    menu.state.carried = emeralds();
    let mut drops = Vec::new();
    taken.data.acting(&mut level, me, |p, level| {
        crate::menu::container::with_view(
            &mut p.inventory,
            level,
            Vec3::default(),
            None,
            None,
            |view| {
                view.acting = true;
                let input = soulshale_protocol::packets::play::serverbound::ContainerInput::Pickup;
                assert!(view.click_events(None, &*hooks, 1, 0, 0, input));
                let ctx = crate::menu::ClickContext { infinite: false };
                crate::menu::container::click(None, view, 0, 0, input, ctx, &mut drops);
            },
        );
    });
    assert!(drops.is_empty() && level.entities.acting.is_none());
    changed(&taken.data);
    let menu = taken.data.inventory.container.as_ref();
    assert!(menu.expect("the menu stays open").state.carried.is_empty());
    level.entities.return_player(taken);
    let cart = level.entities.minecart_mut(cart).expect("the minecart");
    assert!(cart.items.iter().all(ItemStack::is_empty));
    assert_eq!(*hooks.ran.lock().unwrap(), [EventKind::InventoryClick]);
}
