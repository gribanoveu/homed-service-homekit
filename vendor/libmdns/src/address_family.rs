use super::MDNS_PORT;
use if_addrs::{get_if_addrs, IfAddr};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

pub enum Inet {}

pub enum Inet6 {}

pub trait AddressFamily {
    type Addr: Into<IpAddr>;

    const ANY_ADDR: Self::Addr;
    const MDNS_GROUP: Self::Addr;

    const DOMAIN: Domain;

    fn join_multicast(socket: &Socket, multiaddr: &Self::Addr) -> io::Result<()>;

    fn configure_multicast(_socket: &Socket, _allowed_ips: &[IpAddr]) -> io::Result<()> {
        Ok(())
    }

    fn udp_socket() -> io::Result<Socket> {
        Socket::new(Self::DOMAIN, Type::DGRAM, Some(Protocol::UDP))
    }

    fn bind(allowed_ips: &[IpAddr]) -> io::Result<UdpSocket> {
        let addr: SockAddr = SocketAddr::new(Self::ANY_ADDR.into(), MDNS_PORT).into();
        let socket = Self::udp_socket()?;
        socket.set_reuse_address(true)?;
        socket.set_nonblocking(true)?;

        #[cfg(all(unix, not(any(target_os = "solaris", target_os = "illumos"))))]
        socket.set_reuse_port(true)?;

        socket.bind(&addr)?;
        Self::join_multicast(&socket, &Self::MDNS_GROUP)?;
        Self::configure_multicast(&socket, allowed_ips)?;
        Ok(socket.into())
    }
}

impl AddressFamily for Inet {
    type Addr = Ipv4Addr;

    const ANY_ADDR: Self::Addr = Ipv4Addr::UNSPECIFIED;
    const MDNS_GROUP: Self::Addr = Ipv4Addr::new(224, 0, 0, 251);

    const DOMAIN: Domain = Domain::IPV4;

    fn join_multicast(socket: &Socket, multiaddr: &Self::Addr) -> io::Result<()> {
        let addrs = get_one_nonloopback_ipv4_addr_per_iface()?;
        if addrs.is_empty() {
            socket.join_multicast_v4(multiaddr, &Ipv4Addr::UNSPECIFIED)
        } else {
            // TODO: If any join succeeds return success (log failures)
            for ip in addrs {
                socket.join_multicast_v4(multiaddr, &ip)?;
            }
            Ok(())
        }
    }

    fn configure_multicast(socket: &Socket, allowed_ips: &[IpAddr]) -> io::Result<()> {
        if let Some(ip) = allowed_ips.iter().find_map(|ip| match ip {
            IpAddr::V4(ip) => Some(*ip),
            IpAddr::V6(_) => None,
        }) {
            socket.set_multicast_if_v4(&ip)?;
            socket.set_multicast_ttl_v4(255)?;
        }
        Ok(())
    }
}

impl AddressFamily for Inet6 {
    type Addr = Ipv6Addr;

    const ANY_ADDR: Self::Addr = Ipv6Addr::UNSPECIFIED;
    const MDNS_GROUP: Self::Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);

    const DOMAIN: Domain = Domain::IPV6;

    fn join_multicast(socket: &Socket, multiaddr: &Self::Addr) -> io::Result<()> {
        let indexes = get_one_nonloopback_ipv6_index_per_iface()?;
        if indexes.is_empty() {
            socket.join_multicast_v6(multiaddr, 0)
        } else {
            // TODO: If any join succeeds return success (log failures)
            for ipv6_index in indexes {
                socket.join_multicast_v6(multiaddr, ipv6_index)?;
            }
            Ok(())
        }
    }
}

fn get_one_nonloopback_ipv6_index_per_iface() -> io::Result<Vec<u32>> {
    // There may be multiple ip addresses on a single interface and we join multicast by interface.
    // Joining multicast on the same interface multiple times returns an error
    // so we filter duplicate interfaces.
    let mut collected_interfaces = HashSet::new();
    Ok(get_if_addrs()?
        .into_iter()
        .filter_map(|iface| {
            if iface.is_loopback() {
                None
            } else if matches!(iface.addr, IfAddr::V6(_)) {
                if collected_interfaces.insert(iface.name.clone()) {
                    iface.index
                } else {
                    None
                }
            } else {
                None
            }
        })
        .collect())
}

fn get_one_nonloopback_ipv4_addr_per_iface() -> io::Result<Vec<Ipv4Addr>> {
    // There may be multiple ip addresses on a single interface and we join multicast by interface.
    // Joining multicast on the same interface multiple times returns an error
    // so we filter duplicate interfaces.
    let mut collected_interfaces = HashSet::new();
    Ok(get_if_addrs()?
        .into_iter()
        .filter_map(|iface| {
            if iface.is_loopback() {
                None
            } else if let IpAddr::V4(ip) = iface.ip() {
                if collected_interfaces.insert(iface.name.clone()) {
                    Some(ip)
                } else {
                    None
                }
            } else {
                None
            }
        })
        .collect())
}

