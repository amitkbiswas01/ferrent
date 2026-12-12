//! Who is on the other end of a loopback TCP connection?
//!
//! Any program on this computer can connect to 127.0.0.1, including programs of
//! other users. Linux lists every TCP socket with its owner in /proc/net/tcp,
//! so both sides of the local control API can check that the other side runs
//! as the same user:
//! - the server refuses requests from other users' programs (when no password
//!   is set), and
//! - the CLI refuses to send commands (and the password) to a program of
//!   another user that took the port first.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const TCP_LISTEN: u8 = 0x0A;

struct Entry {
    local: SocketAddr,
    remote: SocketAddr,
    state: u8,
    uid: u32,
}

/// Effective user id of this process.
pub fn my_uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("Uid:"))?;
    line.split_whitespace().nth(2)?.parse().ok()
}

/// All TCP sockets of this network namespace, or `None` if /proc is unavailable.
fn sockets() -> Option<Vec<Entry>> {
    let v4 = std::fs::read_to_string("/proc/net/tcp").ok();
    let v6 = std::fs::read_to_string("/proc/net/tcp6").ok();
    if v4.is_none() && v6.is_none() {
        return None;
    }
    let mut out = Vec::new();
    for text in [v4, v6].into_iter().flatten() {
        out.extend(text.lines().skip(1).filter_map(parse_line));
    }
    Some(out)
}

fn parse_line(line: &str) -> Option<Entry> {
    let f: Vec<&str> = line.split_whitespace().collect();
    Some(Entry {
        local: parse_addr(f.get(1)?)?,
        remote: parse_addr(f.get(2)?)?,
        state: u8::from_str_radix(f.get(3)?, 16).ok()?,
        uid: f.get(7)?.parse().ok()?,
    })
}

/// Parse `0100007F:2383` (IPv4) or a 32-digit IPv6 address. The kernel prints
/// each 32-bit word of the address in host byte order.
fn parse_addr(s: &str) -> Option<SocketAddr> {
    let (ip, port) = s.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let word = |i: usize| -> Option<[u8; 4]> {
        Some(
            u32::from_str_radix(ip.get(i * 8..i * 8 + 8)?, 16)
                .ok()?
                .to_ne_bytes(),
        )
    };
    let ip = match ip.len() {
        8 => IpAddr::V4(Ipv4Addr::from(word(0)?)),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                b[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
            }
            IpAddr::V6(Ipv6Addr::from(b))
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// Owner of the client socket of the connection `peer` -> `server`.
/// `None` if /proc can not be read or the connection is not listed.
pub fn connection_owner(server: SocketAddr, peer: SocketAddr) -> Option<u32> {
    sockets()?
        .into_iter()
        .find(|e| e.local == peer && e.remote == server)
        .map(|e| e.uid)
}

/// Can this platform tell who owns a socket?
pub fn available() -> bool {
    std::path::Path::new("/proc/net/tcp").exists()
}

/// Owners of the sockets listening on `port` that a connection to
/// 127.0.0.1:`port` could reach.
pub fn listener_owners(port: u16) -> Vec<u32> {
    let reachable = |ip: IpAddr| match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified(),
        IpAddr::V6(v6) => {
            v6.is_unspecified() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    };
    sockets()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.state == TCP_LISTEN && e.local.port() == port && reachable(e.local.ip()))
        .map(|e| e.uid)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_lines() {
        let line = "   0: 0100007F:2383 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 6401 1";
        let e = parse_line(line).unwrap();
        if cfg!(target_endian = "little") {
            assert_eq!(e.local, "127.0.0.1:9091".parse().unwrap());
            assert_eq!(e.remote, "127.0.0.1:50000".parse().unwrap());
        }
        assert_eq!(e.state, 1);
        assert_eq!(e.uid, 1000);

        let v6 = "0000000000000000FFFF00000100007F:2383";
        if cfg!(target_endian = "little") {
            assert_eq!(
                parse_addr(v6).unwrap(),
                "[::ffff:127.0.0.1]:9091".parse().unwrap()
            );
        }
    }

    #[test]
    fn finds_own_connection() {
        if !available() {
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = listener.local_addr().unwrap();
        let client = std::net::TcpStream::connect(server).unwrap();
        let peer = client.local_addr().unwrap();
        assert_eq!(connection_owner(server, peer), my_uid());
        assert!(listener_owners(server.port()).contains(&my_uid().unwrap()));
    }
}
