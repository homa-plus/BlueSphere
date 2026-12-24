//! `Entity.teleport` of a plugin within a world: what stays of the motion and what comes along
//! (Paper's `CraftEntity.teleport0`).

use soulshale_abi::entities::teleport_flag;
use soulshale_base::Vec3;
use soulshale_command_exec::exec;
use soulshale_data::names::entity_type;
use soulshale_game::level::Level;
use soulshale_nbt::Tag;
use soulshale_world::entity::{EntityFlags, EntityId};

use crate::entities::{parse_snbt, teleport_relatives};

const MOTION: Vec3 = Vec3::new(0.3, 0.2, -0.1);
const TO: Vec3 = Vec3::new(20.5, -40.0, 30.5);

fn spawn(level: &mut Level, uuid: u128, kind: &str) -> EntityId {
    let data = parse_snbt(&format!(
        r#"{{id:"{kind}",Pos:[0.5d,-50.0d,0.5d],Motion:[0.3d,0.2d,-0.1d],Item:{{id:"minecraft:diamond",count:1}}}}"#
    ))
    .expect("entity")
    .with("UUID", Tag::uuid(uuid));
    assert!(level.load_entity(data));
    level.entities.store.by_uuid(uuid).expect("loaded")
}

fn teleport(level: &mut Level, id: EntityId, yaw: f32, flags: u32) {
    let relatives = teleport_relatives(flags).expect("flags");
    assert!(exec::teleport_entity(
        level, id, TO, yaw, 0.0, relatives, false
    ));
}

fn state(level: &Level, id: EntityId) -> (Vec3, Vec3) {
    let e = level.entities.store.get(id).expect("entity");
    (e.pos(), e.velocity())
}

/// Mobs, projectiles, items and vehicles stop; a mob in the air is not put on the ground.
#[test]
fn a_plugin_teleport_ends_the_motion() {
    let mut level = crate::test_level::flat_level();
    let kinds = [
        entity_type::PIG,
        entity_type::ARROW,
        entity_type::ITEM,
        entity_type::MINECART,
    ];
    for (uuid, kind) in (1..).zip(kinds) {
        let id = spawn(&mut level, uuid, kind);
        assert_eq!(state(&level, id).1, MOTION, "{kind}");
        // The yaw stays as given (`Entity.setYRot`), it is not wrapped like the command's.
        teleport(&mut level, id, 180.0, 0);
        assert_eq!(state(&level, id), (TO, Vec3::ZERO), "{kind}");
        let rot = level.entities.store.get(id).expect("entity").rot();
        assert_eq!(rot.y_rot, 180.0, "{kind}");
        let flags = level.entities.store.get(id).expect("entity").flags();
        assert!(!flags.contains(EntityFlags::ON_GROUND), "{kind}");
    }
}

/// The velocity flags keep their axes; `VELOCITY_ROTATION` turns the motion with the entity.
#[test]
fn velocity_flags_keep_the_motion() {
    use teleport_flag::{VELOCITY_ROTATION, VELOCITY_X, VELOCITY_Y, VELOCITY_Z};
    let mut level = crate::test_level::flat_level();
    let pig = spawn(&mut level, 1, entity_type::PIG);
    teleport(&mut level, pig, 0.0, VELOCITY_X | VELOCITY_Y | VELOCITY_Z);
    assert_eq!(state(&level, pig), (TO, MOTION));
    teleport(
        &mut level,
        pig,
        90.0,
        VELOCITY_X | VELOCITY_Y | VELOCITY_Z | VELOCITY_ROTATION,
    );
    // South (+z) turned by 90 degrees is west (-x).
    let v = state(&level, pig).1;
    assert!(
        (v.x - 0.1).abs() < 1e-4 && (v.z - 0.3).abs() < 1e-4,
        "{v:?}"
    );
    assert_eq!(v.y, MOTION.y);
    teleport(
        &mut level,
        pig,
        90.0,
        VELOCITY_Y | teleport_flag::POSITION_X,
    );
    assert_eq!(state(&level, pig), (TO, Vec3::new(0.0, MOTION.y, 0.0)));
    assert!(teleport_relatives(8).is_err());
}

/// What rides the entity comes along and stops too; the entity itself gets off its vehicle.
#[test]
fn passengers_come_along_and_riders_get_off() {
    let mut level = crate::test_level::flat_level();
    let cart = spawn(&mut level, 1, entity_type::MINECART);
    let pig = spawn(&mut level, 2, entity_type::PIG);
    let chicken = spawn(&mut level, 3, entity_type::CHICKEN);
    level.entities.add_passenger(pig, cart, false);
    level.entities.add_passenger(chicken, pig, false);
    teleport(&mut level, cart, 0.0, 0);
    assert_eq!(level.entities.passengers_of(cart), [pig]);
    assert_eq!(level.entities.passengers_of(pig), [chicken]);
    for id in [cart, pig, chicken] {
        let (pos, v) = state(&level, id);
        assert!((pos.x, pos.z) == (TO.x, TO.z) && pos.y >= TO.y, "{pos:?}");
        assert_eq!(v, Vec3::ZERO);
    }

    let away = Vec3::new(5.5, -40.0, 5.5);
    // `teleport_flag::VEHICLE`: a seated player's `connection.teleport` leaves it on its seat.
    assert!(exec::teleport_entity(
        &mut level, pig, away, 0.0, 0.0, 0, true
    ));
    assert_eq!(level.entities.vehicle_of(pig), Some(cart));
    assert!(exec::teleport_entity(
        &mut level, pig, away, 0.0, 0.0, 0, false
    ));
    assert_eq!(level.entities.vehicle_of(pig), None);
    assert_eq!(level.entities.vehicle_of(chicken), Some(pig));
    assert_eq!(state(&level, pig).0, away);
    assert_eq!(state(&level, cart).0, TO);
}
