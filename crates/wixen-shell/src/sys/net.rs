//! Network status for the bar's `network` module: Ethernet / Wi-Fi (signal), Internet access,
//! VPN. Sampled every few seconds on a background thread (the adapter list takes a moment).

use std::sync::{Mutex, Once};
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::NetworkManagement::WiFi::{
    wlan_interface_state_connected, wlan_intf_opcode_current_connection, WlanCloseHandle, WlanEnumInterfaces,
    WlanFreeMemory, WlanOpenHandle, WlanQueryInterface, WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST,
};
use windows::Win32::Networking::NetworkListManager::{
    INetworkListManager, NetworkListManager, NLM_CONNECTIVITY_IPV4_INTERNET, NLM_CONNECTIVITY_IPV6_INTERNET,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    None,
    Ethernet,
    /// Signal quality 0..100.
    Wifi(u8),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetState {
    pub link: Link,
    pub internet: bool,
    pub vpn: bool,
    /// Wi-Fi network name, or the adapter's name ("Ethernet").
    pub name: String,
    /// IPv4 address of the connection.
    pub ip: String,
    /// Name of the active VPN adapter.
    pub vpn_name: String,
}

static STATE: Mutex<Option<NetState>> = Mutex::new(None);

/// Latest sample (None until the first one).
pub fn state() -> Option<NetState> {
    STATE.lock().ok().and_then(|s| s.clone())
}

/// Sample now (the network panel opens with fresh data).
pub fn refresh_now() {
    let _ = std::thread::Builder::new()
        .name("wixen-net-now".into())
        .spawn(|| unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let nlm: Option<INetworkListManager> = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok();
            let s = sample(nlm.as_ref());
            if let Ok(mut g) = STATE.lock() {
                *g = Some(s);
            }
        });
}

/// First IPv4 unicast address of an adapter.
unsafe fn ipv4(a: &IP_ADAPTER_ADDRESSES_LH) -> Option<String> {
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    let mut u = a.FirstUnicastAddress;
    while let Some(ua) = u.as_ref() {
        let sa = ua.Address.lpSockaddr;
        if !sa.is_null() && (*sa).sa_family == AF_INET {
            let b = (*(sa as *const SOCKADDR_IN)).sin_addr.S_un.S_un_b;
            return Some(format!("{}.{}.{}.{}", b.s_b1, b.s_b2, b.s_b3, b.s_b4));
        }
        u = ua.Next;
    }
    None
}

/// Start sampling (once).
pub fn start() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("wixen-net".into()).spawn(|| unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let nlm: Option<INetworkListManager> = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok();
            loop {
                let s = sample(nlm.as_ref());
                if let Ok(mut g) = STATE.lock() {
                    *g = Some(s);
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    });
}

const IF_TYPE_ETHERNET: u32 = 6;
const IF_TYPE_WIFI: u32 = 71;

fn is_vpn(desc: &str) -> bool {
    let d = desc.to_lowercase();
    [
        "pangp",
        "globalprotect",
        "vpn",
        "wireguard",
        "tap-windows",
        "openvpn",
        "anyconnect",
        "fortinet",
        "wintun",
    ]
    .iter()
    .any(|k| d.contains(k))
}

/// The adapters (`IP_ADAPTER_ADDRESSES_LH` list in an 8-aligned buffer; empty on failure).
unsafe fn adapters() -> Vec<u64> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024u32;
    let mut buf: Vec<u64> = Vec::new();
    for _ in 0..3 {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        let r = GetAdaptersAddresses(
            0,
            flags,
            None,
            Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
            &mut size,
        );
        if r == 0 {
            break;
        }
        // ERROR_BUFFER_OVERFLOW: `size` now holds what is needed.
        if r != 111 {
            buf.clear();
            break;
        }
    }
    buf
}

/// Walk the adapters of `buf` (from [`adapters`]).
unsafe fn each_adapter(buf: &[u64], mut f: impl FnMut(&IP_ADAPTER_ADDRESSES_LH)) {
    let mut p = if buf.is_empty() {
        std::ptr::null()
    } else {
        buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH
    };
    while let Some(a) = p.as_ref() {
        p = a.Next;
        f(a);
    }
}

/// IPv4 address and prefix length of each connected adapter whose network Windows counts as
/// private or domain, never public: where screen sharing announces itself and listens. COM
/// must be initialised on the calling thread.
pub fn private_nets() -> Vec<(std::net::Ipv4Addr, u8)> {
    use windows::Win32::Networking::NetworkListManager::NLM_NETWORK_CATEGORY_PUBLIC;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    let mut ids = Vec::new();
    // SAFETY: COM calls on objects we hold; the adapter list is read while its buffer lives.
    unsafe {
        let Ok(nlm) = CoCreateInstance::<_, INetworkListManager>(&NetworkListManager, None, CLSCTX_ALL) else {
            return Vec::new();
        };
        if let Ok(conns) = nlm.GetNetworkConnections() {
            loop {
                let mut c = [None];
                let mut n = 0u32;
                if conns.Next(&mut c, Some(&mut n)).is_err() || n == 0 {
                    break;
                }
                let Some(c) = c[0].take() else { break };
                let private = c
                    .GetNetwork()
                    .and_then(|n| n.GetCategory())
                    .is_ok_and(|cat| cat != NLM_NETWORK_CATEGORY_PUBLIC);
                if let (true, Ok(id)) = (private, c.GetAdapterId()) {
                    ids.push(id);
                }
            }
        }
        let mut out = Vec::new();
        each_adapter(&adapters(), |a| {
            let name = a.AdapterName.to_string().unwrap_or_default();
            let id = windows::core::GUID::try_from(name.trim_matches(['{', '}'])).ok();
            if a.OperStatus != IfOperStatusUp || !id.is_some_and(|id| ids.contains(&id)) {
                return;
            }
            let mut u = a.FirstUnicastAddress;
            while let Some(ua) = u.as_ref() {
                let sa = ua.Address.lpSockaddr;
                if !sa.is_null() && (*sa).sa_family == AF_INET {
                    let b = (*(sa as *const SOCKADDR_IN)).sin_addr.S_un.S_un_b;
                    out.push((
                        std::net::Ipv4Addr::new(b.s_b1, b.s_b2, b.s_b3, b.s_b4),
                        ua.OnLinkPrefixLength,
                    ));
                }
                u = ua.Next;
            }
        });
        out
    }
}

unsafe fn sample(nlm: Option<&INetworkListManager>) -> NetState {
    let mut st = NetState::default();
    let buf = adapters();
    // The physical link carrying the default route (lowest metric): (metric, link, name, ip).
    let mut best: Option<(u32, Link, String, String)> = None;
    let mut p = if buf.is_empty() {
        std::ptr::null()
    } else {
        buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH
    };
    while let Some(a) = p.as_ref() {
        p = a.Next;
        if a.OperStatus != IfOperStatusUp {
            continue;
        }
        let desc = a.Description.to_string().unwrap_or_default();
        if is_vpn(&desc) {
            if !a.FirstUnicastAddress.is_null() {
                st.vpn = true;
                st.vpn_name = a.FriendlyName.to_string().unwrap_or(desc);
            }
            continue;
        }
        if a.FirstGatewayAddress.is_null() {
            continue;
        }
        let link = match a.IfType {
            IF_TYPE_ETHERNET => Link::Ethernet,
            IF_TYPE_WIFI => Link::Wifi(100),
            _ => continue,
        };
        if best.as_ref().is_none_or(|b| a.Ipv4Metric < b.0) {
            let name = a.FriendlyName.to_string().unwrap_or_default();
            best = Some((a.Ipv4Metric, link, name, ipv4(a).unwrap_or_default()));
        }
    }
    if let Some((_, link, name, ip)) = best {
        st.link = link;
        st.name = name;
        st.ip = ip;
    }
    if st.link == Link::Wifi(100) {
        if let Some((q, ssid)) = wifi_info() {
            st.link = Link::Wifi(q);
            if !ssid.is_empty() {
                st.name = ssid;
            }
        }
    }
    st.internet = match nlm.and_then(|n| n.GetConnectivity().ok()) {
        Some(c) => (c.0 & (NLM_CONNECTIVITY_IPV4_INTERNET.0 | NLM_CONNECTIVITY_IPV6_INTERNET.0)) != 0,
        None => st.link != Link::None,
    };
    st
}

/// Signal quality (0..100) and network name of the connected Wi-Fi interface.
unsafe fn wifi_info() -> Option<(u8, String)> {
    let mut ver = 0u32;
    let mut h = HANDLE::default();
    if WlanOpenHandle(2, None, &mut ver, &mut h) != 0 {
        return None;
    }
    let mut out = None;
    let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    if WlanEnumInterfaces(h, None, &mut list) == 0 && !list.is_null() {
        let l = &*list;
        let infos = std::slice::from_raw_parts(l.InterfaceInfo.as_ptr(), l.dwNumberOfItems as usize);
        for i in infos.iter().filter(|i| i.isState == wlan_interface_state_connected) {
            let mut n = 0u32;
            let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
            if WlanQueryInterface(
                h,
                &i.InterfaceGuid,
                wlan_intf_opcode_current_connection,
                None,
                &mut n,
                &mut data,
                None,
            ) == 0
                && !data.is_null()
            {
                let attr = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
                let a = &attr.wlanAssociationAttributes;
                let ssid = String::from_utf8_lossy(&a.dot11Ssid.ucSSID[..(a.dot11Ssid.uSSIDLength as usize).min(32)])
                    .into_owned();
                out = Some((a.wlanSignalQuality.min(100) as u8, ssid));
                WlanFreeMemory(data);
                break;
            }
        }
        WlanFreeMemory(list as *const _);
    }
    WlanCloseHandle(h, None);
    out
}
