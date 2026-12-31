use std::collections::BTreeSet;
use std::net::IpAddr;

pub(crate) fn interface_addresses() -> Option<BTreeSet<IpAddr>> {
    match sysinfo::Networks::new_with_refreshed_list() {
        Ok(networks) => Some(
            networks
                .values()
                .flat_map(|network| network.ip_networks().iter().map(|ip| ip.addr))
                .collect(),
        ),
        Err(error) => {
            tracing::warn!("cannot list this machine's addresses: {error}");
            None
        }
    }
}
