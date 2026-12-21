#[allow(clippy::wildcard_imports)]
use super::*;
use crate::entity::player::ClientMove;

impl JavaClient {
    pub fn handle_position(
        &self,
        player: &Arc<Player>,
        server: &Arc<Server>,
        packet: &SPlayerPosition,
    ) {
        if !player.has_client_loaded() {
            return;
        }
        if !packet.position.x.is_finite()
            || !packet.position.y.is_finite()
            || !packet.position.z.is_finite()
            || packet.position.x.abs() > 3.0e7
            || packet.position.z.abs() > 3.0e7
            || packet.position.y.abs() > 2.0e4
        {
            self.try_kick(&TextComponent::text("Invalid player movement"));
            return;
        }
        self.received_movement_this_tick
            .store(true, Ordering::Relaxed);
        player.apply_client_move(
            server,
            ClientMove {
                position: Some(packet.position),
                yaw: None,
                pitch: None,
                head_yaw: None,
                on_ground: packet.collision & FLAG_ON_GROUND != 0,
                horizontal_collision: packet.collision & FLAG_HORIZONTAL_COLLISION != 0,
            },
        );
    }

    pub fn handle_position_rotation(
        &self,
        player: &Arc<Player>,
        server: &Arc<Server>,
        packet: &SPlayerPositionRotation,
    ) {
        if !player.has_client_loaded() {
            return;
        }
        if !packet.position.x.is_finite()
            || !packet.position.y.is_finite()
            || !packet.position.z.is_finite()
            || !packet.yaw.is_finite()
            || !packet.pitch.is_finite()
            || packet.position.x.abs() > 3.0e7
            || packet.position.z.abs() > 3.0e7
            || packet.position.y.abs() > 2.0e4
        {
            self.try_kick(&TextComponent::text("Invalid player movement"));
            return;
        }
        self.received_movement_this_tick
            .store(true, Ordering::Relaxed);
        player.apply_client_move(
            server,
            ClientMove {
                position: Some(packet.position),
                yaw: Some(packet.yaw),
                pitch: Some(packet.pitch),
                head_yaw: Some(packet.yaw),
                on_ground: packet.collision & FLAG_ON_GROUND != 0,
                horizontal_collision: packet.collision & FLAG_HORIZONTAL_COLLISION != 0,
            },
        );
    }
}
