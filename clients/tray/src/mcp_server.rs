//! "Other AIs": the copy-paste setup text for MCP clients, and the optional
//! HTTP server for other apps (`freefall mcp --http 127.0.0.1:8766`), a child
//! of the tray that stops with it.
//!
//! The server's bearer token is 64 hex characters from the OS random source.
//! It reaches the child through its environment only: never an argument, a
//! file, a log or a QML property (the keyring holds it between runs).

use std::fmt;
use std::net::{TcpListener, TcpStream};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

/// The HTTP server's port.
pub const PORT: u16 = 8766;
/// Keyring account of the token.
pub const TOKEN_ACCOUNT: &str = "FREEFALL_MCP_TOKEN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpError {
    PortInUse(u16),
    /// Plain words about why the server did not start.
    Failed(String),
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PortInUse(port) => write!(f, "Port {port} is in use by another program."),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for McpError {}

/// The AIs Settings has a copy button for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpClient {
    ClaudeCode,
    Codex,
    Cursor,
}

/// 64 hex characters (256 bits) from the OS random source. An `Err` is the
/// source failing: there is no safe fallback, so there is no token.
pub fn try_new_token() -> Result<String, McpError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|_| McpError::Failed("Could not make a token: the system's random source failed.".into()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// As `try_new_token`, for callers that cannot continue without one (tests).
pub fn new_token() -> String {
    try_new_token().expect("the OS random source")
}

/// The installed command line that `mcp` follows: `/usr/bin/freefall`. On
/// Windows it is the bundled Python itself, not `bin\freefall.cmd`: many MCP
/// clients cannot start a batch file.
pub fn installed_freefall() -> Vec<String> {
    if cfg!(windows) {
        let python = crate::brain::bundled_python().display().to_string();
        [python.as_str(), "-I", "-B", "-m", "freefall.cli"]
            .map(str::to_owned)
            .to_vec()
    } else {
        vec!["/usr/bin/freefall".into()]
    }
}

/// The manual's block for `client` ("Use it from other agents (MCP)"), with
/// the installed command line in place of the bare `freefall`.
pub fn snippet(client: McpClient, freefall: &[String]) -> String {
    let (program, leading) = freefall.split_first().map_or(("freefall", &[][..]), |(p, l)| (p, l));
    let command = serde_json::to_string(program).unwrap_or_default();
    let args: Vec<&str> = leading.iter().map(String::as_str).chain(["mcp"]).collect();
    let list = args
        .iter()
        .map(|a| serde_json::to_string(a).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(", ");
    match client {
        McpClient::ClaudeCode => {
            let program = if program.contains(char::is_whitespace) || program.contains('"') {
                format!("\"{}\"", program.replace('"', "\\\""))
            } else {
                program.to_owned()
            };
            format!("claude mcp add freefall -- {program} {}", args.join(" "))
        }
        McpClient::Codex => format!("[mcp_servers.freefall]\ncommand = {command}\nargs = [{list}]"),
        McpClient::Cursor => {
            format!("{{ \"mcpServers\": {{ \"freefall\": {{ \"command\": {command}, \"args\": [{list}] }} }} }}")
        }
    }
}

/// The running `freefall mcp --http` child. Dropping it stops it.
pub struct McpServer {
    child: Child,
    /// Held open: the server quits when it closes (we stop, or crash), so a
    /// dead tray never leaves it holding the port.
    stdin: Option<ChildStdin>,
    port: u16,
}

impl McpServer {
    /// Starts the server on port 8766 and waits (up to 15 s) until it
    /// listens: off the GUI thread.
    pub fn start(freefall: &[String], token: &str) -> Result<McpServer, McpError> {
        Self::start_on(freefall, token, PORT)
    }

    /// As `start`, on another port (tests).
    pub fn start_on(freefall: &[String], token: &str, port: u16) -> Result<McpServer, McpError> {
        // Loopback only: the address is fixed here, not taken from a setting.
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(free) => drop(free),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => return Err(McpError::PortInUse(port)),
            Err(e) => return Err(McpError::Failed(format!("Could not use port {port}: {e}"))),
        }
        let (program, leading) = freefall
            .split_first()
            .ok_or_else(|| McpError::Failed("Could not find the freefall command. Reinstall Falling Fast.".into()))?;
        let mut cmd = Command::new(program);
        // The user's shell must not steer the server the app starts.
        for name in crate::settings::MANAGED_ENV {
            cmd.env_remove(name);
        }
        cmd.args(leading)
            .args(["mcp", "--http", &format!("127.0.0.1:{port}")])
            .env("FREEFALL_MCP_TOKEN", token)
            .env("FREEFALL_EXIT_WITH_APP", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
        let mut child = crate::tied::spawn_tied_to_parent(&mut cmd).map_err(|e| {
            McpError::Failed(if e.kind() == std::io::ErrorKind::NotFound {
                "Falling Fast could not find its command line tool. Reinstall Falling Fast.".into()
            } else {
                format!("The HTTP server could not start: {e}")
            })
        })?;
        let stdin = child.stdin.take();
        let mut server = McpServer { child, stdin, port };
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            if !matches!(server.child.try_wait(), Ok(None)) {
                // It quit at once: most likely another program took the port in between.
                return Err(if TcpListener::bind(("127.0.0.1", port)).is_err() {
                    McpError::PortInUse(port)
                } else {
                    McpError::Failed("The HTTP server stopped as it started.".into())
                });
            }
            if TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200)).is_ok() {
                return Ok(server);
            }
            if Instant::now() >= end {
                return Err(McpError::Failed("The HTTP server did not answer in time.".into()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    /// False once the child has quit by itself.
    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn stop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};

    #[test]
    fn token_is_64_hex_and_differs_each_time() {
        let (a, b) = (new_token(), new_token());
        for t in [&a, &b] {
            assert_eq!(t.len(), 64);
            assert!(t.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')), "{t}");
        }
        assert_ne!(a, b);
    }

    /// The manual's code block that follows `heading`, minus its fences.
    fn manual_block(after: &str) -> String {
        let manual =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/freefall-manual.md"))
                .unwrap();
        let rest = &manual[manual.find("## Use it from other agents (MCP)").unwrap()..];
        let rest = &rest[rest.find(after).unwrap()..];
        let start = rest.find("```").unwrap();
        let rest = &rest[start..];
        let body = &rest[rest.find('\n').unwrap() + 1..];
        body[..body.find("```").unwrap()].trim_end().to_owned()
    }

    #[test]
    fn snippets_match_the_manual_with_the_installed_path() {
        let path = &line(&["/usr/bin/freefall"]);
        assert_eq!(
            snippet(McpClient::ClaudeCode, path),
            manual_block("Claude Code:").replace("-- freefall mcp", "-- /usr/bin/freefall mcp")
        );
        assert_eq!(
            snippet(McpClient::Codex, path),
            manual_block("Codex (").replace("command = \"freefall\"", "command = \"/usr/bin/freefall\"")
        );
        assert_eq!(
            snippet(McpClient::Cursor, path),
            manual_block("Cursor (").replace("\"command\": \"freefall\"", "\"command\": \"/usr/bin/freefall\"")
        );
    }

    #[test]
    fn a_windows_path_is_quoted_and_escaped_for_each_client() {
        let python = r"C:\Program Files\Freefall\brain\python\python.exe";
        let command = &line(&[python, "-I", "-B", "-m", "freefall.cli"]);
        assert_eq!(
            snippet(McpClient::ClaudeCode, command),
            format!(r#"claude mcp add freefall -- "{python}" -I -B -m freefall.cli mcp"#)
        );
        let codex: toml::Value = toml::from_str(&snippet(McpClient::Codex, command)).unwrap();
        let cursor: serde_json::Value = serde_json::from_str(&snippet(McpClient::Cursor, command)).unwrap();
        let args = ["-I", "-B", "-m", "freefall.cli", "mcp"];
        let codex = &codex["mcp_servers"]["freefall"];
        assert_eq!(codex["command"].as_str(), Some(python));
        assert_eq!(codex["args"], toml::Value::from(args.to_vec()));
        let cursor = &cursor["mcpServers"]["freefall"];
        assert_eq!(cursor["command"], python);
        assert_eq!(cursor["args"], serde_json::json!(args));
    }

    fn line(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    /// A stand-in for `freefall mcp --http HOST:PORT`: serves on that address,
    /// answers 200 to the right bearer token and 401 to anything else, and
    /// records its argument list and the address it bound.
    const FAKE_FREEFALL: &str = r#"#!/usr/bin/env python3
import os, socket, sys
args = sys.argv[1:]
assert args[:2] == ["mcp", "--http"], args
host, port = args[2].rsplit(":", 1)
token = os.environ["FREEFALL_MCP_TOKEN"]
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind((host, int(port)))
s.listen()
import threading
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "seen.txt"), "w") as f:
    f.write(repr((args, s.getsockname(), os.environ.get("FREEFALL_EXIT_WITH_APP"), os.environ.get("FREEFALL_DEXTER_URL"))))
while True:
    c, _ = s.accept()
    data = c.recv(4096).decode("latin-1")
    ok = ("authorization: bearer " + token) in data.lower()
    c.sendall(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n" if ok else b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n")
    c.close()
"#;

    fn fake(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("freefall-mcp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("freefall");
        std::fs::write(&script, FAKE_FREEFALL).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        (dir, script)
    }

    #[cfg(unix)]
    fn command(script: &Path) -> Vec<String> {
        vec![script.display().to_string()]
    }

    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    fn status(port: u16, header: Option<&str>) -> String {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let auth = header.map(|h| format!("Authorization: {h}\r\n")).unwrap_or_default();
        c.write_all(format!("POST /mcp HTTP/1.1\r\nHost: x\r\n{auth}\r\n").as_bytes())
            .unwrap();
        let mut reply = String::new();
        c.read_to_string(&mut reply).unwrap();
        reply.lines().next().unwrap().to_owned()
    }

    #[test]
    #[cfg(unix)]
    fn http_server_binds_loopback_only_and_needs_the_token() {
        let (dir, script) = fake("http");
        let (port, token) = (free_port(), new_token());
        let mut server = McpServer::start_on(&command(&script), &token, port).expect("starts");

        assert_eq!(status(port, None), "HTTP/1.1 401 Unauthorized");
        assert_eq!(status(port, Some("Bearer wrong")), "HTTP/1.1 401 Unauthorized");
        assert_eq!(status(port, Some(&format!("Bearer {token}"))), "HTTP/1.1 200 OK");

        let seen = std::fs::read_to_string(dir.join("seen.txt")).unwrap();
        assert!(
            seen.contains(&format!("127.0.0.1:{port}")) && seen.contains("('127.0.0.1', "),
            "{seen}"
        );
        // The token is in the environment only, never an argument.
        assert!(!seen.contains(&token));
        assert!(seen.contains("'1'"), "it is told to leave with the app: {seen}");
        assert_eq!(server.url(), format!("http://127.0.0.1:{port}/mcp"));
        server.stop();
        assert!(!server.running());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(unix)]
    fn busy_port_turns_the_switch_off_with_copy() {
        let (dir, script) = fake("busy");
        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let Err(error) = McpServer::start_on(&command(&script), &new_token(), port) else {
            panic!("a busy port must not start a server");
        };
        assert_eq!(error, McpError::PortInUse(port));
        assert_eq!(
            McpError::PortInUse(PORT).to_string(),
            "Port 8766 is in use by another program."
        );
        assert!(!dir.join("seen.txt").exists(), "nothing was started");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(unix)]
    fn stops_with_the_app() {
        let (dir, script) = fake("drop");
        let port = free_port();
        let server = McpServer::start_on(&command(&script), &new_token(), port).expect("starts");
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
        drop(server); // what quitting does
        let end = Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(("127.0.0.1", port)).is_ok() {
            assert!(
                Instant::now() < end,
                "the child still listens after the app let go of it"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(unix)]
    fn the_server_leaves_when_the_tray_goes_without_stopping_it() {
        let (dir, script) = fake("crash");
        let port = free_port();
        let mut server = McpServer::start_on(&command(&script), &new_token(), port).expect("starts");
        // A crash closes every handle the tray held: the child sees its stdin end.
        drop(server.stdin.take());
        let end = Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(("127.0.0.1", port)).is_ok() {
            assert!(Instant::now() < end, "the child kept the port after its stdin closed");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!server.running(), "and it exited");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_command_says_so() {
        let Err(error) = McpServer::start_on(&line(&["/nonexistent/freefall"]), &new_token(), free_port()) else {
            panic!("no command, no server");
        };
        assert!(error.to_string().contains("Reinstall Falling Fast"), "{error}");
    }
}
