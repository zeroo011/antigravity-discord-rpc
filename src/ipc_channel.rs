use crate::config::{atomic_write, ipc_token_path, PrivacyLevel};
use crate::privacy::HookEvent;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_IPC_LINE_BYTES: u64 = 64 * 1024;
const CLIENT_IO_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    HookEvent { event: HookEvent },
    GetStatus,
    ReloadConfig,
    SetPrivacy { level: PrivacyLevel },
    Pause { duration_secs: Option<u64> },
    Resume,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireEnvelope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    #[serde(flatten)]
    request: IpcRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub pid: u32,
    pub version: String,
    pub uptime_secs: u64,
    pub discord_connected: bool,
    pub discord_endpoint: Option<String>,
    pub antigravity_running: bool,
    pub paused: bool,
    pub pause_remaining_secs: Option<u64>,
    pub privacy_level: PrivacyLevel,
    pub client_id: String,
    pub current_state: String,
    pub current_details: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok {
        #[serde(default)]
        message: Option<String>,
    },
    Status {
        data: DaemonStatus,
    },
    Error {
        message: String,
    },
}

pub struct IncomingRequest {
    pub request: IpcRequest,
    pub reply_tx: Option<Sender<IpcResponse>>,
}

/// Loads or creates a per-user secret token used to authenticate localhost TCP IPC (Windows).
fn load_or_create_ipc_token() -> Option<String> {
    let path = ipc_token_path();
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let trimmed = existing.trim();
        if trimmed.len() >= 16 {
            return Some(trimmed.to_string());
        }
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let addr = (&nanos as *const u128) as usize as u128;
    let mix1 = nanos
        .wrapping_mul(6364136223846793005)
        .wrapping_add(pid << 32)
        ^ addr.wrapping_mul(1442695040888963407);
    let mix2 = mix1.rotate_left(37).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let token = format!("{:032x}{:032x}", mix1, mix2);
    let _ = atomic_write(&path, &format!("{}\n", token), true);
    Some(token)
}

fn read_existing_ipc_token() -> Option<String> {
    let path = ipc_token_path();
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| s.len() >= 16)
}

/// Fast fire-and-forget send for hook events (never blocks Antigravity).
pub fn send_hook_event(event: HookEvent, tcp_port: u16) -> bool {
    let req = IpcRequest::HookEvent { event };
    send_raw(
        &req,
        tcp_port,
        Duration::from_millis(150),
        false,
        true,
        None,
    )
    .is_ok()
}

/// Request-response control command for CLI -> Daemon communication.
pub fn send_control(request: &IpcRequest, tcp_port: u16) -> Result<IpcResponse, String> {
    let resp_str = send_raw(request, tcp_port, Duration::from_secs(2), true, true, None)?;
    serde_json::from_str(&resp_str)
        .map_err(|e| format!("Invalid daemon response: {} (raw: {})", e, resp_str))
}

/// Request-response over TCP only (useful for isolated tests).
pub fn send_control_tcp(request: &IpcRequest, tcp_port: u16) -> Result<IpcResponse, String> {
    let resp_str = send_raw(request, tcp_port, Duration::from_secs(2), true, false, None)?;
    serde_json::from_str(&resp_str)
        .map_err(|e| format!("Invalid daemon response: {} (raw: {})", e, resp_str))
}

/// Fire-and-forget over TCP only (useful for isolated tests).
pub fn send_hook_event_tcp(event: HookEvent, tcp_port: u16) -> bool {
    let req = IpcRequest::HookEvent { event };
    send_raw(
        &req,
        tcp_port,
        Duration::from_millis(250),
        false,
        false,
        None,
    )
    .is_ok()
}

/// Send directly to an explicit Unix socket path (useful for isolated tests without env mutation).
#[cfg(unix)]
pub fn send_control_unix(
    request: &IpcRequest,
    sock_path: &std::path::Path,
) -> Result<IpcResponse, String> {
    let resp_str = send_raw(
        request,
        0,
        Duration::from_secs(2),
        true,
        true,
        Some(sock_path.to_path_buf()),
    )?;
    serde_json::from_str(&resp_str)
        .map_err(|e| format!("Invalid daemon response: {} (raw: {})", e, resp_str))
}

fn send_raw(
    request: &IpcRequest,
    tcp_port: u16,
    timeout: Duration,
    expect_reply: bool,
    try_unix: bool,
    explicit_unix: Option<PathBuf>,
) -> Result<String, String> {
    #[cfg(unix)]
    if try_unix {
        let sock_path = explicit_unix.unwrap_or_else(crate::config::unix_socket_path);
        // Verify socket exists and is owned by current UID (reject attacker-owned sockets)
        if let Ok(meta) = std::fs::symlink_metadata(&sock_path) {
            use std::os::unix::fs::MetadataExt;
            let uid_ok = crate::config::current_uid()
                .map(|uid| meta.uid() == uid)
                .unwrap_or(true);
            if uid_ok {
                let env_msg = WireEnvelope {
                    token: None,
                    request: request.clone(),
                };
                let mut line = serde_json::to_string(&env_msg).map_err(|e| e.to_string())?;
                line.push('\n');

                let mut stream = std::os::unix::net::UnixStream::connect(&sock_path)
                    .map_err(|e| format!("Daemon socket {:?} unreachable: {}", sock_path, e))?;
                let _ = stream.set_write_timeout(Some(timeout));
                let _ = stream.set_read_timeout(Some(timeout));
                // Once write succeeds, NEVER fall back (prevents double-executing mutating commands)
                stream
                    .write_all(line.as_bytes())
                    .map_err(|e| format!("Failed writing to daemon socket: {}", e))?;
                if !expect_reply {
                    return Ok(String::new());
                }
                let mut reader = BufReader::new(stream.take(MAX_IPC_LINE_BYTES));
                let mut resp = String::new();
                reader
                    .read_line(&mut resp)
                    .map_err(|e| format!("Failed reading daemon response: {}", e))?;
                if resp.trim().is_empty() {
                    return Err("Daemon closed socket without response".to_string());
                }
                return Ok(resp);
            }
        }
        return Err(format!("Daemon socket {:?} not found", sock_path));
    }

    #[cfg(not(unix))]
    let _ = (try_unix, explicit_unix);

    if tcp_port == 0 {
        return Err("Invalid TCP IPC port 0".to_string());
    }

    let env_msg = WireEnvelope {
        token: read_existing_ipc_token(),
        request: request.clone(),
    };
    let mut line = serde_json::to_string(&env_msg).map_err(|e| e.to_string())?;
    line.push('\n');

    let addr = format!("127.0.0.1:{}", tcp_port);
    let sock_addr: std::net::SocketAddr = addr
        .parse()
        .map_err(|e: std::net::AddrParseError| e.to_string())?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, timeout)
        .map_err(|e| format!("Daemon is not reachable on {}: {}", addr, e))?;
    let _ = stream.set_write_timeout(Some(timeout));
    let _ = stream.set_read_timeout(Some(timeout));
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("Failed writing to daemon: {}", e))?;

    if !expect_reply {
        return Ok(String::new());
    }

    let mut reader = BufReader::new(stream.take(MAX_IPC_LINE_BYTES));
    let mut resp = String::new();
    reader
        .read_line(&mut resp)
        .map_err(|e| format!("Failed reading daemon response: {}", e))?;
    if resp.trim().is_empty() {
        return Err("Daemon closed connection without response".to_string());
    }
    Ok(resp)
}

pub struct LocalIpcServer {
    stop: Arc<AtomicBool>,
    #[cfg(unix)]
    unix_path: Option<(PathBuf, Option<(u64, u64)>)>,
    bound_tcp_port: Option<u16>,
    handles: Vec<JoinHandle<()>>,
}

impl LocalIpcServer {
    /// Starts the production local IPC server:
    /// - Unix (Linux/macOS): private `0700`-dir `0600` Unix domain socket ONLY (no unauthenticated TCP port!).
    /// - Windows: token-authenticated localhost TCP listener.
    pub fn start(tcp_port: u16) -> Result<(Self, Receiver<IncomingRequest>), String> {
        #[cfg(unix)]
        {
            let sock = crate::config::unix_socket_path();
            let _ = tcp_port;
            Self::start_with_options(None, Some(sock), false)
        }
        #[cfg(not(unix))]
        {
            Self::start_with_options(Some(tcp_port), None, true)
        }
    }

    /// Starts an isolated TCP-only listener (supports port `0` for OS-assigned ephemeral port).
    pub fn start_tcp_only(tcp_port: u16) -> Result<(Self, Receiver<IncomingRequest>), String> {
        Self::start_with_options(Some(tcp_port), None, false)
    }

    /// Starts an isolated Unix-socket-only listener at an explicit path (no global env mutation).
    #[cfg(unix)]
    pub fn start_unix_at(sock_path: PathBuf) -> Result<(Self, Receiver<IncomingRequest>), String> {
        Self::start_with_options(None, Some(sock_path), false)
    }

    pub fn tcp_port(&self) -> Option<u16> {
        self.bound_tcp_port
    }

    fn start_with_options(
        tcp_port: Option<u16>,
        unix_path: Option<PathBuf>,
        require_tcp_token: bool,
    ) -> Result<(Self, Receiver<IncomingRequest>), String> {
        let (tx, rx) = mpsc::channel::<IncomingRequest>();
        let stop = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();

        #[cfg(unix)]
        let mut bound_unix_path = None;

        #[cfg(unix)]
        if let Some(sock_path) = unix_path {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            if let Some(parent) = sock_path.parent() {
                crate::config::ensure_private_dir(parent)?;
            }
            if std::fs::symlink_metadata(&sock_path).is_ok() {
                let _ = std::fs::remove_file(&sock_path);
            }
            let listener = std::os::unix::net::UnixListener::bind(&sock_path)
                .map_err(|e| format!("Could not bind Unix socket {:?}: {}", sock_path, e))?;
            let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
            let _ = listener.set_nonblocking(true);
            let dev_ino = std::fs::symlink_metadata(&sock_path)
                .ok()
                .map(|m| (m.dev(), m.ino()));
            bound_unix_path = Some((sock_path, dev_ino));

            let tx_unix = tx.clone();
            let stop_unix = Arc::clone(&stop);
            if let Ok(h) = thread::Builder::new()
                .name("ipc-unix".to_string())
                .spawn(move || {
                    while !stop_unix.load(Ordering::SeqCst) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.set_read_timeout(Some(CLIENT_IO_TIMEOUT));
                                let _ = stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT));
                                if !handle_stream(stream, &tx_unix, None) {
                                    break;
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(10));
                            }
                            Err(_) => {
                                if stop_unix.load(Ordering::SeqCst) {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(25));
                            }
                        }
                    }
                })
            {
                handles.push(h);
            }
        }

        #[cfg(not(unix))]
        let _ = unix_path;

        let mut bound_tcp_port = None;
        if let Some(port) = tcp_port {
            let tcp_addr = format!("127.0.0.1:{}", port);
            let listener = TcpListener::bind(&tcp_addr)
                .map_err(|e| format!("Could not bind TCP {}: {}", tcp_addr, e))?;
            let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
            bound_tcp_port = Some(actual_port);
            let _ = listener.set_nonblocking(true);

            let expected_token = if require_tcp_token {
                load_or_create_ipc_token()
            } else {
                None
            };

            let tx_tcp = tx;
            let stop_tcp = Arc::clone(&stop);
            if let Ok(h) = thread::Builder::new()
                .name("ipc-tcp".to_string())
                .spawn(move || {
                    while !stop_tcp.load(Ordering::SeqCst) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.set_read_timeout(Some(CLIENT_IO_TIMEOUT));
                                let _ = stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT));
                                if !handle_stream(stream, &tx_tcp, expected_token.as_deref()) {
                                    break;
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(10));
                            }
                            Err(_) => {
                                if stop_tcp.load(Ordering::SeqCst) {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(25));
                            }
                        }
                    }
                })
            {
                handles.push(h);
            }
        }

        Ok((
            Self {
                stop,
                #[cfg(unix)]
                unix_path: bound_unix_path,
                bound_tcp_port,
                handles,
            },
            rx,
        ))
    }
}

impl Drop for LocalIpcServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }

        #[cfg(unix)]
        if let Some((path, expected_dev_ino)) = &self.unix_path {
            use std::os::unix::fs::MetadataExt;
            let should_remove = match (expected_dev_ino, std::fs::symlink_metadata(path)) {
                (Some((dev, ino)), Ok(meta)) => meta.dev() == *dev && meta.ino() == *ino,
                (None, Ok(_)) => true,
                (_, Err(_)) => false,
            };
            if should_remove {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Reads a single newline-delimited JSON request with a hard total wall-clock deadline (defeats slowloris)
/// and bounded size (`MAX_IPC_LINE_BYTES`). Returns `false` if the receiver channel is closed.
fn read_line_with_deadline<R: Read>(stream: &mut R, deadline: Instant) -> Result<String, ()> {
    let mut buf = Vec::with_capacity(256);
    let mut chunk = [0u8; 512];
    while (buf.len() as u64) < MAX_IPC_LINE_BYTES {
        if Instant::now() >= deadline {
            return Err(());
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = (MAX_IPC_LINE_BYTES as usize).saturating_sub(buf.len());
                let take = n.min(remaining);
                if let Some(pos) = chunk[..take].iter().position(|&b| b == b'\n') {
                    buf.extend_from_slice(&chunk[..pos]);
                    break;
                }
                buf.extend_from_slice(&chunk[..take]);
            }
            Err(_) => return Err(()),
        }
    }
    String::from_utf8(buf).map_err(|_| ())
}

fn handle_stream<S>(
    mut stream: S,
    tx: &Sender<IncomingRequest>,
    expected_token: Option<&str>,
) -> bool
where
    S: Read + Write,
{
    let deadline = Instant::now() + CLIENT_IO_TIMEOUT;
    let Ok(line) = read_line_with_deadline(&mut stream, deadline) else {
        return true;
    };
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }

    let envelope: WireEnvelope = match serde_json::from_str(trimmed) {
        Ok(env) => env,
        Err(e) => {
            let err = IpcResponse::Error {
                message: format!("Malformed IPC request: {}", e),
            };
            if let Ok(mut raw) = serde_json::to_string(&err) {
                raw.push('\n');
                let _ = stream.write_all(raw.as_bytes());
            }
            return true;
        }
    };

    if let Some(expected) = expected_token {
        if envelope.token.as_deref() != Some(expected) {
            let err = IpcResponse::Error {
                message: "Unauthorized IPC request".to_string(),
            };
            if let Ok(mut raw) = serde_json::to_string(&err) {
                raw.push('\n');
                let _ = stream.write_all(raw.as_bytes());
            }
            return true;
        }
    }

    let request = envelope.request;
    let needs_reply = !matches!(request, IpcRequest::HookEvent { .. });
    if needs_reply {
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx
            .send(IncomingRequest {
                request,
                reply_tx: Some(reply_tx),
            })
            .is_err()
        {
            return false;
        }
        if let Ok(resp) = reply_rx.recv_timeout(Duration::from_secs(2)) {
            if let Ok(mut raw) = serde_json::to_string(&resp) {
                raw.push('\n');
                let _ = stream.write_all(raw.as_bytes());
                let _ = stream.flush();
            }
        }
    } else if tx
        .send(IncomingRequest {
            request,
            reply_tx: None,
        })
        .is_err()
    {
        return false;
    }
    true
}
