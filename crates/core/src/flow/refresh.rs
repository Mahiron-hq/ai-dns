//! Lets running programs pick up a change without a restart: they keep using connections that
//! were opened before it.

use std::net::IpAddr;

use super::Deps;
use crate::services::Service;

/// Where the services' names lead right now, as applications see them.
pub(crate) fn addresses(deps: &Deps, services: &[Service]) -> Vec<IpAddr> {
    let names: Vec<String> = services.iter().map(|s| s.domain.clone()).collect();
    let mut all: Vec<IpAddr> = deps
        .network
        .system_resolve(&names)
        .into_iter()
        .filter_map(Result::ok)
        .flatten()
        .filter(|a| crate::net::is_public(*a))
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// Closes the connections to addresses the services no longer lead to. When that fails, asks for
/// a browser restart instead.
pub(crate) fn programs(deps: &mut Deps, services: &[Service], before: &[IpAddr], policies: bool) {
    if policies
        && deps.platform.capabilities().browser_policies
        && let Err(e) = deps.platform.refresh_policies()
    {
        deps.trace(format!("policy refresh: {e}"));
    }
    let after = addresses(deps, services);
    let stale: Vec<IpAddr> = before
        .iter()
        .filter(|a| !after.contains(a))
        .copied()
        .collect();
    let closed = if stale.is_empty() {
        Ok(0)
    } else {
        deps.platform.drop_connections(&stale)
    };
    let open = crate::environment::running_browsers(&deps.platform.processes().unwrap_or_default());
    // Windows can close only IPv4 connections; IPv6 ones stay until the browser restarts.
    let ipv6_left = deps.platform.capabilities().kind == crate::platform::PlatformKind::Windows
        && stale.iter().any(IpAddr::is_ipv6);
    match closed {
        Ok(count) => {
            deps.trace(format!(
                "old addresses {stale:?}, connections closed: {count}"
            ));
            if !open.is_empty() && ipv6_left {
                deps.warn("Common.RestartBrowsers", &[open.join(", ")]);
            } else if !open.is_empty() {
                deps.note("Common.BrowsersRefreshed", &[]);
            }
        }
        Err(e) => {
            deps.trace(format!("closing old connections: {e}"));
            if !open.is_empty() {
                deps.warn("Common.RestartBrowsers", &[open.join(", ")]);
            }
        }
    }
}
