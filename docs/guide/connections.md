# Connections

For v0.2.0, PostgreSQL is the required release acceptance provider. MariaDB,
Oracle, SQL Server and Db2 choices are disabled and labelled **Feature is coming**.
Existing profiles are retained but Test/Connect are blocked, including navigator
Connect. MySQL and SQLite remain available. Driver capabilities described below
do not imply that a deferred provider is enabled in the desktop app.

- **PostgreSQL** (`tokio-postgres`), **MySQL / MariaDB** (`mysql_async`) and **SQLite** (`rusqlite`, bundled). MariaDB has its own provider preset, saved identity and MySQL-compatible SQL handling.
- **Db2 for LUW**, **Oracle** and **SQL Server** support connections, SQL execution and streamed results through installed vendor ODBC drivers. The driver manager is bundled. See [provider setup and live tests](../PROVIDERS.md).
- TCP, or automatic local **Unix domain socket** discovery for PostgreSQL and MySQL. For PostgreSQL, FastDB looks for `.s.PGSQL.<port>` using the port in the profile. It checks `/tmp`, `/var/run/postgresql`, and `/run/postgresql`. For MySQL / MariaDB, FastDB uses a discovered socket only when the host is `localhost` (or empty) and the port is 3306. Every other profile, including `127.0.0.1` and `::1`, uses TCP to the configured host and port.
- **Database** may be left blank for PostgreSQL (the server uses the database named after the user) and MySQL / MariaDB (no default database is selected).
- Saved connections with create / edit / delete / test, plus quick presets per driver.
- **TLS for PostgreSQL and MySQL**: enable TLS in the connection dialog to require encryption and verify the server certificate and hostname. Leave the root CA path empty for system trust, or supply a PEM/DER root CA certificate for a private CA. TLS uses TCP even when Unix socket discovery is enabled. Existing connections default to TLS disabled.
- Saved connection passwords use the OS keychain (macOS Keychain / Linux Secret Service). Existing plaintext passwords migrate automatically after successful keychain storage; config files retain only credential references. Save failures are shown in the workspace with a retry action. Missing credentials at startup are logged without a persistent workspace banner.

## Read-only connections

Enable **Read-only** for PostgreSQL, MySQL, MariaDB or SQLite to guard against
accidental writes. Reconnect to apply a profile change to an open connection.
The navigator displays the live connection's mode. Grid edits, schema changes
and transfer destinations are blocked. Read-only SQL uses provider safeguards.
Use database accounts with restricted grants for access control over privileged
server functions, extensions and external resources. SQLite read-only profiles
require an existing database file.

## Organize connections

Set **Navigator group** to show related connections under a shared heading.
Connections with an empty group appear first. Set **Navigator color** to an RGB
hex value such as `#d29922` to add a color marker beside a connection name.

## TLS client identity

When TLS is enabled on PostgreSQL, MySQL or MariaDB, you can supply a PKCS#12
archive (.p12 or .pfx) containing the client certificate and its private key.
Enter the archive password if required. FastDB stores the archive path in the
profile and the password in the OS keychain. Clear both fields to remove the
identity. Keep the server CA and hostname settings configured for the server you
intend to verify.

## PostgreSQL application name

Set **PostgreSQL application name** to identify FastDB sessions in
`pg_stat_activity` and server logs that include the application name. The label
can contain up to 63 printable ASCII bytes. It applies to new connections,
including isolated SQL tab sessions. An empty field leaves the server default.

## PostgreSQL Session Monitor

Right-click a connected PostgreSQL profile and choose **Session Monitor…**. The
monitor opens a dedicated connection with the profile's credentials and transport.
It shows client sessions across the server, with their database, role, state,
active query, elapsed time and wait event. Select a session to follow its
blocking chain. The snapshot shows up to 256 sessions and prioritizes lock waiters.
A blocker can be outside the displayed list or be a prepared transaction. The
monitor labels chains that exceed its display limits.
PostgreSQL can restrict activity details for sessions owned by other roles.
The monitor displays up to 4,096 characters of the active query, subject to the
server's activity tracking limit.

Use **Refresh** to read current activity. **Cancel query…** requests cancellation
of the selected statement. **Terminate session…** requests disconnection and
rolls back uncommitted work if the session exits. Both actions require explicit
confirmation. FastDB checks the saved backend identity and, for cancellation,
the active statement start before signaling. PostgreSQL signals by PID, so a
statement can change between the check and signal delivery. The monitor reports
whether PostgreSQL accepted the signal and refreshes the list automatically.
Read-only profiles can inspect sessions. Signaling requires a writable profile
and PostgreSQL permission on the selected backend. Reopen the monitor if its
connection is lost or the originating profile reconnects.

## Connection timeout

Network profiles accept a timeout from 1 to 120 seconds. An empty field and
older profiles use 10 seconds. **Test** and **Connect** use this deadline for
the connection attempt, including SSH and database authentication. The initial
metadata load after connecting has a separate 15-second deadline.

## Connect through SSH

For PostgreSQL, MySQL, or MariaDB, keep the database address in the main
connection fields and enable **Connect through SSH**. Enter the jump host,
SSH username, and its trusted OpenSSH `SHA256:…` host key fingerprint. Get
that fingerprint from the administrator or another trusted source. Enter
either an SSH password or a private key path. With a private key path, the
secret field is the key's passphrase. **Test** uses the current form values
and checks the database through the tunnel.

SSH secrets use a separate OS keychain service. The saved connection file
contains the jump host settings and a credential reference. If TLS is enabled,
FastDB checks the database certificate against the database hostname.

## Where settings are stored

For an isolated development profile, set `FASTDB_CONFIG_DIR=/tmp/fastdb-smoke` before launching. This keeps saved connections, scripts and update preferences separate from your normal profile.

Saved connections are written to `connections.json` in the user config directory (`~/Library/Application Support/com.fastdb.FastDB/` on macOS, `~/.config/fastdb/` on Linux), so they survive rebuilds and launches from Finder. A `.fastdb_config.json` left in the working directory by older builds is migrated on first launch and removed after a successful save. Passwords are stored under the `com.fastdb.credentials` keychain service, keyed by connection ID; JSON contains a `keychain_password` reference flag, never a new plaintext password. Migration retains the source file if secure storage fails.

An unlocked macOS Keychain or Linux Secret Service is required to save passwords. If a saved secret is missing or inaccessible, its reference is preserved and connecting requires re-entering the password or unlocking the keychain and restarting. Clearing a password or deleting a connection removes its stored secret; failed deletions are retried on the next save or startup. Failed saves show a workspace banner with **Retry saving connections** and block Quit until a successful retry. Ad-hoc signed macOS updates may prompt again for keychain access; cross-update access still needs release smoke testing.

## Local development without Keychain prompts

Set `FASTDB_LOCAL_CREDENTIALS=1` when launching to bypass the OS keychain for
saved database passwords, SSH secrets and TLS client identity passwords. Use a
separate persistent development profile, for example:

```bash
FASTDB_LOCAL_CREDENTIALS=1 \
FASTDB_CONFIG_DIR="$HOME/.fastdb-dev" \
cargo run -p fastdb-app
```

For an already built binary, apply the same environment variables to
`./target/debug/fastdb` or `./dist/FastDB.app/Contents/MacOS/FastDB`. Environment
variables supplied to the build command alone do not configure later launches
from Finder.

This mode stores **plaintext secrets** in individual files under
`<profile>/local-credentials/`, separated by credential service and connection
ID. On macOS/Linux, newly created directories are owner-only (0700) and files
are owner-only (0600); writes replace each file atomically. Keep this profile
out of version control and shared/synced directories. Passwords survive rebuilds
and app restarts. `connections.json` keeps the existing reference format.

Only the exact value `1` enables this mode. Unset the variable to use Keychain
again. Switching modes does not copy or delete secrets in the other store;
re-enter passwords on first use in the selected store, or use separate profiles.
Legacy plaintext connection files migrate into whichever store is selected.
There is no in-app toggle or automatic Keychain-to-file migration.

## Add a connection

**Add new connection** opens two screens. First select a database type and click
**Next** (or press Enter). Then fill in the configuration and use **Test
Connection**, **Save**, or **Connect Database**. **Back** returns to database
selection; choosing the same type preserves the draft, while a different type
applies its preset. Editing a saved connection opens configuration directly.

Both steps share the same 840 × 600 dialog frame (bounded by the workspace),
with a fixed header and bottom actions. Database types appear as icon cards.
Configuration is split into **Main** (server/file and authentication), **SSH**,
**TLS** (including client identity) and **Advanced** (navigator appearance,
read-only, timeout and application name). SSH/TLS tabs are omitted when they do
not apply to the provider; a retained TLS client identity keeps its tab available
so it can be cleared after switching to SQLite. Switching tabs preserves all
draft values; Tab and Shift+Tab cycle only through the visible fields. Connection feedback stays
above the footer; **Copy details** copies the full message if it is truncated.

PostgreSQL, MySQL and SQLite use vector logos in the provider picker and navigator
for sharp display on Retina screens. Asset sources are recorded in
[the icon attribution](../../assets/icons/README.md).
