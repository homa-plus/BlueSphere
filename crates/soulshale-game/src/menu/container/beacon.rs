//! The beacon menu's choice of powers (`BeaconMenu.updateEffects`).

use soulshale_base::BlockPos;
use soulshale_item::effect::MobEffect;

use super::{ContainerView, MenuKind, Storage};

type Power = Option<MobEffect>;
/// The primary and the secondary power.
type Powers = (Power, Power);

impl ContainerView<'_> {
    /// `BeaconMenu.updateEffects` from `set_beacon`: new powers paid with the payment slot's
    /// item. `false` for a request Vanilla refuses (the player is kicked); a plugin that
    /// cancels it leaves everything as it was.
    pub fn update_beacon(&mut self, primary: Option<i32>, secondary: Option<i32>) -> bool {
        if self.menu.kind == MenuKind::Beacon && self.menu.storage == Storage::Local {
            use crate::block::beacon;
            let (primary, secondary) = (
                primary.and_then(MobEffect::from_id),
                secondary.and_then(MobEffect::from_id),
            );
            let paid = self.menu.local.first().is_some_and(|s| !s.is_empty());
            let [levels, _, _] = self.menu.data[..] else {
                return false;
            };
            if !paid || !beacon::validate_effects(primary, secondary, levels) {
                return false;
            }
            let chosen = (beacon::filter(primary), beacon::filter(secondary));
            let Some((primary, secondary, consume)) = self.beacon_event(self.menu.pos, chosen)
            else {
                return true;
            };
            if let [_, first, second] = self.menu.data.as_mut_slice() {
                *first = beacon::encode_effect(primary);
                *second = beacon::encode_effect(secondary);
            }
            if consume {
                self.pay_beacon();
            }
            return true;
        }
        let Storage::Block(pos) = self.menu.storage else {
            return false;
        };
        let requested = self.menu.local.first().and_then(|payment| {
            crate::block::beacon::requested_effects(self.level, pos, payment, primary, secondary)
        });
        let Some(chosen) = requested else {
            return false;
        };
        let Some((primary, secondary, consume)) = self.beacon_event(pos, chosen) else {
            return true;
        };
        if crate::block::beacon::set_effects(self.level, pos, primary, secondary) && consume {
            self.pay_beacon();
        }
        true
    }

    /// Paper's `PlayerChangeBeaconEffectEvent` (`BEACON_EFFECT`), also for a beacon menu a
    /// plugin opened: the powers as plugins left them and whether the payment is used up;
    /// `None` when cancelled (nothing changes and the payment stays).
    fn beacon_event(&mut self, pos: BlockPos, chosen: Powers) -> Option<(Power, Power, bool)> {
        let (primary, secondary) = chosen;
        let Some(hooks) = self.level.hooks_for(crate::hooks::EventKind::BeaconEffect) else {
            return Some((primary, secondary, true));
        };
        let (p, s) = (primary.map(MobEffect::key), secondary.map(MobEffect::key));
        let player = (
            self.menu.player,
            &mut *self as &mut dyn crate::hooks::LentMenu,
        );
        let (p, s, consume) = crate::inventory_events::beacon_effect(
            &*hooks,
            player,
            pos,
            p.as_deref(),
            s.as_deref(),
        )?;
        let by_name = |name: Option<String>| name.as_deref().and_then(MobEffect::by_name);
        Some((by_name(p), by_name(s), consume))
    }

    /// Takes one payment item, unless a handler took it out.
    fn pay_beacon(&mut self) {
        if let Some(payment) = self.menu.local.first_mut().filter(|s| !s.is_empty()) {
            payment.shrink(1);
        }
    }
}
