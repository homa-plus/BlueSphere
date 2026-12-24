//! Protected regions: no block breaking or placing, no explosion damage and no growing trees
//! inside boxes from the config, unless a player has `protect.bypass`. Other plugins can ask
//! about them, also for whole boxes ([`services::may`], [`services::may_area`]).

#![forbid(unsafe_code)]

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{
    self, Action, AreaBlocks, AreaProtection, AreaProtectionProvider, Protection,
    ProtectionProvider, ServicePriority,
};
use soulshale_plugin::{BlockBox, World};

struct Protect {
    regions: Arc<Regions>,
}

/// The protected boxes, shared with the provider, which any thread may ask.
struct Regions(Vec<(BlockPos, BlockPos)>);

impl Regions {
    fn protected(&self, pos: BlockPos) -> bool {
        self.0.iter().any(|(min, max)| {
            (min.x..=max.x).contains(&pos.x)
                && (min.y..=max.y).contains(&pos.y)
                && (min.z..=max.z).contains(&pos.z)
        })
    }

    fn denied(&self, player: Uuid, pos: BlockPos) -> Result<bool> {
        Ok(self.protected(pos) && !bypasses(player)?)
    }
}

fn bypasses(player: Uuid) -> Result<bool> {
    Player::new(player).has_permission("protect.bypass")
}

/// The provider other plugins ask. The regions protect their blocks, not the way through them,
/// and count in every world.
struct Provider(Arc<Regions>);

impl Provider {
    fn decides(player: Option<Uuid>, action: Action) -> bool {
        matches!(action, Action::Place | Action::Break)
            && !player.is_some_and(|p| bypasses(p).unwrap_or(false))
    }
}

impl ProtectionProvider for Provider {
    fn check(&self, player: Option<Uuid>, action: Action, _: World, pos: BlockPos) -> Protection {
        if self.0.protected(pos) && Self::decides(player, action) {
            Protection::Deny
        } else {
            Protection::Abstain
        }
    }
}

impl AreaProtectionProvider for Provider {
    fn check_area(
        &self,
        player: Option<Uuid>,
        action: Action,
        _: World,
        area: BlockBox,
        mut blocks: Option<&mut AreaBlocks<'_>>,
    ) -> AreaProtection {
        let mut answer = AreaProtection::Abstain;
        for &(min, max) in &self.0.0 {
            let apart = max.x < area.min.x
                || max.y < area.min.y
                || max.z < area.min.z
                || min.x > area.max.x
                || min.y > area.max.y
                || min.z > area.max.z;
            if apart {
                continue;
            }
            answer = AreaProtection::Mixed;
            if let Some(blocks) = &mut blocks {
                blocks.deny(BlockBox { min, max });
            }
        }
        if answer == AreaProtection::Mixed && !Self::decides(player, action) {
            return AreaProtection::Abstain;
        }
        answer
    }
}

fn parse(text: &str) -> Option<BlockPos> {
    let mut parts = text.split(',').map(|p| p.trim().parse::<i32>().ok());
    Some(BlockPos {
        x: parts.next()??,
        y: parts.next()??,
        z: parts.next()??,
    })
}

impl Plugin for Protect {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        let config = load.config(include_str!("../config.toml"))?;
        let mut regions = Vec::new();
        let (mut i, mut found) = (0, true);
        while found {
            found = false;
            if let (Ok(min), Ok(max)) = (
                config.string(&format!("regions.r{i}.min")),
                config.string(&format!("regions.r{i}.max")),
            ) && let (Some(min), Some(max)) = (parse(&min), parse(&max))
            {
                regions.push((min, max));
                found = true;
            }
            i += 1;
        }
        load.permission("protect.bypass", PermissionDefault::Op)?;
        for_block_events(load)?;
        load.on::<event::EntityExplode>().handle(|this, _ctx, e| {
            let blocks = e.blocks().to_vec();
            for (keep, pos) in e.destroy().iter_mut().zip(blocks) {
                if this.regions.protected(pos) {
                    *keep = 0;
                }
            }
            Ok(())
        })?;
        // A tree at the border grows as far as it may.
        load.on::<event::GrowthBlocks>().handle(|this, _ctx, e| {
            let blocks = e.blocks();
            for (keep, pos) in e.keep().iter_mut().zip(blocks) {
                if this.regions.protected(*pos) {
                    *keep = 0;
                }
            }
            Ok(())
        })?;
        let regions = Arc::new(Regions(regions));
        services::register_area_protection(
            ServicePriority::Normal,
            Provider(Arc::clone(&regions)),
        )?;
        Ok(Protect { regions })
    }
}

fn for_block_events(load: &mut Load<Protect>) -> Result<()> {
    load.on::<event::BlockBreak>()
        .priority(Priority::HIGH)
        .handle(|this, _ctx, e| {
            if this.regions.denied(e.player(), e.pos())? {
                e.cancel();
            }
            Ok(())
        })?;
    load.on::<event::BlockPlace>()
        .priority(Priority::HIGH)
        .handle(|this, _ctx, e| {
            if this.regions.denied(e.player(), e.pos())? {
                e.cancel();
            }
            Ok(())
        })?;
    Ok(())
}

soulshale_plugin::export_plugin!(Protect);
