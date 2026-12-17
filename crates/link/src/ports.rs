// SPDX-License-Identifier: Apache-2.0

/// Ports to which a browser does not connect, and therefore the TV app cannot either: the "bad ports" of the Fetch standard,
/// which Chromium applies to WebSocket connections too. Older versions of Chromium have fewer of them.
pub const BROWSER_BLOCKED_PORTS: &[u16] = &[
    1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102,
    103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465,
    512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993,
    995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668,
    6669, 6679, 6697, 10080,
];

/// Whether the TV app can connect to the PC on this port.
pub fn tv_can_use_port(port: u16) -> bool {
    port != 0 && !BROWSER_BLOCKED_PORTS.contains(&port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usual_ports_can_be_used() {
        assert!(tv_can_use_port(41230));
        assert!(tv_can_use_port(8080));
        for port in [0, 22, 6000, 6666, 10080] {
            assert!(!tv_can_use_port(port), "{port}");
        }
        assert!(BROWSER_BLOCKED_PORTS.is_sorted());
    }
}
