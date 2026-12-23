//! The beacon menu's choice of powers (`BeaconMenu.updateEffects`).

use super::{ContainerView, MenuKind, Storage};

impl ContainerView<'_> {
    /// `BeaconMenu.updateEffects` from `set_beacon`: new powers paid with the payment slot's
    /// item. `false` for a request Vanilla refuses (the player is kicked); a plugin that
    /// cancels it leaves everything as it was.
    pub fn update_beacon(&mut self, primary: Option<i32>, secondary: Option<i32>) -> bool {
        if self.menu.kind == MenuKind::Beacon && self.menu.storage == Storage::Local {
            use crate::block::beacon;
            use soulshale_item::effect::MobEffect;
            let (primary, secondary) = (
                primary.and_then(MobEffect::from_id),
                secondary.and_then(MobEffect::from_id),
            );
            let Some(payment) = self.menu.local.first_mut().filter(|s| !s.is_empty()) else {
                return false;
            };
            let [levels, first, second] = self.menu.data.as_mut_slice() else {
                return false;
            };
            if !beacon::validate_effects(primary, secondary, *levels) {
                return false;
            }
            *first = beacon::encode_effect(beacon::filter(primary));
            *second = beacon::encode_effect(beacon::filter(secondary));
            payment.shrink(1);
            return true;
        }
        let Storage::Block(pos) = self.menu.storage else {
            return false;
        };
        let requested = self.menu.local.first().and_then(|payment| {
            crate::block::beacon::requested_effects(self.level, pos, payment, primary, secondary)
        });
        let Some((mut primary, mut secondary)) = requested else {
            return false;
        };
        // Paper's `PlayerChangeBeaconEffectEvent`: cancelled, nothing changes and the payment
        // stays; plugins may change the powers and keep the payment.
        let mut consume = true;
        if let Some(hooks) = self.level.hooks_for(crate::hooks::EventKind::BeaconEffect) {
            use soulshale_item::effect::MobEffect;
            let (p, s) = (primary.map(MobEffect::key), secondary.map(MobEffect::key));
            let player = (
                self.menu.player,
                &mut *self as &mut dyn crate::hooks::LentMenu,
            );
            let Some((p, s, c)) = crate::inventory_events::beacon_effect(
                &*hooks,
                player,
                pos,
                p.as_deref(),
                s.as_deref(),
            ) else {
                return true;
            };
            primary = p.as_deref().and_then(MobEffect::by_name);
            secondary = s.as_deref().and_then(MobEffect::by_name);
            consume = c;
        }
        if crate::block::beacon::set_effects(self.level, pos, primary, secondary)
            && consume
            && let Some(payment) = self.menu.local.first_mut()
        {
            payment.shrink(1);
        }
        true
    }
}
