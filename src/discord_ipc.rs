use serde_json::{json, Value};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

static NONCE_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_nonce() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("ag-{}-{}-{}", std::process::id(), ts, seq)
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

    /// Finds candidate Discord IPC endpoints across native installs, Flatpak, Snap, and Vesktop.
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
                if !xdg.is_empty() {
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
                if !tmp.is_empty() {
                    base_dirs.push(std::path::PathBuf::from(tmp));
                }
            }
            for fallback in ["/tmp", "/var/tmp"] {
                let p = std::path::PathBuf::from(fallback);
                if !base_dirs.contains(&p) {
                    base_dirs.push(p);
                }
            }

            // Subdirectories used by sandboxed Discord clients (Flatpak, Snap, Vesktop, Equibop, ArmCord, Legcord)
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

    /// Returns endpoints that currently appear reachable on this machine (used by `doctor`).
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
                        // ERROR_PIPE_BUSY (231) means the pipe exists and Discord is running.
                        Err(e) => e.raw_os_error() == Some(231),
                    }
                })
                .collect()
        }
        #[cfg(not(windows))]
        {
            Self::candidate_endpoints()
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

    fn try_connect_endpoint(&mut self, endpoint: &str) -> Result<(), String> {
        #[cfg(unix)]
        let stream = {
            let s = std::os::unix::net::UnixStream::connect(endpoint)
                .map_err(|e| format!("connect error: {}", e))?;
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let _ = s.set_write_timeout(Some(std::time::Duration::from_secs(5)));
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
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    Err(e) => {
                        last_err = format!("pipe open error: {}", e);
                        break;
                    }
                }
            }
            opened.ok_or(last_err)?
        };

        self.stream = Some(stream);
        self.connected_path = Some(endpoint.to_string());

        let handshake = json!({
            "v": 1,
            "client_id": self.client_id,
        });
        self.write_packet(OP_HANDSHAKE, &handshake)?;

        let (op, resp) = self.read_packet()?;
        if op == OP_FRAME && resp.get("cmd").and_then(Value::as_str) == Some("DISPATCH") {
            Ok(())
        } else {
            Err(format!(
                "unexpected handshake response (op={}): {}",
                op, resp
            ))
        }
    }

    pub fn set_activity(&mut self, activity: Option<&Value>) -> Result<(), String> {
        let was_connected = self.is_connected();
        if !was_connected {
            self.connect()?;
        }

        match self.send_set_activity_once(activity) {
            Ok(()) => Ok(()),
            Err(first_err) if was_connected => {
                // Socket may have gone stale after a Discord restart; retry once immediately.
                self.close();
                self.connect()?;
                self.send_set_activity_once(activity).map_err(|_| first_err)
            }
            Err(e) => Err(e),
        }
    }

    fn send_set_activity_once(&mut self, activity: Option<&Value>) -> Result<(), String> {
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": std::process::id(),
                "activity": activity,
            },
            "nonce": next_nonce(),
        });

        if let Err(e) = self.write_packet(OP_FRAME, &payload) {
            self.close();
            return Err(e);
        }

        // Read response, transparently replying to PING frames if Discord sends one.
        for _ in 0..3 {
            match self.read_packet() {
                Ok((OP_PING, ping_body)) => {
                    let _ = self.write_packet(OP_PONG, &ping_body);
                }
                Ok((OP_CLOSE, body)) => {
                    self.close();
                    return Err(format!("Discord closed IPC connection: {}", body));
                }
                Ok((OP_FRAME, resp)) => {
                    if resp.get("evt").and_then(Value::as_str) == Some("ERROR") {
                        let msg = resp
                            .pointer("/data/message")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown Discord RPC error");
                        return Err(format!("Discord RPC error: {}", msg));
                    }
                    return Ok(());
                }
                Ok(_) => return Ok(()),
                Err(e) => {
                    self.close();
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    pub fn clear_activity(&mut self) -> Result<(), String> {
        if !self.is_connected() {
            return Ok(());
        }
        self.set_activity(None)
    }

    pub fn close(&mut self) {
        self.stream = None;
        self.connected_path = None;
    }

    fn write_packet(&mut self, opcode: u32, payload: &Value) -> Result<(), String> {
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| "Discord IPC not connected".to_string())?;
        let data = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
        // Combine header + payload into a single buffer for atomic writes on Windows Named Pipes & Unix sockets.
        let mut packet = Vec::with_capacity(8 + data.len());
        packet.extend_from_slice(&opcode.to_le_bytes());
        packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
        packet.extend_from_slice(&data);

        stream
            .write_all(&packet)
            .and_then(|_| stream.flush())
            .map_err(|e| format!("IPC write failed: {}", e))
    }

    fn read_packet(&mut self) -> Result<(u32, Value), String> {
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| "Discord IPC not connected".to_string())?;

        let mut header = [0u8; 8];
        stream
            .read_exact(&mut header)
            .map_err(|e| format!("IPC header read failed: {}", e))?;

        let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        if len > 1024 * 1024 {
            return Err(format!("IPC payload too large: {} bytes", len));
        }

        let mut buf = vec![0u8; len];
        if len > 0 {
            stream
                .read_exact(&mut buf)
                .map_err(|e| format!("IPC payload read failed: {}", e))?;
        }

        let value = if buf.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&buf).unwrap_or(Value::Null)
        };
        Ok((opcode, value))
    }
}
