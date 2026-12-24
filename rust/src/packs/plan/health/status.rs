//! Minecraft's server-list status handshake, scoped to the launched listener.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

fn varint(mut value: u32, out: &mut Vec<u8>) {
    while value >= 128 {
        out.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    out.push(value as u8);
}
fn length(reader: &mut impl Read) -> Result<usize> {
    let mut value = 0u32;
    for i in 0..5 {
        let mut b = [0u8; 1];
        reader.read_exact(&mut b)?;
        ensure!(i < 4 || b[0] <= 15, "Invalid status length");
        value |= u32::from(b[0] & 127) << (7 * i);
        if b[0] & 128 == 0 {
            return Ok(value as usize);
        }
    }
    bail!("Truncated status length")
}
fn request(endpoint: SocketAddr) -> Vec<u8> {
    let host = endpoint.ip().to_string();
    let mut payload = vec![0];
    varint(u32::MAX, &mut payload);
    varint(host.len() as u32, &mut payload);
    payload.extend_from_slice(host.as_bytes());
    payload.extend_from_slice(&endpoint.port().to_be_bytes());
    payload.push(1);
    let mut frame = Vec::new();
    varint(payload.len() as u32, &mut frame);
    frame.extend(payload);
    frame.extend([1, 0]);
    frame
}
fn parse(bytes: &[u8]) -> Result<String> {
    let mut rest = bytes;
    ensure!(length(&mut rest)? == 0, "Unexpected Minecraft response");
    let size = length(&mut rest)?;
    let (json, extra) = rest
        .split_at_checked(size)
        .context("Incomplete Minecraft response")?;
    let body: serde_json::Value = serde_json::from_slice(json)?;
    if !extra.is_empty() {
        // Some modpacks (including Better MC) append a second length-prefixed
        // JSON object. Only the vanilla record may supply the server identity.
        let mut metadata = extra;
        let len = length(&mut metadata)?;
        ensure!(
            len == metadata.len()
                && len <= 65_536
                && serde_json::from_slice::<serde_json::Value>(metadata)?.is_object(),
            "Invalid modpack status extension"
        );
    }
    let description = &body["description"];
    Ok(description
        .as_str()
        .or_else(|| description["text"].as_str())
        .context("Missing Minecraft server description")?
        .to_owned())
}
pub(super) fn ping(addr: SocketAddr, pid: u32, nonce: Option<&str>) -> Result<()> {
    ensure!(
        owns(addr, pid)?,
        "The Minecraft port belongs to another process"
    );
    let timeout = Duration::from_secs(3);
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&request(addr))?;
    let count = length(&mut stream)?;
    ensure!(
        (2..=1_048_576).contains(&count),
        "Invalid Minecraft response size"
    );
    let mut payload = vec![0; count];
    stream.read_exact(&mut payload)?;
    let value = parse(&payload)?;
    ensure!(
        nonce.is_none_or(|n| value == n),
        "The Minecraft probe reached another server"
    );
    Ok(())
}

#[cfg(windows)]
fn owns(addr: SocketAddr, pid: u32) -> Result<bool> {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
            TCP_TABLE_OWNER_PID_LISTENER,
        },
        Networking::WinSock::{AF_INET, AF_INET6},
    };
    let matches = |owner, port: u32, ip: IpAddr| {
        owner == pid
            && u16::from_be(port as u16) == addr.port()
            && (ip.is_unspecified() || ip.to_canonical() == addr.ip().to_canonical())
    };
    for family in [AF_INET, AF_INET6] {
        let mut bytes = 0u32;
        // SAFETY: The first call returns the size required for the listener table.
        let status = unsafe {
            GetExtendedTcpTable(
                std::ptr::null_mut(),
                &mut bytes,
                0,
                family.into(),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if status != ERROR_INSUFFICIENT_BUFFER || !(4..=16 * 1024 * 1024).contains(&bytes) {
            continue;
        }
        let mut storage = vec![0u32; (bytes as usize).div_ceil(4)];
        // SAFETY: storage is suitably aligned and holds at least bytes bytes.
        let status = unsafe {
            GetExtendedTcpTable(
                storage.as_mut_ptr().cast(),
                &mut bytes,
                0,
                family.into(),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if status != NO_ERROR {
            continue;
        }
        let count = storage[0] as usize;
        let rows = &storage[1..];
        if family == AF_INET {
            ensure!(
                count <= std::mem::size_of_val(rows) / size_of::<MIB_TCPROW_OWNER_PID>(),
                "Invalid TCP table"
            );
            // SAFETY: the table is a DWORD count followed by count C rows with DWORD alignment.
            let records = unsafe {
                std::slice::from_raw_parts(rows.as_ptr().cast::<MIB_TCPROW_OWNER_PID>(), count)
            };
            if records.iter().any(|r| {
                matches(
                    r.dwOwningPid,
                    r.dwLocalPort,
                    Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).into(),
                )
            }) {
                return Ok(true);
            }
        } else {
            ensure!(
                count <= std::mem::size_of_val(rows) / size_of::<MIB_TCP6ROW_OWNER_PID>(),
                "Invalid IPv6 TCP table"
            );
            // SAFETY: the IPv6 table has the same DWORD alignment and a bounded row count.
            let records = unsafe {
                std::slice::from_raw_parts(rows.as_ptr().cast::<MIB_TCP6ROW_OWNER_PID>(), count)
            };
            if records.iter().any(|r| {
                matches(
                    r.dwOwningPid,
                    r.dwLocalPort,
                    Ipv6Addr::from(r.ucLocalAddr).into(),
                )
            }) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
#[cfg(not(windows))]
fn owns(_: SocketAddr, _: u32) -> Result<bool> {
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_overflows_and_only_reads_one_bounded_status_record() {
        assert!(length(&mut &[255, 255, 255, 255, 16][..]).is_err());
        let json = br#"{"description":{"text":"identity"}}"#;
        let mut data = vec![0, json.len() as u8];
        data.extend(json);
        assert_eq!(parse(&data).unwrap(), "identity");
        data.push(0);
        assert!(parse(&data).is_err());
    }
    #[test]
    fn accepts_the_pack_metadata_after_the_vanilla_status_without_trusting_it() {
        let status = br#"{"version":{"name":"1.21.1","protocol":767},"description":"A Minecraft Server","players":{"max":20,"online":0},"preventsChatReports":true}"#;
        let extra = br#"{"releaseType":"unknown","projectId":826731,"name":"Better Minecraft [FABRIC] 1.21.1","version":"v30"}"#;
        let mut packet = vec![0];
        for item in [status.as_slice(), extra.as_slice()] {
            varint(item.len() as u32, &mut packet);
            packet.extend(item);
        }
        assert_eq!(parse(&packet).unwrap(), "A Minecraft Server");
        packet.push(0);
        assert!(parse(&packet).is_err());
        packet.truncate(packet.len() - 2);
        assert!(parse(&packet).is_err());
        packet.push(b'!');
        assert!(parse(&packet).is_err());
        assert!(parse(&[0, 255, 255, 255, 255, 15]).is_err());
        // An extension must never substitute for the primary server identity.
        let mut wrong = vec![0, 2, b'{', b'}'];
        varint(status.len() as u32, &mut wrong);
        wrong.extend(status);
        assert!(parse(&wrong).is_err());
    }
    #[test]
    #[cfg(windows)]
    fn listener_pid_must_match_our_process() -> Result<()> {
        let socket = std::net::TcpListener::bind("127.0.0.1:0")?;
        assert!(owns(socket.local_addr()?, std::process::id())?);
        assert!(!owns(socket.local_addr()?, u32::MAX)?);
        Ok(())
    }
}
