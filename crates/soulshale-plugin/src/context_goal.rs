//! [`ContextGoal`]: a mob goal whose functions get a context, as Paper's `Goal` calls the API.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use soulshale_abi::ai::{ContextGoalSpec, GoalAction, GoalMob};
use soulshale_abi::{self as abi, Uuid};

use crate::ctx::Ctx;
use crate::entity::EntityMut;
use crate::entry::{Handover, drop_box};
use crate::error::Result;
use crate::key::Key;
use crate::raw;

/// What a mob does while its goal runs ([`ContextGoal`]). The functions run on the mob's owner
/// during its AI tick, without the plugin's state. Their context reads the mob's world and steers
/// the goal's own mob (`set_target`, `navigate`, `move_to`, `attack`) at once; other changes fail
/// with [`ErrorCode::WrongOwner`](crate::ErrorCode::WrongOwner): schedule a task for them.
pub trait MobGoal: Send + Sync + 'static {
    /// Whether it should start.
    fn can_use(&self, ctx: &Ctx<'_>, mob: &GoalMob) -> bool;

    /// Whether it should go on; as [`MobGoal::can_use`] by default.
    fn can_continue(&self, ctx: &Ctx<'_>, mob: &GoalMob) -> bool {
        self.can_use(ctx, mob)
    }

    /// Called when it starts.
    fn start(&self, _ctx: &Ctx<'_>, _mob: &GoalMob) {}

    /// Called when it stops.
    fn stop(&self, _ctx: &Ctx<'_>, _mob: &GoalMob) {}

    /// Called every tick while it runs; what it writes to `action` happens after it.
    fn tick(&self, ctx: &Ctx<'_>, mob: &GoalMob, action: &mut GoalAction);
}

/// A [`MobGoal`] with its key, priority and controls, for
/// [`EntityMut::add_context_goal`]. [`Goal`](crate::Goal) is the lighter choice for a goal that
/// needs only its mob's state.
#[derive(Clone, Copy, Debug)]
pub struct ContextGoal<G> {
    key: Key,
    priority: i32,
    flags: u32,
    target: bool,
    goal: G,
}

impl<G: MobGoal> ContextGoal<G> {
    /// A goal with a key (Paper's `GoalKey`), a priority (lower runs first) and the controls it
    /// takes ([`abi::ai::goal_flag`]).
    pub const fn new(key: Key, priority: i32, flags: u32, goal: G) -> ContextGoal<G> {
        ContextGoal {
            key,
            priority,
            flags,
            target: false,
            goal,
        }
    }

    /// Makes it a target goal.
    #[must_use]
    pub fn targeting(mut self) -> ContextGoal<G> {
        self.target = true;
        self
    }
}

/// Calls a goal's function; `None` when it panics.
///
/// # Safety
///
/// `user` is a boxed `G` that lives, `mob` is null or valid for the call.
unsafe fn call<G: MobGoal, R>(
    user: *mut c_void,
    ctx: abi::Ctx,
    mob: *const GoalMob,
    f: impl FnOnce(&G, &Ctx<'_>, &GoalMob) -> R,
) -> Option<R> {
    // SAFETY: guaranteed by the caller.
    let (goal, mob) = unsafe { (user.cast::<G>().as_ref()?, mob.as_ref()?) };
    catch_unwind(AssertUnwindSafe(|| f(goal, &Ctx::new(ctx), mob))).ok()
}

unsafe extern "C" fn can_use<G: MobGoal>(
    user: *mut c_void,
    ctx: abi::Ctx,
    mob: *const GoalMob,
) -> abi::Bool {
    // SAFETY: `user` is the goal's box; the record is valid for the call.
    abi::Bool::from(unsafe { call(user, ctx, mob, G::can_use) }.unwrap_or(false))
}

unsafe extern "C" fn can_continue<G: MobGoal>(
    user: *mut c_void,
    ctx: abi::Ctx,
    mob: *const GoalMob,
) -> abi::Bool {
    // SAFETY: as above.
    abi::Bool::from(unsafe { call(user, ctx, mob, G::can_continue) }.unwrap_or(false))
}

unsafe extern "C" fn start<G: MobGoal>(user: *mut c_void, ctx: abi::Ctx, mob: *const GoalMob) {
    // SAFETY: as above.
    let _ = unsafe { call(user, ctx, mob, G::start) };
}

unsafe extern "C" fn stop<G: MobGoal>(user: *mut c_void, ctx: abi::Ctx, mob: *const GoalMob) {
    // SAFETY: as above.
    let _ = unsafe { call(user, ctx, mob, G::stop) };
}

unsafe extern "C" fn tick<G: MobGoal>(
    user: *mut c_void,
    ctx: abi::Ctx,
    mob: *const GoalMob,
    action: *mut GoalAction,
) {
    // SAFETY: as above; the action is the host's, exclusive for the call.
    unsafe {
        if let Some(action) = action.as_mut() {
            let _ = call(user, ctx, mob, |goal: &G, ctx, mob| {
                goal.tick(ctx, mob, action);
            });
        }
    }
}

impl EntityMut<'_> {
    /// Adds a goal with a context to a mob; its id, for
    /// [`EntityMut::remove_goal`].
    pub fn add_context_goal<G: MobGoal>(&self, goal: ContextGoal<G>) -> Result<u64> {
        add(self.ctx(), self.uuid(), goal)
    }
}

fn add<G: MobGoal>(ctx: &Ctx<'_>, mob: Uuid, goal: ContextGoal<G>) -> Result<u64> {
    let user = Handover::new(goal.goal);
    let spec = ContextGoalSpec {
        size: abi::size_of::<ContextGoalSpec>(),
        priority: goal.priority,
        flags: goal.flags,
        target: abi::Bool::from(goal.target),
        key: goal.key.raw(),
        can_use: can_use::<G>,
        can_continue: Some(can_continue::<G>),
        start: Some(start::<G>),
        stop: Some(stop::<G>),
        tick: tick::<G>,
        drop: Some(drop_box::<G>),
        user: user.user(),
    };
    // SAFETY: the functions match `user`, which stays valid until the host drops it.
    user.settle(unsafe { raw::ai::add_context_goal(ctx, mob, &spec) })
}
