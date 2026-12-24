//! Permission checks with a native provider: what counts as set, as a default and as failed.

#![allow(clippy::expect_used, reason = "a test: a failed step fails it")]

use std::ffi::c_void;

use soulshale_abi::commands::{permission, permission_default};
use soulshale_abi::{Status, Str, Uuid, status};

use crate::api::route::tests::plugin_named;
use crate::permissions::{has_permission, permission_answer, permission_state};
use crate::{PermissionCheck, PermissionProvider, PluginHost, Shared};

const PLAYER: u128 = 1;

/// A provider with the wildcard `shop.*`, the denied node `shop.admin`, defaults of its own
/// and nodes it fails for.
unsafe extern "C" fn provide(
    _user: *mut c_void,
    _player: Uuid,
    node: Str,
    out: *mut u32,
) -> Status {
    // SAFETY: the host passes a valid node and output.
    let (node, out) = unsafe { (node.to_str().expect("a node"), &mut *out) };
    *out = match node {
        "shop.admin" => permission::DENY,
        "kit.on" => permission::ALLOW_BY_DEFAULT,
        "kit.off" | "soulshale.command.kept" => permission::DENY_BY_DEFAULT,
        "vanillite.command.old" | "vanillite.command.kept" => permission::ALLOW,
        "broken.answer" => 99,
        "broken.call" => return status::ERROR,
        _ if node.starts_with("shop.") => permission::ALLOW,
        _ => permission::UNDEFINED,
    };
    status::OK
}

fn host_with_provider() -> PluginHost {
    let host = PluginHost::empty();
    let plugin = plugin_named(&host, "perms", None);
    *host.inner.permission.write().expect("the slot") = Some(PermissionProvider {
        plugin: plugin.local,
        check: PermissionCheck::Plain(provide),
        user: Shared(std::ptr::null_mut()),
    });
    host
}

fn state(host: &PluginHost, node: &str) -> Result<u32, Status> {
    permission_state(&host.inner, PLAYER, node).map_err(|e| e.code)
}

/// `has_permission` for a player who is no operator and for an operator.
fn has(host: &PluginHost, node: &str) -> (bool, bool) {
    let has = |operator| has_permission(&host.inner, PLAYER, node, operator, None);
    (has(false), has(true))
}

#[test]
fn only_what_somebody_set_is_allowed_or_denied() {
    let host = host_with_provider();
    for (node, expected, granted) in [
        ("shop.buy", permission::ALLOW, (true, true)),
        ("shop.admin", permission::DENY, (false, false)),
        ("other.node", permission::UNDEFINED, (false, true)),
        (
            "bukkit.command.plugins",
            permission::UNDEFINED,
            (true, true),
        ),
        ("kit.on", permission::UNDEFINED, (true, true)),
        ("kit.off", permission::UNDEFINED, (false, false)),
        // The node's old name counts only where the provider does not know the new one.
        ("soulshale.command.old", permission::ALLOW, (true, true)),
        (
            "soulshale.command.kept",
            permission::UNDEFINED,
            (false, false),
        ),
    ] {
        assert_eq!(state(&host, node), Ok(expected), "{node}");
        assert_eq!(has(&host, node), granted, "{node}");
    }
    let answer = |node| permission_answer(&host.inner, PLAYER, node, true, None);
    assert_eq!(answer("kit.off"), Some(false));
    assert_eq!(answer("other.node"), None);
}

#[test]
fn a_failed_provider_is_an_error_and_denies() {
    let host = host_with_provider();
    for node in ["broken.answer", "broken.call"] {
        assert_eq!(state(&host, node), Err(status::ERROR), "{node}");
        assert_eq!(has(&host, node), (false, false), "{node}");
    }
}

#[test]
fn defaults_and_operators_are_not_set_but_grants_are() {
    let host = PluginHost::empty();
    let plugin = plugin_named(&host, "kits", None);
    for (node, default, granted) in [
        ("kits.true", permission_default::TRUE, (true, true)),
        ("kits.false", permission_default::FALSE, (false, false)),
        ("kits.op", permission_default::OP, (false, true)),
        ("kits.not_op", permission_default::NOT_OP, (true, false)),
    ] {
        let registered = host.inner.register_permission(&plugin, node, default);
        assert!(registered.is_ok(), "{node}");
        assert_eq!(state(&host, node), Ok(permission::UNDEFINED), "{node}");
        assert_eq!(has(&host, node), granted, "{node}");
    }
    let grants = &host.inner.grants;
    grants.add("kits", PLAYER, "kits.true", false, None);
    grants.add("kits", PLAYER, "kits.false", true, None);
    assert_eq!(state(&host, "kits.true"), Ok(permission::DENY));
    assert_eq!(state(&host, "kits.false"), Ok(permission::ALLOW));
}

#[test]
fn only_the_provider_announces_and_a_tick_joins_its_announcements() {
    let host = host_with_provider();
    let provider = host.inner.permission.read().expect("the slot");
    let provider = provider.as_ref().expect("a provider").plugin;
    let other = plugin_named(&host, "other", None).local;
    let announce = |plugin, player, commands| {
        let announced = host.inner.announce_permissions(plugin, player, commands);
        announced.map_err(|e| e.code)
    };
    assert_eq!(announce(other, None, true), Err(status::DENIED));
    assert!(host.take_announced_permissions().is_none());

    for (player, commands) in [(1, true), (1, false), (2, false)] {
        assert_eq!(announce(provider, Some(player), commands), Ok(()));
    }
    let announced = host.take_announced_permissions().expect("announcements");
    let concerns = [1, 2, 3].map(|player| announced.concerns(player));
    assert_eq!(concerns, [Some(true), Some(false), None]);
    assert!(host.take_announced_permissions().is_none());

    assert_eq!(announce(provider, Some(1), true), Ok(()));
    assert_eq!(announce(provider, None, false), Ok(()));
    let announced = host.take_announced_permissions().expect("announcements");
    let concerns = [1, 2].map(|player| announced.concerns(player));
    assert_eq!(concerns, [Some(true), Some(false)]);
}
