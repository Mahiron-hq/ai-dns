//! Direct calls into the IP Helper and Service Control Manager APIs.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use aidns_core::platform::{Route, SysError, SysResult};
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, GetIpForwardTable2, GetTcpTable, IP_ADAPTER_ADDRESSES_LH,
    MIB_IPFORWARD_TABLE2, MIB_TCP_STATE_DELETE_TCB, MIB_TCPROW_LH, MIB_TCPTABLE, SetTcpEntry,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
};
use windows_sys::Win32::System::GroupPolicy::RefreshPolicyEx;
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
};

const IF_TYPE_TUNNEL: u32 = 131;
const IF_TYPE_PPP: u32 = 23;

pub struct NativeAdapter {
    pub guid: String,
    pub index: u32,
    pub ipv6_index: u32,
    pub name: String,
    pub description: String,
    pub up: bool,
    pub tunnel: bool,
    pub gateway_v4: bool,
    pub gateway_v6: bool,
    pub dns: Vec<IpAddr>,
    pub ipv6_bound: bool,
    pub ipv4_metric: u32,
    pub ipv6_metric: u32,
}

/// Reads a socket address the API hands out.
///
/// # Safety
/// `address` must be null or point to a SOCKADDR of the family it declares.
unsafe fn sockaddr(address: *const SOCKADDR) -> Option<IpAddr> {
    if address.is_null() {
        return None;
    }
    // SAFETY: the caller guarantees a valid SOCKADDR; the family decides the concrete layout.
    unsafe {
        match (*address).sa_family {
            AF_INET => {
                let v4 = &*(address as *const SOCKADDR_IN);
                Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(
                    v4.sin_addr.S_un.S_addr,
                ))))
            }
            AF_INET6 => {
                let v6 = &*(address as *const SOCKADDR_IN6);
                Some(IpAddr::V6(Ipv6Addr::from(v6.sin6_addr.u.Byte)))
            }
            _ => None,
        }
    }
}

/// # Safety
/// `text` must be null or a NUL-terminated UTF-16 string.
unsafe fn wide(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut length = 0;
    // SAFETY: the string is NUL-terminated, so the loop stops inside it.
    unsafe {
        while *text.add(length) != 0 {
            length += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(text, length))
    }
}

/// # Safety
/// `text` must be null or a NUL-terminated byte string.
unsafe fn narrow(text: *const u8) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the string is NUL-terminated.
    unsafe {
        std::ffi::CStr::from_ptr(text.cast())
            .to_string_lossy()
            .into_owned()
    }
}

pub fn adapters() -> SysResult<Vec<NativeAdapter>> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut size: u32 = 32 * 1024;
    let mut buffer: Vec<u64> = Vec::new();
    let mut status = ERROR_BUFFER_OVERFLOW;
    for _ in 0..4 {
        buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer is at least `size` bytes and 8-byte aligned, as the API requires.
        status = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                flags,
                std::ptr::null(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != ERROR_BUFFER_OVERFLOW {
            break;
        }
    }
    if status != NO_ERROR {
        return Err(SysError::Failed(format!(
            "GetAdaptersAddresses failed: {status}"
        )));
    }
    let mut result = Vec::new();
    let mut current = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !current.is_null() {
        // SAFETY: the API filled the buffer with a linked list of adapters that stays valid while
        // `buffer` lives; every pointer read below belongs to that list.
        unsafe {
            let a = &*current;
            let mut dns = Vec::new();
            let mut server = a.FirstDnsServerAddress;
            while !server.is_null() {
                if let Some(ip) = sockaddr((*server).Address.lpSockaddr) {
                    dns.push(ip);
                }
                server = (*server).Next;
            }
            let mut gateway_v4 = false;
            let mut gateway_v6 = false;
            let mut gateway = a.FirstGatewayAddress;
            while !gateway.is_null() {
                match sockaddr((*gateway).Address.lpSockaddr) {
                    Some(IpAddr::V4(_)) => gateway_v4 = true,
                    Some(IpAddr::V6(_)) => gateway_v6 = true,
                    None => {}
                }
                gateway = (*gateway).Next;
            }
            result.push(NativeAdapter {
                guid: narrow(a.AdapterName),
                index: a.Anonymous1.Anonymous.IfIndex,
                ipv6_index: a.Ipv6IfIndex,
                name: wide(a.FriendlyName),
                description: wide(a.Description),
                up: a.OperStatus == IfOperStatusUp,
                tunnel: matches!(a.IfType, IF_TYPE_TUNNEL | IF_TYPE_PPP),
                gateway_v4,
                gateway_v6,
                dns,
                ipv6_bound: a.Ipv6IfIndex != 0,
                ipv4_metric: a.Ipv4Metric,
                ipv6_metric: a.Ipv6Metric,
            });
            current = a.Next;
        }
    }
    Ok(result)
}

pub fn default_routes() -> SysResult<Vec<Route>> {
    let adapters = adapters()?;
    let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    // SAFETY: the API allocates the table and stores its address in `table`.
    let status = unsafe { GetIpForwardTable2(AF_UNSPEC, &mut table) };
    if status != NO_ERROR || table.is_null() {
        return Err(SysError::Failed(format!(
            "GetIpForwardTable2 failed: {status}"
        )));
    }
    let mut routes = Vec::new();
    // SAFETY: the table holds NumEntries rows and stays valid until FreeMibTable.
    unsafe {
        let count = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), count);
        for row in rows {
            let v6 = row.DestinationPrefix.Prefix.si_family == AF_INET6;
            let prefix = row.DestinationPrefix.PrefixLength;
            if prefix > 1 || (prefix == 1 && v6) {
                continue;
            }
            let owner = adapters.iter().find(|a| {
                if v6 {
                    a.ipv6_index == row.InterfaceIndex
                } else {
                    a.index == row.InterfaceIndex
                }
            });
            if let Some(a) = owner {
                routes.push(Route {
                    adapter_id: a.guid.clone(),
                    metric: row.Metric,
                    interface_metric: if v6 { a.ipv6_metric } else { a.ipv4_metric },
                    prefix,
                    v6,
                });
            }
        }
        FreeMibTable(table.cast());
    }
    Ok(routes)
}

pub fn service_running(name: &str) -> bool {
    let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: handles are checked before use and closed exactly once; the name is NUL-terminated.
    unsafe {
        let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return false;
        }
        let service = OpenServiceW(manager, wide_name.as_ptr(), SERVICE_QUERY_STATUS);
        let mut running = false;
        if !service.is_null() {
            let mut status: SERVICE_STATUS = std::mem::zeroed();
            if QueryServiceStatus(service, &mut status) != 0 {
                running = status.dwCurrentState == SERVICE_RUNNING;
            }
            CloseServiceHandle(service);
        }
        CloseServiceHandle(manager);
        running
    }
}

/// Closes the IPv4 TCP connections to these addresses; Windows has no such call for IPv6.
pub fn drop_connections(addresses: &[IpAddr], port: u16) -> SysResult<usize> {
    let wanted: Vec<u32> = addresses
        .iter()
        .filter_map(|a| match a {
            IpAddr::V4(v4) => Some(u32::from_ne_bytes(v4.octets())),
            IpAddr::V6(_) => None,
        })
        .collect();
    if wanted.is_empty() {
        return Ok(0);
    }
    let mut size = 0u32;
    let mut buffer: Vec<u32> = Vec::new();
    let mut code = ERROR_INSUFFICIENT_BUFFER;
    // The table can grow between the two calls.
    for _ in 0..5 {
        buffer.resize((size as usize).div_ceil(4), 0);
        let table = if buffer.is_empty() {
            std::ptr::null_mut()
        } else {
            buffer.as_mut_ptr().cast::<MIB_TCPTABLE>()
        };
        // SAFETY: the buffer holds at least `size` bytes, aligned for the table.
        code = unsafe { GetTcpTable(table, &mut size, 0) };
        if code != ERROR_INSUFFICIENT_BUFFER {
            break;
        }
    }
    if code != NO_ERROR || buffer.is_empty() {
        return Err(SysError::Failed(format!("GetTcpTable: error {code}")));
    }
    // SAFETY: a successful call filled a table with dwNumEntries rows.
    let rows = unsafe {
        let table = buffer.as_ptr().cast::<MIB_TCPTABLE>();
        std::slice::from_raw_parts(
            (&raw const (*table).table).cast::<MIB_TCPROW_LH>(),
            (*table).dwNumEntries as usize,
        )
    };
    let mut closed = 0;
    let mut refused = None;
    for row in rows {
        let remote_port = u16::from_be(row.dwRemotePort as u16);
        if remote_port != port || !wanted.contains(&row.dwRemoteAddr) {
            continue;
        }
        let mut doomed = *row;
        doomed.Anonymous.dwState = MIB_TCP_STATE_DELETE_TCB as u32;
        // SAFETY: the row is a copy of one the system returned.
        match unsafe { SetTcpEntry(&doomed) } {
            NO_ERROR => closed += 1,
            code => refused = Some(code),
        }
    }
    match refused {
        Some(code) if closed == 0 => Err(SysError::Failed(format!("SetTcpEntry: error {code}"))),
        _ => Ok(closed),
    }
}

/// Group Policy notification: browsers read their policies again when it arrives.
pub fn refresh_policies() -> SysResult<()> {
    // SAFETY: the call takes no pointers.
    if unsafe { RefreshPolicyEx(1, 0) } == 0 {
        Err(SysError::Failed("RefreshPolicyEx failed".into()))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_reads() {
        let list = adapters().unwrap();
        assert!(list.iter().any(|a| a.index > 0 && a.guid.starts_with('{')));
        assert!(list.iter().any(|a| a.up));
        assert!(service_running("Dnscache") || service_running("Dhcp"));
        assert!(!service_running("aidns-no-such-service"));
        // SAFETY: null pointers are accepted and yield nothing.
        unsafe {
            assert_eq!(sockaddr(std::ptr::null()), None);
            assert_eq!(wide(std::ptr::null()), "");
            assert_eq!(narrow(std::ptr::null()), "");
        }
    }
}
