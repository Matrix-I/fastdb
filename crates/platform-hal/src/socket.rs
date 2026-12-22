use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbKind {
    Postgres,
    MySql,
}

/// Port of the server that owns the well-known MySQL socket paths.
const MYSQL_DEFAULT_PORT: u16 = 3306;

/// Find an existing Unix domain socket for a local server on macOS and Linux.
pub fn detect_local_unix_socket(kind: DbKind, host: &str, port: u16) -> Option<PathBuf> {
    socket_candidates(kind, host, port)
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.exists())
}

/// Socket paths that can belong to the server at `host:port`; an empty host means `localhost`.
fn socket_candidates(kind: DbKind, host: &str, port: u16) -> Vec<String> {
    let is_localhost = host.is_empty() || host == "localhost";
    match kind {
        DbKind::Postgres if is_localhost || host == "127.0.0.1" || host == "::1" => vec![
            format!("/tmp/.s.PGSQL.{port}"), // macOS (Homebrew / Postgres.app)
            format!("/var/run/postgresql/.s.PGSQL.{port}"), // Linux (Debian/Ubuntu)
            format!("/run/postgresql/.s.PGSQL.{port}"), // Linux (Arch/Fedora)
        ],
        // MySQL socket names carry no port, so another port may be a different server (such as
        // a container). A loopback IP asks for TCP, as in the MySQL command-line client.
        DbKind::MySql if is_localhost && port == MYSQL_DEFAULT_PORT => vec![
            "/tmp/mysql.sock".to_string(),             // macOS
            "/var/run/mysqld/mysqld.sock".to_string(), // Linux (Ubuntu/Debian)
            "/var/lib/mysql/mysql.sock".to_string(),   // Linux (RHEL/Fedora)
        ],
        DbKind::Postgres | DbKind::MySql => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_remote_host_skips_socket() {
        assert_eq!(
            detect_local_unix_socket(DbKind::Postgres, "db.example.com", 5432),
            None
        );
        assert_eq!(
            detect_local_unix_socket(DbKind::MySql, "192.168.1.100", 3306),
            None
        );
    }

    #[test]
    fn mysql_uses_the_default_sockets_for_localhost_on_the_default_port() {
        for host in ["localhost", ""] {
            assert_eq!(
                socket_candidates(DbKind::MySql, host, 3306),
                [
                    "/tmp/mysql.sock",
                    "/var/run/mysqld/mysqld.sock",
                    "/var/lib/mysql/mysql.sock",
                ],
                "{host:?}"
            );
        }
    }

    #[test]
    fn mysql_has_no_socket_for_other_ports_or_hosts() {
        for (host, port) in [
            ("localhost", 3307),
            ("", 3307),
            ("127.0.0.1", 3306),
            ("127.0.0.1", 3307),
            ("::1", 3306),
            ("::1", 3307),
            ("db.example.com", 3306),
        ] {
            assert!(
                socket_candidates(DbKind::MySql, host, port).is_empty(),
                "{host:?}:{port}"
            );
        }
    }

    #[test]
    fn postgres_sockets_carry_the_port_for_every_local_host() {
        for host in ["localhost", "127.0.0.1", "::1", ""] {
            assert_eq!(
                socket_candidates(DbKind::Postgres, host, 5433),
                [
                    "/tmp/.s.PGSQL.5433",
                    "/var/run/postgresql/.s.PGSQL.5433",
                    "/run/postgresql/.s.PGSQL.5433",
                ],
                "{host:?}"
            );
        }
        assert!(socket_candidates(DbKind::Postgres, "db.example.com", 5433).is_empty());
    }
}
