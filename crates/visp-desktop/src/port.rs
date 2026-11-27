use std::net::TcpListener;

/// Find an available port starting from `start`, trying up to `max_attempts` ports.
///
/// Binds to 127.0.0.1, immediately releases, and returns the port number.
/// In a local single-user scenario the TOCTOU race window is negligible.
pub fn find_available_port(start: u16, max_attempts: u16) -> Result<u16, String> {
    for i in 0..max_attempts {
        let port = start + i;
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => {
                drop(listener);
                return Ok(port);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(format!("Failed to bind port {port}: {e}")),
        }
    }
    Err(format!(
        "No available port found in range {start}..{}",
        start + max_attempts
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn test_find_available_port() {
        // Find a port that's definitely free
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let result = find_available_port(port, 1);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), port);
    }

    #[test]
    fn test_find_available_port_skip_occupied() {
        // Occupy a port, then try to find from that port
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();

        let result = find_available_port(port, 10);
        assert!(result.is_ok());
        // Should skip the occupied port and find the next one
        assert_ne!(result.unwrap(), port);
    }

    #[test]
    fn test_find_available_port_range_exhausted() {
        // Occupy multiple ports and try with insufficient attempts
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();

        let result = find_available_port(port, 1);
        assert!(result.is_err());
    }
}
