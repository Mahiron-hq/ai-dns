//! Finds the tunnel a VPN sends the traffic through.

use aidns_core::environment::tunnel_route;
use aidns_core::platform::Platform;

pub fn tunnel(platform: &dyn Platform) -> Option<String> {
    let routes = platform.default_routes().ok()?;
    let adapters = platform.adapters().ok()?;
    tunnel_route(&routes, &adapters)
}
