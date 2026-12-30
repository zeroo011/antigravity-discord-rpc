use crate::config::PrivacyLevel;
use crate::privacy::HookEvent;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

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

/// Fast fire-and-forget send for hook events (never blocks Antigravity).
pub fn send_hook_event(event: HookEvent, tcp_port: u16) -> bool {
    let req = IpcRequest::HookEvent { event };
    send_raw(&req, tcp_port, Duration::from_millis(150), false, true).is_ok()
}

/// Request-response control command for CLI -> Daemon communication.
pub fn send_control(request: &IpcRequest, tcp_port: u16) -> Result<IpcResponse, String> {
    let resp_str = send_raw(request, tcp_port, Duration::from_secs(2), true, true)?;
    serde_json::from_str(&resp_str)
        .map_err(|e| format!("Invalid daemon response: {} (raw: {})", e, resp_str))
}

/// Request-response over TCP only (useful for isolated tests).
pub fn send_control_tcp(request: &IpcRequest, tcp_port: u16) -> Result<IpcResponse, String> {
    let resp_str = send_raw(request, tcp_port, Duration::from_secs(2), true, false)?;
    serde_json::from_str(&resp_str)
        .map_err(|e| format!("Invalid daemon response: {} (raw: {})", e, resp_str))
}

/// Fire-and-forget over TCP only (useful for isolated tests).
pub fn send_hook_event_tcp(event: HookEvent, tcp_port: u16) -> bool {
    let req = IpcRequest::HookEvent { event };
    send_raw(&req, tcp_port, Duration::from_millis(250), false, false).is_ok()
}

fn send_raw(
    request: &IpcRequest,
    tcp_port: u16,
    timeout: Duration,
    expect_reply: bool,
    try_unix: bool,
) -> Result<String, String> {
    let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
    line.push('\n');
    let bytes = line.as_bytes();

    #[cfg(unix)]
    if try_unix {
        let sock_path = crate::config::unix_socket_path();
        if sock_path.exists() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&sock_path) {
                let _ = stream.set_write_timeout(Some(timeout));
                let _ = stream.set_read_timeout(Some(timeout));
                if stream.write_all(bytes).is_ok() {
                    if !expect_reply {
                        return Ok(String::new());
                    }
                    let mut reader = BufReader::new(stream);
                    let mut resp = String::new();
                    if reader.read_line(&mut resp).is_ok() && !resp.trim().is_empty() {
                        return Ok(resp);
                    }
                }
            }
        }
    }

    #[cfg(not(unix))]
    let _ = try_unix;

    let addr = format!("127.0.0.1:{}", tcp_port);
    let sock_addr: std::net::SocketAddr = addr
        .parse()
        .map_err(|e: std::net::AddrParseError| e.to_string())?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, timeout)
        .map_err(|e| format!("Daemon is not reachable on {}: {}", addr, e))?;
    let _ = stream.set_write_timeout(Some(timeout));
    let _ = stream.set_read_timeout(Some(timeout));
    stream
        .write_all(bytes)
        .map_err(|e| format!("Failed writing to daemon: {}", e))?;

    if !expect_reply {
        return Ok(String::new());
    }

    let mut reader = BufReader::new(stream);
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
    #[cfg(unix)]
    unix_path: Option<(std::path::PathBuf, Option<(u64, u64)>)>,
}

impl LocalIpcServer {
    /// Starts local IPC listeners (Unix socket on POSIX + TCP localhost) and returns receiver channel.
    pub fn start(tcp_port: u16) -> Result<(Self, Receiver<IncomingRequest>), String> {
        Self::start_inner(tcp_port, true)
    }

    /// Starts TCP-only local IPC listener (for isolated tests without touching live Unix socket).
    pub fn start_tcp_only(tcp_port: u16) -> Result<(Self, Receiver<IncomingRequest>), String> {
        Self::start_inner(tcp_port, false)
    }

    fn start_inner(
        tcp_port: u16,
        bind_unix: bool,
    ) -> Result<(Self, Receiver<IncomingRequest>), String> {
        let (tx, rx) = mpsc::channel::<IncomingRequest>();

        #[cfg(unix)]
        let mut bound_unix_path = None;

        #[cfg(unix)]
        if bind_unix {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let sock_path = crate::config::unix_socket_path();
            if sock_path.exists() {
                let _ = std::fs::remove_file(&sock_path);
            }
            match std::os::unix::net::UnixListener::bind(&sock_path) {
                Ok(listener) => {
                    let _ = std::fs::set_permissions(
                        &sock_path,
                        std::fs::Permissions::from_mode(0o600),
                    );
                    let dev_ino = std::fs::metadata(&sock_path)
                        .ok()
                        .map(|m| (m.dev(), m.ino()));
                    bound_unix_path = Some((sock_path.clone(), dev_ino));
                    let tx_unix = tx.clone();
                    thread::Builder::new()
                        .name("ipc-unix".to_string())
                        .spawn(move || {
                            for stream in listener.incoming().flatten() {
                                let _ = stream.set_read_timeout(Some(CLIENT_IO_TIMEOUT));
                                let _ = stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT));
                                handle_stream(stream, &tx_unix);
                            }
                        })
                        .ok();
                }
                Err(e) => {
                    eprintln!("[WARN] Could not bind Unix socket {:?}: {}", sock_path, e);
                }
            }
        }

        #[cfg(not(unix))]
        let _ = bind_unix;

        let tcp_addr = format!("127.0.0.1:{}", tcp_port);
        match TcpListener::bind(&tcp_addr) {
            Ok(listener) => {
                let tx_tcp = tx;
                thread::Builder::new()
                    .name("ipc-tcp".to_string())
                    .spawn(move || {
                        for stream in listener.incoming().flatten() {
                            let _ = stream.set_read_timeout(Some(CLIENT_IO_TIMEOUT));
                            let _ = stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT));
                            handle_stream(stream, &tx_tcp);
                        }
                    })
                    .ok();
            }
            Err(e) => {
                #[cfg(windows)]
                return Err(format!("Could not bind TCP {}: {}", tcp_addr, e));
                #[cfg(unix)]
                {
                    if bound_unix_path.is_none() {
                        return Err(format!(
                            "Could not bind either Unix socket or TCP {}: {}",
                            tcp_addr, e
                        ));
                    }
                    eprintln!("[WARN] Could not bind TCP fallback {}: {}", tcp_addr, e);
                }
            }
        }

        Ok((
            Self {
                #[cfg(unix)]
                unix_path: bound_unix_path,
            },
            rx,
        ))
    }
}

impl Drop for LocalIpcServer {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some((path, expected_dev_ino)) = &self.unix_path {
            use std::os::unix::fs::MetadataExt;
            // Only remove the socket file if it still refers to the exact inode we bound,
            // preventing a shutting-down daemon from unlinking a replacement daemon's live socket.
            let should_remove = match (expected_dev_ino, std::fs::metadata(path)) {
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

fn handle_stream<S>(mut stream: S, tx: &Sender<IncomingRequest>)
where
    S: Read + Write,
{
    let mut line = String::new();
    {
        let mut reader = BufReader::new((&mut stream).take(MAX_IPC_LINE_BYTES));
        if reader.read_line(&mut line).is_err() {
            return;
        }
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }

    let request: IpcRequest = match serde_json::from_str(trimmed) {
        Ok(req) => req,
        Err(e) => {
            let err = IpcResponse::Error {
                message: format!("Malformed IPC request: {}", e),
            };
            if let Ok(mut raw) = serde_json::to_string(&err) {
                raw.push('\n');
                let _ = stream.write_all(raw.as_bytes());
            }
            return;
        }
    };

    let needs_reply = !matches!(request, IpcRequest::HookEvent { .. });
    if needs_reply {
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx
            .send(IncomingRequest {
                request,
                reply_tx: Some(reply_tx),
            })
            .is_ok()
        {
            if let Ok(resp) = reply_rx.recv_timeout(Duration::from_secs(2)) {
                if let Ok(mut raw) = serde_json::to_string(&resp) {
                    raw.push('\n');
                    let _ = stream.write_all(raw.as_bytes());
                    let _ = stream.flush();
                }
            }
        }
    } else {
        let _ = tx.send(IncomingRequest {
            request,
            reply_tx: None,
        });
    }
}
