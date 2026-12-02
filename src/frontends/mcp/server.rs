use std::fs::{DirBuilder, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use serde::Deserialize;
use thiserror::Error;

use super::protocol::Protocol;
use super::tools::CallContext;
use crate::backends::logger;

const DIR_MODE: u32 = 0o700;
const MAX_CONNECTIONS: usize = 64;
const MAX_LINE_BYTES: u64 = 4 * 1024 * 1024;
const SOCKET_DIR: &str = "aot/mcp";
const SOCKET_FILE: &str = "mcp.sock";
const SOCKET_MODE: u32 = 0o600;

#[derive(Debug, Error)]
pub enum ServerError {
    #[error("failed to set up MCP socket {path}: {source}")]
    Socket { path: PathBuf, source: io::Error },
    #[error(
        "refusing MCP socket directory {0}: it must be a directory owned by this user with mode 0700"
    )]
    UnsafeDir(PathBuf),
}

#[derive(Deserialize)]
struct Handshake {
    pane: Option<String>,
}

/// Reads newline-terminated lines, failing on any line longer than `max` bytes.
struct CappedLines<R> {
    reader: R,
    max: u64,
}

/// Holds one of the server's limited connection slots until dropped.
struct ConnectionSlot(Arc<AtomicUsize>);

/// Running MCP socket server owned by this AOT instance; removes its socket when dropped.
pub struct McpServer {
    path: PathBuf,
}

impl<R: BufRead> Iterator for CappedLines<R> {
    type Item = io::Result<String>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut line = Vec::new();
        match (&mut self.reader)
            .take(self.max.saturating_add(1))
            .read_until(b'\n', &mut line)
        {
            Ok(0) => None,
            Ok(_) => Some(finish_line(line, self.max)),
            Err(error) => Some(Err(error)),
        }
    }
}

impl ConnectionSlot {
    /// Takes a slot unless `max` connections are already open.
    fn acquire(active: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        let slot = Self(Arc::clone(active));
        (active.fetch_add(1, Ordering::SeqCst) < max).then_some(slot)
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl McpServer {
    /// Serves MCP on `path` in the background, unless a live server already owns it
    /// (then returns `None` and leaves that socket untouched).
    pub fn start(
        path: &Path,
        protocol: Arc<dyn Protocol + Send + Sync>,
    ) -> Result<Option<Self>, ServerError> {
        let socket_error = |source| ServerError::Socket {
            path: path.to_path_buf(),
            source,
        };

        if let Some(dir) = path.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(DIR_MODE)
                .create(dir)
                .map_err(socket_error)?;
            check_dir(dir, geteuid())?;
        }

        if UnixStream::connect(path).is_ok() {
            return Ok(None);
        }

        match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(socket_error(error));
            }

            _ => {}
        }

        let listener = UnixListener::bind(path).map_err(socket_error)?;
        let server = Self {
            path: path.to_path_buf(),
        };
        std::fs::set_permissions(path, Permissions::from_mode(SOCKET_MODE))
            .map_err(socket_error)?;

        thread::spawn(move || {
            logger::set_thread_role("mcp");
            serve(listener, protocol)
        });
        Ok(Some(server))
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

unsafe extern "C" {
    /// Effective user id of this process.
    safe fn geteuid() -> u32;
}

/// Location of the AOT MCP socket, shared by the server and the `aot mcp` shim;
/// `None` when the user has neither a runtime nor a data directory.
pub fn socket_path() -> Option<PathBuf> {
    socket_path_in(dirs::runtime_dir(), dirs::data_dir())
}

fn socket_path_in(runtime_dir: Option<PathBuf>, data_dir: Option<PathBuf>) -> Option<PathBuf> {
    runtime_dir
        .or(data_dir)
        .map(|dir| dir.join(SOCKET_DIR).join(SOCKET_FILE))
}

/// Ensures only `uid` can reach sockets inside `dir`.
fn check_dir(dir: &Path, uid: u32) -> Result<(), ServerError> {
    let metadata = std::fs::symlink_metadata(dir).map_err(|source| ServerError::Socket {
        path: dir.to_path_buf(),
        source,
    })?;
    let is_safe = metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o777 == DIR_MODE;
    is_safe
        .then_some(())
        .ok_or_else(|| ServerError::UnsafeDir(dir.to_path_buf()))
}

fn finish_line(mut line: Vec<u8>, max: u64) -> io::Result<String> {
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    } else if line.len() as u64 > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("line exceeds {max} bytes"),
        ));
    }

    String::from_utf8(line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn serve(listener: UnixListener, protocol: Arc<dyn Protocol + Send + Sync>) {
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let Some(slot) = ConnectionSlot::acquire(&active, MAX_CONNECTIONS) else {
                    logger::error!(
                        "mcp: connection refused, {MAX_CONNECTIONS} connections already open"
                    );
                    continue;
                };
                let protocol = Arc::clone(&protocol);
                thread::spawn(move || {
                    let _slot = slot;
                    logger::set_thread_role("mcp");
                    if let Err(error) = handle_connection(stream, protocol.as_ref()) {
                        logger::error!("mcp: connection rejected: {error}");
                    }
                });
            }

            Err(error) => logger::error!("mcp: accept failed: {error}"),
        }
    }
}

fn handle_connection(stream: UnixStream, protocol: &dyn Protocol) -> io::Result<()> {
    let mut writer = stream.try_clone()?;
    let mut lines = CappedLines {
        reader: BufReader::new(stream),
        max: MAX_LINE_BYTES,
    };
    let Some(first) = lines.next() else {
        return Ok(());
    };
    let handshake: Handshake = serde_json::from_str(&first?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let context = CallContext {
        pane: handshake.pane,
    };
    logger::info!("mcp: connection opened for pane {:?}", context.pane);

    let result = relay(lines, &mut writer, protocol, &context);
    match &result {
        Ok(()) => logger::info!("mcp: connection closed for pane {:?}", context.pane),
        Err(error) => logger::error!(
            "mcp: connection for pane {:?} failed: {error}",
            context.pane
        ),
    }
    Ok(())
}

fn relay(
    lines: impl Iterator<Item = io::Result<String>>,
    writer: &mut impl Write,
    protocol: &dyn Protocol,
    context: &CallContext,
) -> io::Result<()> {
    for line in lines {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }

        if let Some(reply) = protocol.handle(&line, context) {
            writer.write_all(reply.as_bytes())?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Shutdown;

    struct EchoProtocol;

    impl Protocol for EchoProtocol {
        fn handle(&self, line: &str, context: &CallContext) -> Option<String> {
            (line != "quiet").then(|| format!("{:?}:{line}", context.pane))
        }
    }

    fn temp_socket(name: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir()
            .join(format!("aot-mcp-test-{}-{unique}", std::process::id()))
            .join(format!("{name}.sock"))
    }

    fn exchange(stream: &mut UnixStream, input: &str) -> String {
        stream.write_all(input.as_bytes()).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut output = String::new();
        stream.read_to_string(&mut output).unwrap();
        output
    }

    fn private_dir(path: &Path) {
        DirBuilder::new()
            .recursive(true)
            .mode(DIR_MODE)
            .create(path)
            .unwrap();
    }

    fn capped(input: &str, max: u64) -> Vec<io::Result<String>> {
        CappedLines {
            reader: input.as_bytes(),
            max,
        }
        .collect()
    }

    #[test]
    fn test_socket_path_prefers_runtime_dir() {
        let path = socket_path_in(
            Some("/run/user/1".into()),
            Some("/home/u/.local/share".into()),
        );
        assert_eq!(path, Some(PathBuf::from("/run/user/1/aot/mcp/mcp.sock")));
    }

    #[test]
    fn test_socket_path_falls_back_to_data_dir() {
        let path = socket_path_in(None, Some("/Users/u/Library/Application Support".into()));
        assert_eq!(
            path,
            Some(PathBuf::from(
                "/Users/u/Library/Application Support/aot/mcp/mcp.sock"
            ))
        );
    }

    #[test]
    fn test_socket_path_without_user_dirs() {
        assert_eq!(socket_path_in(None, None), None);
    }

    #[test]
    fn test_socket_path_uses_environment_dirs() {
        assert!(socket_path().unwrap().ends_with("aot/mcp/mcp.sock"));
    }

    #[test]
    fn test_check_dir_accepts_private_dir_of_user() {
        let dir = temp_socket("private");
        private_dir(&dir);
        assert!(check_dir(&dir, geteuid()).is_ok());
    }

    #[test]
    fn test_check_dir_rejects_other_owner() {
        let dir = temp_socket("foreign");
        private_dir(&dir);
        let error = check_dir(&dir, geteuid() + 1).unwrap_err();
        assert!(matches!(error, ServerError::UnsafeDir(path) if path == dir));
    }

    #[test]
    fn test_check_dir_rejects_open_mode() {
        let dir = temp_socket("open");
        private_dir(&dir);
        std::fs::set_permissions(&dir, Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            check_dir(&dir, geteuid()),
            Err(ServerError::UnsafeDir(_))
        ));
    }

    #[test]
    fn test_check_dir_rejects_symlink_and_file() {
        let target = temp_socket("target");
        private_dir(&target);
        let link = temp_socket("link");
        private_dir(link.parent().unwrap());
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(matches!(
            check_dir(&link, geteuid()),
            Err(ServerError::UnsafeDir(_))
        ));

        let file = target.join("file");
        std::fs::write(&file, "").unwrap();
        assert!(matches!(
            check_dir(&file, geteuid()),
            Err(ServerError::UnsafeDir(_))
        ));
    }

    #[test]
    fn test_check_dir_reports_missing_dir() {
        let dir = temp_socket("missing");
        assert!(matches!(
            check_dir(&dir, geteuid()),
            Err(ServerError::Socket { .. })
        ));
    }

    #[test]
    fn test_capped_lines_splits_lines_within_limit() {
        let lines: Vec<String> = capped("abc\r\nabcd\n\nlast", 4)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert_eq!(lines, ["abc", "abcd", "", "last"]);
    }

    #[test]
    fn test_capped_lines_rejects_long_line() {
        let mut lines = capped("ok\nabcde\n", 4).into_iter();
        assert_eq!(lines.next().unwrap().unwrap(), "ok");
        let error = lines.next().unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "line exceeds 4 bytes");
    }

    #[test]
    fn test_capped_lines_rejects_invalid_utf8() {
        let lines: Vec<_> = CappedLines {
            reader: &b"\xff\n"[..],
            max: 4,
        }
        .collect();
        assert_eq!(lines.len(), 1);
        assert!(lines.into_iter().all(|line| line.is_err()));
    }

    #[test]
    fn test_connection_slots_are_limited_and_released() {
        let active = Arc::new(AtomicUsize::new(0));
        let first = ConnectionSlot::acquire(&active, 2).unwrap();
        let second = ConnectionSlot::acquire(&active, 2).unwrap();
        assert!(ConnectionSlot::acquire(&active, 2).is_none());

        drop(first);
        assert!(ConnectionSlot::acquire(&active, 2).is_some());
        drop(second);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn test_handle_connection_replies_with_handshake_context() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let handle = thread::spawn(move || handle_connection(server, &EchoProtocol));

        let output = exchange(&mut client, "{\"pane\":\"%7\"}\nhello\n\nquiet\nbye\n");

        handle.join().unwrap().unwrap();
        assert_eq!(output, "Some(\"%7\"):hello\nSome(\"%7\"):bye\n");
    }

    #[test]
    fn test_handle_connection_accepts_missing_pane() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let handle = thread::spawn(move || handle_connection(server, &EchoProtocol));

        let output = exchange(&mut client, "{\"pane\":null}\nhi\n");

        handle.join().unwrap().unwrap();
        assert_eq!(output, "None:hi\n");
    }

    #[test]
    fn test_handle_connection_rejects_bad_handshake() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let handle = thread::spawn(move || handle_connection(server, &EchoProtocol));

        let output = exchange(&mut client, "hello\n");

        let error = handle.join().unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(output, "");
    }

    #[test]
    fn test_handle_connection_without_handshake() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let handle = thread::spawn(move || handle_connection(server, &EchoProtocol));

        assert_eq!(exchange(&mut client, ""), "");
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn test_start_binds_serves_and_removes_socket_on_drop() {
        let path = temp_socket("owner");
        let server = McpServer::start(&path, Arc::new(EchoProtocol))
            .unwrap()
            .expect("first instance owns the socket");

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, SOCKET_MODE);
        let mut client = UnixStream::connect(&path).unwrap();
        assert_eq!(
            exchange(&mut client, "{\"pane\":\"%1\"}\nping\n"),
            "Some(\"%1\"):ping\n"
        );

        drop(server);
        assert!(!path.exists());
    }

    #[test]
    fn test_start_skips_when_socket_is_live() {
        let path = temp_socket("live");
        let owner = McpServer::start(&path, Arc::new(EchoProtocol))
            .unwrap()
            .unwrap();

        let second = McpServer::start(&path, Arc::new(EchoProtocol)).unwrap();

        assert!(second.is_none());
        assert!(path.exists());
        drop(owner);
    }

    #[test]
    fn test_start_replaces_stale_socket() {
        let path = temp_socket("stale");
        private_dir(path.parent().unwrap());
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());

        let server = McpServer::start(&path, Arc::new(EchoProtocol))
            .unwrap()
            .expect("stale socket is replaced");

        let mut client = UnixStream::connect(&path).unwrap();
        assert_eq!(exchange(&mut client, "{\"pane\":null}\nx\n"), "None:x\n");
        drop(server);
    }

    #[test]
    fn test_start_refuses_unsafe_dir() {
        let path = temp_socket("unsafe");
        let dir = path.parent().unwrap();
        private_dir(dir);
        std::fs::set_permissions(dir, Permissions::from_mode(0o755)).unwrap();

        let error = McpServer::start(&path, Arc::new(EchoProtocol)).err();

        assert!(matches!(error, Some(ServerError::UnsafeDir(_))));
        assert!(!path.exists());
    }

    #[test]
    fn test_start_creates_private_socket_dir_inside_open_parent() {
        let parent = temp_socket("open-parent");
        private_dir(&parent);
        std::fs::set_permissions(&parent, Permissions::from_mode(0o755)).unwrap();
        let path = parent.join("mcp").join(SOCKET_FILE);

        let server = McpServer::start(&path, Arc::new(EchoProtocol))
            .unwrap()
            .unwrap();

        let socket_dir = path.parent().unwrap();
        let mode = std::fs::metadata(socket_dir).unwrap().mode() & 0o777;
        assert_eq!(mode, DIR_MODE);
        assert!(UnixStream::connect(&path).is_ok());
        drop(server);
    }

    #[test]
    fn test_start_fails_when_directory_cannot_be_created() {
        let blocker = temp_socket("blocker");
        std::fs::create_dir_all(blocker.parent().unwrap()).unwrap();
        std::fs::write(&blocker, "").unwrap();
        let path = blocker.join("mcp.sock");

        let error = McpServer::start(&path, Arc::new(EchoProtocol)).err();

        assert!(matches!(error, Some(ServerError::Socket { .. })));
    }
}
