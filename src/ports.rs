use std::process::Command;

/// A socket row displayed in the Ports & Connexions tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocketInfo {
    pub protocol: String,
    pub state: String,
    pub local_addr: String,
    pub local_port: u16,
    pub peer_addr: String,
    pub process_name: String,
    pub pid: Option<u32>,
}

/// How reachable a listening address is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressScope {
    /// Bound to every interface (`0.0.0.0`, `*`, `[::]`).
    Exposed,
    /// Bound to `127.0.0.0/8` or `::1`.
    Loopback,
    /// Bound to one specific interface address.
    Specific,
}

impl SocketInfo {
    pub fn is_listening(&self) -> bool {
        self.state.eq_ignore_ascii_case("LISTEN")
    }

    pub fn is_established(&self) -> bool {
        self.state.eq_ignore_ascii_case("ESTAB")
    }

    /// Matches the local port or the process name, case-insensitively.
    pub fn matches(&self, filter: &str) -> bool {
        if filter.is_empty() {
            return true;
        }

        let filter = filter.to_lowercase();
        self.local_port.to_string().contains(&filter)
            || self.process_name.to_lowercase().contains(&filter)
    }

    pub fn address_scope(&self) -> AddressScope {
        address_scope(&self.local_addr)
    }

    /// `name (pid)`, or `-` when `ss` could not read the process.
    pub fn process_label(&self) -> String {
        match self.pid {
            Some(pid) => format!("{} ({pid})", self.process_name),
            None => self.process_name.clone(),
        }
    }
}

/// Aggregate counters displayed above the socket table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SocketSummary {
    pub total: usize,
    pub listening: usize,
    pub established: usize,
}

pub fn summarize(sockets: &[SocketInfo]) -> SocketSummary {
    let mut summary = SocketSummary {
        total: sockets.len(),
        ..SocketSummary::default()
    };

    for socket in sockets {
        if socket.is_listening() {
            summary.listening += 1;
        }
        if socket.is_established() {
            summary.established += 1;
        }
    }

    summary
}

/// Filters then keeps the default state/port ordering.
pub fn filter_sockets<'a>(
    sockets: &'a [SocketInfo],
    only_listening: bool,
    filter: &str,
) -> Vec<&'a SocketInfo> {
    sockets
        .iter()
        .filter(|socket| !only_listening || socket.is_listening())
        .filter(|socket| socket.matches(filter))
        .collect()
}

/// Parses the header-less `ss -tunapH` output and sorts the rows.
pub fn parse_ss(output: &str) -> Vec<SocketInfo> {
    let mut sockets: Vec<SocketInfo> = output.lines().filter_map(parse_line).collect();
    sort_sockets(&mut sockets);
    sockets
}

/// `LISTEN` first, `ESTAB` second, then by ascending local port.
pub fn sort_sockets(sockets: &mut [SocketInfo]) {
    sockets.sort_by(|left, right| {
        state_rank(&left.state)
            .cmp(&state_rank(&right.state))
            .then_with(|| left.local_port.cmp(&right.local_port))
            .then_with(|| left.protocol.cmp(&right.protocol))
            .then_with(|| left.local_addr.cmp(&right.local_addr))
            .then_with(|| left.pid.cmp(&right.pid))
    });
}

/// Runs `ss -tunapH` and returns the parsed sockets.
pub fn fetch_sockets() -> Result<Vec<SocketInfo>, String> {
    let output = Command::new("ss")
        .arg("-tunapH")
        .output()
        .map_err(|error| format!("ss introuvable : {error}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(if stderr.is_empty() {
            format!("ss a échoué (code {})", output.status)
        } else {
            format!("ss a échoué : {stderr}")
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_ss(&stdout))
}

/// Strips brackets, scope suffixes and trailing ports to classify an address.
pub fn address_scope(address: &str) -> AddressScope {
    let address = address.trim_start_matches('[');
    let address = address.split(']').next().unwrap_or(address);
    let address = address.split('%').next().unwrap_or(address);

    if matches!(address, "0.0.0.0" | "*" | "::") {
        AddressScope::Exposed
    } else if address == "::1" || address == "localhost" || address.starts_with("127.") {
        AddressScope::Loopback
    } else {
        AddressScope::Specific
    }
}

fn state_rank(state: &str) -> u8 {
    if state.eq_ignore_ascii_case("LISTEN") {
        0
    } else if state.eq_ignore_ascii_case("ESTAB") {
        1
    } else {
        2
    }
}

fn parse_line(line: &str) -> Option<SocketInfo> {
    let (fields, process_field) = split_fields(line);
    if fields.len() < 6 {
        return None;
    }

    let (local_addr, local_port) = parse_endpoint(fields[4]);
    let peer_addr = fields[5].to_owned();
    let protocol = normalize_protocol(fields[0], &local_addr, &peer_addr);
    let (process_name, pid) = parse_process(process_field);

    Some(SocketInfo {
        protocol,
        state: fields[1].to_owned(),
        local_addr,
        local_port,
        peer_addr,
        process_name,
        pid,
    })
}

/// Splits the first six `ss` columns and keeps the rest (process names may
/// contain spaces).
fn split_fields(line: &str) -> (Vec<&str>, &str) {
    let mut rest = line.trim();
    let mut fields = Vec::with_capacity(6);

    for _ in 0..6 {
        if rest.is_empty() {
            break;
        }

        match rest.find(char::is_whitespace) {
            Some(index) => {
                fields.push(&rest[..index]);
                rest = rest[index..].trim_start();
            }
            None => {
                fields.push(rest);
                rest = "";
            }
        }
    }

    (fields, rest)
}

/// `[::]:22` -> (`[::]`, 22), `127.0.0.1:11434` -> (`127.0.0.1`, 11434).
fn parse_endpoint(endpoint: &str) -> (String, u16) {
    match endpoint.rsplit_once(':') {
        Some((address, port)) => {
            let port = port.parse::<u16>().unwrap_or(0);
            (address.to_owned(), port)
        }
        None => (endpoint.to_owned(), 0),
    }
}

/// `ss` prints `tcp`/`udp` for IPv6 too on some versions; derive the `6` suffix
/// from the address itself.
fn normalize_protocol(netid: &str, local_addr: &str, peer_addr: &str) -> String {
    let base = netid.to_ascii_lowercase();
    if base.ends_with('6') {
        return base;
    }

    let ipv6 = local_addr.starts_with('[')
        || peer_addr.starts_with('[')
        || local_addr.matches(':').count() >= 2;

    if ipv6 { format!("{base}6") } else { base }
}

/// Extracts the first `users:(("name",pid=123,fd=4))` entry.
fn parse_process(field: &str) -> (String, Option<u32>) {
    let Some(start) = field.find('"') else {
        return ("-".to_owned(), None);
    };

    let after_quote = &field[start + 1..];
    let Some(end) = after_quote.find('"') else {
        return ("-".to_owned(), None);
    };

    let name = &after_quote[..end];
    let process_name = if name.is_empty() {
        "-".to_owned()
    } else {
        name.to_owned()
    };

    let pid = after_quote[end + 1..].find("pid=").and_then(|index| {
        let digits = &after_quote[end + 1 + index + 4..];
        let digits = digits
            .split(|character: char| !character.is_ascii_digit())
            .next()
            .unwrap_or("");
        digits.parse::<u32>().ok()
    });

    (process_name, pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
tcp   ESTAB      0      0            192.168.1.10:22    192.168.1.5:54321 users:((\"sshd\",pid=1234,fd=4))
tcp   LISTEN     0      4096               *:11434            *:* users:((\"ollama\",pid=999,fd=3))
tcp   LISTEN     0      128          127.0.0.1:631       0.0.0.0:* users:((\"cupsd\",pid=555,fd=7))
tcp   LISTEN     0      128          127.0.0.1:11434       0.0.0.0:*
tcp   LISTEN     0      128             [::]:22            [::]:* users:((\"sshd\",pid=1234,fd=3))
udp   UNCONN     0      0          0.0.0.0:5353         0.0.0.0:*
udp   UNCONN     0      0             [::]:34827           [::]:*
tcp6  LISTEN     0      128             [::1]:631            [::]:* users:((\"cupsd\",pid=555,fd=8))
";

    fn sample_sockets() -> Vec<SocketInfo> {
        parse_ss(SAMPLE)
    }

    #[test]
    fn parses_ipv4_listen_with_process() {
        let sockets = sample_sockets();
        let socket = sockets
            .iter()
            .find(|socket| socket.local_port == 11434 && socket.local_addr == "127.0.0.1")
            .expect("IPv4 listener should be parsed");

        assert_eq!(socket.protocol, "tcp");
        assert_eq!(socket.state, "LISTEN");
        assert_eq!(socket.peer_addr, "0.0.0.0:*");
        assert_eq!(socket.process_name, "-");
        assert_eq!(socket.pid, None);
        assert_eq!(socket.address_scope(), AddressScope::Loopback);
    }

    #[test]
    fn parses_ipv6_listen_with_brackets() {
        let sockets = sample_sockets();
        let socket = sockets
            .iter()
            .find(|socket| socket.local_addr == "[::]" && socket.local_port == 22)
            .expect("IPv6 listener should be parsed");

        assert_eq!(socket.protocol, "tcp6");
        assert_eq!(socket.state, "LISTEN");
        assert_eq!(socket.peer_addr, "[::]:*");
        assert_eq!(socket.process_name, "sshd");
        assert_eq!(socket.pid, Some(1234));
        assert_eq!(socket.address_scope(), AddressScope::Exposed);
    }

    #[test]
    fn parses_ipv6_loopback_and_udp6() {
        let sockets = sample_sockets();

        let loopback = sockets
            .iter()
            .find(|socket| socket.local_addr == "[::1]")
            .expect("IPv6 loopback should be parsed");
        assert_eq!(loopback.protocol, "tcp6");
        assert_eq!(loopback.address_scope(), AddressScope::Loopback);

        let udp6 = sockets
            .iter()
            .find(|socket| socket.local_port == 34827)
            .expect("IPv6 UDP socket should be parsed");
        assert_eq!(udp6.protocol, "udp6");
        assert_eq!(udp6.state, "UNCONN");
        assert_eq!(udp6.address_scope(), AddressScope::Exposed);
    }

    #[test]
    fn parses_wildcards_and_missing_processes() {
        let sockets = sample_sockets();

        let wildcard = sockets
            .iter()
            .find(|socket| socket.local_addr == "*" && socket.local_port == 11434)
            .expect("wildcard listener should be parsed");
        assert_eq!(wildcard.protocol, "tcp");
        assert_eq!(wildcard.process_name, "ollama");
        assert_eq!(wildcard.pid, Some(999));
        assert_eq!(wildcard.address_scope(), AddressScope::Exposed);

        let udp = sockets
            .iter()
            .find(|socket| socket.local_port == 5353)
            .expect("UDP socket should be parsed");
        assert_eq!(udp.protocol, "udp");
        assert_eq!(udp.process_name, "-");
        assert_eq!(udp.pid, None);
    }

    #[test]
    fn parses_established_connections() {
        let sockets = sample_sockets();
        let socket = sockets
            .iter()
            .find(|socket| socket.state == "ESTAB")
            .expect("established connection should be parsed");

        assert_eq!(socket.local_addr, "192.168.1.10");
        assert_eq!(socket.local_port, 22);
        assert_eq!(socket.peer_addr, "192.168.1.5:54321");
        assert_eq!(socket.process_name, "sshd");
        assert_eq!(socket.pid, Some(1234));
    }

    #[test]
    fn sorts_listen_first_then_by_local_port() {
        let sockets = sample_sockets();
        let states: Vec<&str> = sockets.iter().map(|socket| socket.state.as_str()).collect();

        assert_eq!(
            states,
            [
                "LISTEN", "LISTEN", "LISTEN", "LISTEN", "LISTEN", "ESTAB", "UNCONN", "UNCONN"
            ]
        );

        let listen_ports: Vec<u16> = sockets
            .iter()
            .filter(|socket| socket.is_listening())
            .map(|socket| socket.local_port)
            .collect();
        assert_eq!(listen_ports, [22, 631, 631, 11434, 11434]);
    }

    #[test]
    fn filters_by_port_or_process_name() {
        let sockets = sample_sockets();

        let by_port = filter_sockets(&sockets, false, "11434");
        assert_eq!(by_port.len(), 2);

        let by_process = filter_sockets(&sockets, false, "OLLAMA");
        assert_eq!(by_process.len(), 1);
        assert_eq!(by_process[0].local_addr, "*");

        let listening_only = filter_sockets(&sockets, true, "");
        assert!(listening_only.iter().all(|socket| socket.is_listening()));

        let combined = filter_sockets(&sockets, true, "cupsd");
        assert_eq!(combined.len(), 2);
    }

    #[test]
    fn summary_counts_listening_and_established_sockets() {
        let summary = summarize(&sample_sockets());
        assert_eq!(
            summary,
            SocketSummary {
                total: 8,
                listening: 5,
                established: 1,
            }
        );
        assert_eq!(summarize(&[]), SocketSummary::default());
    }

    #[test]
    fn classifies_exposed_loopback_and_specific_addresses() {
        assert_eq!(address_scope("0.0.0.0"), AddressScope::Exposed);
        assert_eq!(address_scope("*"), AddressScope::Exposed);
        assert_eq!(address_scope("[::]"), AddressScope::Exposed);
        assert_eq!(address_scope("::"), AddressScope::Exposed);
        assert_eq!(address_scope("127.0.0.1"), AddressScope::Loopback);
        assert_eq!(address_scope("127.0.0.53"), AddressScope::Loopback);
        assert_eq!(address_scope("[::1]"), AddressScope::Loopback);
        assert_eq!(address_scope("[::1]%lo"), AddressScope::Loopback);
        assert_eq!(address_scope("192.168.1.10"), AddressScope::Specific);
        assert_eq!(address_scope("[fe80::1]%eth0"), AddressScope::Specific);
    }

    #[test]
    fn parses_endpoints_with_or_without_brackets() {
        assert_eq!(
            parse_endpoint("127.0.0.1:11434"),
            ("127.0.0.1".to_owned(), 11434)
        );
        assert_eq!(parse_endpoint("[::]:22"), ("[::]".to_owned(), 22));
        assert_eq!(parse_endpoint("[::1]:631"), ("[::1]".to_owned(), 631));
        assert_eq!(
            parse_endpoint("127.0.0.53%lo:53"),
            ("127.0.0.53%lo".to_owned(), 53)
        );
        assert_eq!(parse_endpoint("*:*"), ("*".to_owned(), 0));
    }

    #[test]
    fn handles_process_names_with_spaces() {
        let socket = parse_line(
            "tcp LISTEN 0 128 127.0.0.1:9000 0.0.0.0:* users:((\"my daemon\",pid=42,fd=3))",
        )
        .expect("line should parse");
        assert_eq!(socket.process_name, "my daemon");
        assert_eq!(socket.pid, Some(42));
    }

    #[test]
    fn ignores_malformed_lines() {
        assert!(parse_ss("garbage\n\nnot a socket line\n").is_empty());
    }
}
