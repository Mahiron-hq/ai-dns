//! A cheap fingerprint of the network layout, for noticing VPN and adapter changes.

use std::hash::{DefaultHasher, Hash, Hasher};

use aidns_core::platform::Platform;

pub fn signature(platform: &dyn Platform) -> u64 {
    let mut hasher = DefaultHasher::new();
    for route in platform.default_routes().unwrap_or_default() {
        format!("{route:?}").hash(&mut hasher);
    }
    for adapter in platform.adapters().unwrap_or_default() {
        if adapter.up {
            (adapter.id, adapter.dns).hash(&mut hasher);
        }
    }
    hasher.finish()
}
