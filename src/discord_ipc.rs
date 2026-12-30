use serde_json::{json, Value};
use std::fmt;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

const MAX_DISCORD_FRAME_BYTES: usize = 1024 * 1024;

static NONCE_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_nonce() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("ag-{}-{}-{}", std::process::id(), ts, seq)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscordIpcError {
    /// Socket/pipe I/O failure, closed connection, or malformed framing.
    Transport(String),
    /// Discord accepted the frame on a healthy socket but rejected the RPC payload (`evt == "ERROR"`).
    RpcRejected(String),
}

impl fmt::Display for DiscordIpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(msg) => write!(f, "{}", msg),
            Self::RpcRejected(msg) => write!(f, "Discord RPC rejected payload: {}", msg),
        }
    }
}

/// Encodes a single Discord IPC binary frame (`<II` little-endian opcode + length + JSON UTF-8).
pub fn encode_frame(opcode: u32, payload: &Value) -> Result<Vec<u8>, DiscordIpcError> {
    let data = serde_json::to_vec(payload)
        .map_err(|e| DiscordIpcError::Transport(format!("JSON encode error: {}", e)))?;
    let mut packet = Vec::with_capacity(8 + data.len());
    packet.extend_from_slice(&opcode.to_le_bytes());
    packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
    packet.extend_from_slice(&data);
    Ok(packet)
}

/// Reads and decodes a single Discord IPC binary frame from any `Read` stream.
pub fn read_frame<R: Read>(stream: &mut R) -> Result<(u32, Value), DiscordIpcError> {
    let mut header = [0u8; 8];
    stream
        .read_exact(&mut header)
        .map_err(|e| DiscordIpcError::Transport(format!("IPC header read failed: {}", e)))?;

    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > MAX_DISCORD_FRAME_BYTES {
        return Err(DiscordIpcError::Transport(format!(
            "IPC payload too large: {} bytes",
            len
        )));
    }

    let mut buf = vec![0u8; len];
    if len > 0 {
        stream
            .read_exact(&mut buf)
            .map_err(|e| DiscordIpcError::Transport(format!("IPC payload read failed: {}", e)))?;
    }

    let value = if buf.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&buf)
            .map_err(|e| DiscordIpcError::Transport(format!("Malformed Discord JSON: {}", e)))?
    };
    Ok((opcode, value))
}

#[cfg(unix)]
type IpcStream = std::os::unix::net::UnixStream;

#[cfg(windows)]
type IpcStream = std::fs::File;

pub struct DiscordIpcClient {
    client_id: String,
    stream: Option<IpcStream>,
    connected_path: Option<String>,
}

impl DiscordIpcClient {
    pub fn new(client_id: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            stream: None,
            connected_path: None,
        }
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn set_client_id(&mut self, new_id: String) {
        if self.client_id != new_id {
            self.close();
            self.client_id = new_id;
        }
    }

    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    pub fn connected_path(&self) -> Option<&str> {
        self.connected_path.as_deref()
    }

    /// Finds candidate Discord IPC endpoints across native installs, Flatpak, Snap, Vesktop, Equibop, ArmCord, Legcord.
    pub fn candidate_endpoints() -> Vec<String> {
        let mut candidates = Vec::new();

        #[cfg(windows)]
        {
            for i in 0..10 {
                candidates.push(format!(r"\\.\pipe\discord-ipc-{}", i));
            }
        }

        #[cfg(unix)]
        {
            let mut base_dirs = Vec::new();
            if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
                if !xdg.trim().is_empty() {
                    base_dirs.push(std::path::PathBuf::from(xdg));
                }
            }
            if let Some(uid) = crate::config::current_uid() {
                let run_user = std::path::PathBuf::from(format!("/run/user/{}", uid));
                if !base_dirs.contains(&run_user) {
                    base_dirs.push(run_user);
                }
            }
            if let Ok(tmp) = std::env::var("TMPDIR") {
                if !tmp.trim().is_empty() {
                    base_dirs.push(std::path::PathBuf::from(tmp));
                }
            }
            for fallback in ["/tmp", "/var/tmp"] {
                let p = std::path::PathBuf::from(fallback);
                if !base_dirs.contains(&p) {
                    base_dirs.push(p);
                }
            }

            const SUBDIRS: &[&str] = &[
                "",
                "app/com.discordapp.Discord",
                "app/com.discordapp.DiscordCanary",
                "app/com.discordapp.DiscordPTB",
                "app/dev.vencord.Vesktop",
                "app/org.equicord.equibop",
                "app/io.github.armcord.ArmCord",
                "app/com.github.legcord.Legcord",
                "snap.discord",
                "snap.discord-canary",
                "snap.discord-ptb",
            ];

            for base in base_dirs {
                if !base.exists() {
                    continue;
                }
                for sub in SUBDIRS {
                    let dir = if sub.is_empty() {
                        base.clone()
                    } else {
                        base.join(sub)
                    };
                    if !dir.exists() {
                        continue;
                    }
                    for i in 0..10 {
                        let sock = dir.join(format!("discord-ipc-{}", i));
                        if sock.exists() {
                            candidates.push(sock.to_string_lossy().to_string());
                        }
                    }
                }
            }
        }

        candidates
    }

    /// Returns endpoints that are actively accepting connections (used by `doctor` to ignore stale sockets).
    pub fn detected_endpoints() -> Vec<String> {
        #[cfg(windows)]
        {
            Self::candidate_endpoints()
                .into_iter()
                .filter(|pipe| {
                    match std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(pipe)
                    {
                        Ok(_) => true,
                        Err(e) => e.raw_os_error() == Some(231),
                    }
                })
                .collect()
        }
        #[cfg(unix)]
        {
            Self::candidate_endpoints()
                .into_iter()
                .filter(|sock| std::os::unix::net::UnixStream::connect(sock).is_ok())
                .collect()
        }
    }

    pub fn connect(&mut self) -> Result<String, String> {
        self.close();
        let endpoints = Self::candidate_endpoints();
        if endpoints.is_empty() {
            return Err("Discord IPC socket/pipe not found (is Discord running?)".to_string());
        }

        let mut last_err = String::new();
        for endpoint in endpoints {
            match self.try_connect_endpoint(&endpoint) {
                Ok(()) => return Ok(endpoint),
                Err(e) => {
                    last_err = format!("{}: {}", endpoint, e);
                    self.close();
                }
            }
        }

        Err(if last_err.is_empty() {
            "Failed to connect to any Discord IPC endpoint".to_string()
        } else {
            last_err
        })
    }

    fn try_connect_endpoint(&mut self, endpoint: &str) -> Result<(), DiscordIpcError> {
        #[cfg(unix)]
        let stream = {
            let s = std::os::unix::net::UnixStream::connect(endpoint)
                .map_err(|e| DiscordIpcError::Transport(format!("connect error: {}", e)))?;
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
            s
        };

        #[cfg(windows)]
        let stream = {
            const ERROR_PIPE_BUSY: i32 = 231;
            let mut opened = None;
            let mut last_err = String::new();
            for attempt in 0..3 {
                match std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(endpoint)
                {
                    Ok(f) => {
                        opened = Some(f);
                        break;
                    }
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt < 2 => {
                        last_err = format!("pipe busy: {}", e);
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(e) => {
                        last_err = format!("pipe open error: {}", e);
                        break;
                    }
                }
            }
            opened.ok_or(DiscordIpcError::Transport(last_err))?
        };

        self.stream = Some(stream);
        self.connected_path = Some(endpoint.to_string());

        let handshake = json!({
            "v": 1,
            "client_id": self.client_id,
        });
        self.write_packet(OP_HANDSHAKE, &handshake)?;

        for _ in 0..5 {
            let (op, resp) = self.read_packet()?;
            match op {
                OP_PING => {
                    self.write_packet(OP_PONG, &resp)?;
                }
                OP_CLOSE => {
                    return Err(DiscordIpcError::Transport(format!(
                        "Discord closed during handshake: {}",
                        resp
                    )));
                }
                OP_FRAME => {
                    if resp.get("evt").and_then(Value::as_str) == Some("ERROR") {
                        let msg = resp
                            .pointer("/data/message")
                            .and_then(Value::as_str)
                            .unwrap_or("handshake rejected");
                        return Err(DiscordIpcError::RpcRejected(msg.to_string()));
                    }
                    let cmd = resp.get("cmd").and_then(Value::as_str);
                    let evt = resp.get("evt").and_then(Value::as_str);
                    if cmd == Some("DISPATCH") && evt == Some("READY") {
                        return Ok(());
                    }
                    return Err(DiscordIpcError::Transport(format!(
                        "unexpected handshake frame: {}",
                        resp
                    )));
                }
                _ => {}
            }
        }

        Err(DiscordIpcError::Transport(
            "Handshake did not receive READY frame".to_string(),
        ))
    }

    /// Non-blocking liveness poll so restarting/closing Discord while Idle or in Strict mode
    /// is detected promptly instead of waiting forever on a dead socket.
    pub fn poll_connection(&mut self) -> bool {
        #[cfg(unix)]
        {
            if !self.is_connected() {
                return false;
            }
            // Peek/drain any pending server frames (PING, CLOSE, or EOF) without blocking.
            if let Some(s) = self.stream.as_ref() {
                if s.set_nonblocking(true).is_err() {
                    return true;
                }
            }

            let mut alive = true;
            for _ in 0..4 {
                let mut header = [0u8; 8];
                let read_res = {
                    let Some(s) = self.stream.as_mut() else {
                        return false;
                    };
                    s.read(&mut header)
                };
                match read_res {
                    Ok(0) => {
                        // Peer closed cleanly (Discord restarted/exited)
                        alive = false;
                        break;
                    }
                    Ok(n) => {
                        // Switch back to blocking briefly to finish reading this exact frame cleanly
                        if let Some(s) = self.stream.as_ref() {
                            let _ = s.set_nonblocking(false);
                        }
                        if n < 8 {
                            let rest_ok = self
                                .stream
                                .as_mut()
                                .map(|s| s.read_exact(&mut header[n..]).is_ok())
                                .unwrap_or(false);
                            if !rest_ok {
                                alive = false;
                                break;
                            }
                        }
                        let opcode =
                            u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
                        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]])
                            as usize;
                        if len > MAX_DISCORD_FRAME_BYTES {
                            alive = false;
                            break;
                        }
                        let mut buf = vec![0u8; len];
                        if len > 0 {
                            let body_ok = self
                                .stream
                                .as_mut()
                                .map(|s| s.read_exact(&mut buf).is_ok())
                                .unwrap_or(false);
                            if !body_ok {
                                alive = false;
                                break;
                            }
                        }
                        match opcode {
                            OP_PING => {
                                let val = serde_json::from_slice(&buf).unwrap_or(Value::Null);
                                if self.write_packet(OP_PONG, &val).is_err() {
                                    alive = false;
                                    break;
                                }
                            }
                            OP_CLOSE => {
                                alive = false;
                                break;
                            }
                            _ => {}
                        }
                        if let Some(s) = self.stream.as_ref() {
                            let _ = s.set_nonblocking(true);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        break;
                    }
                    Err(_) => {
                        alive = false;
                        break;
                    }
                }
            }

            if let Some(s) = self.stream.as_ref() {
                let _ = s.set_nonblocking(false);
            }
            if !alive {
                self.close();
            }
            alive
        }

        #[cfg(not(unix))]
        {
            self.is_connected()
        }
    }

    pub fn set_activity(&mut self, activity: Option<&Value>) -> Result<(), DiscordIpcError> {
        let was_connected = self.is_connected();
        if !was_connected {
            self.connect().map_err(DiscordIpcError::Transport)?;
        }

        match self.send_set_activity_once(activity) {
            Ok(()) => Ok(()),
            // Only reconnect & retry on transport/socket errors — NEVER on Discord RPC payload rejections!
            Err(DiscordIpcError::Transport(first_err)) if was_connected => {
                self.close();
                self.connect().map_err(DiscordIpcError::Transport)?;
                self.send_set_activity_once(activity)
                    .map_err(|retry_err| match retry_err {
                        DiscordIpcError::RpcRejected(m) => DiscordIpcError::RpcRejected(m),
                        DiscordIpcError::Transport(m) => DiscordIpcError::Transport(format!(
                            "{} (retry failed: {})",
                            first_err, m
                        )),
                    })
            }
            Err(e) => Err(e),
        }
    }

    fn send_set_activity_once(&mut self, activity: Option<&Value>) -> Result<(), DiscordIpcError> {
        let nonce = next_nonce();
        // Per Discord IPC spec: omit "activity" key entirely when clearing activity.
        let args = match activity {
            Some(act) => json!({
                "pid": std::process::id(),
                "activity": act,
            }),
            None => json!({
                "pid": std::process::id(),
            }),
        };

        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": args,
            "nonce": nonce,
        });

        if let Err(e) = self.write_packet(OP_FRAME, &payload) {
            self.close();
            return Err(e);
        }

        let deadline = Instant::now() + Duration::from_secs(5);
        for _ in 0..16 {
            if Instant::now() > deadline {
                self.close();
                return Err(DiscordIpcError::Transport(
                    "Timed out waiting for SET_ACTIVITY response".to_string(),
                ));
            }

            match self.read_packet() {
                Ok((OP_PING, ping_body)) => {
                    if let Err(e) = self.write_packet(OP_PONG, &ping_body) {
                        self.close();
                        return Err(e);
                    }
                }
                Ok((OP_PONG, _)) => continue,
                Ok((OP_CLOSE, body)) => {
                    self.close();
                    return Err(DiscordIpcError::Transport(format!(
                        "Discord closed IPC connection: {}",
                        body
                    )));
                }
                Ok((OP_FRAME, resp)) => {
                    let resp_nonce = resp.get("nonce").and_then(Value::as_str);
                    if resp_nonce != Some(nonce.as_str()) {
                        // Unsolicited DISPATCH or mismatched frame; keep draining until our nonce arrives.
                        continue;
                    }
                    if resp.get("evt").and_then(Value::as_str) == Some("ERROR") {
                        let msg = resp
                            .pointer("/data/message")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown Discord RPC error");
                        return Err(DiscordIpcError::RpcRejected(msg.to_string()));
                    }
                    return Ok(());
                }
                Ok(_) => continue,
                Err(e) => {
                    self.close();
                    return Err(e);
                }
            }
        }

        self.close();
        Err(DiscordIpcError::Transport(
            "Did not receive matching SET_ACTIVITY reply within 16 frames".to_string(),
        ))
    }

    pub fn clear_activity(&mut self) -> Result<(), DiscordIpcError> {
        if !self.is_connected() {
            return Ok(());
        }
        self.set_activity(None)
    }

    pub fn close(&mut self) {
        self.stream = None;
        self.connected_path = None;
    }

    fn write_packet(&mut self, opcode: u32, payload: &Value) -> Result<(), DiscordIpcError> {
        let packet = encode_frame(opcode, payload)?;
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| DiscordIpcError::Transport("Discord IPC not connected".to_string()))?;

        stream
            .write_all(&packet)
            .and_then(|_| stream.flush())
            .map_err(|e| DiscordIpcError::Transport(format!("IPC write failed: {}", e)))
    }

    fn read_packet(&mut self) -> Result<(u32, Value), DiscordIpcError> {
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| DiscordIpcError::Transport("Discord IPC not connected".to_string()))?;
        read_frame(stream)
    }
}
