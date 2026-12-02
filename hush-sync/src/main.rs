mod updater;

use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures_util::{SinkExt, StreamExt};
use hush_session_protocol::{
    ClientMessage, Member, PublicRoom, ServerMessage, SessionState, CODE_LEN, MAX_MEMBERS,
    PROTOCOL_VERSION,
};
use rand::Rng;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, Mutex};
use tokio_tungstenite::tungstenite::Message;

type Registry = Arc<Mutex<HashMap<String, Room>>>;
type CoverStore = Arc<Mutex<HashMap<String, StoredCover>>>;

/// A cover uploaded by a hush client. The bytes are kept in memory only so
/// Discord can fetch an unauthenticated image URL without ever seeing the
/// music server's credentials.
struct StoredCover {
    content_type: String,
    bytes: Vec<u8>,
}

/// A TCP stream with a prefix that was already consumed while peeking at the
/// HTTP request line. This lets the same port serve both the WebSocket relay
/// and the small cover proxy.
struct PrefixedStream<S> {
    prefix: std::io::Cursor<Vec<u8>>,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for PrefixedStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let position = this.prefix.position() as usize;
        let data = this.prefix.get_ref();
        if position < data.len() {
            let remaining = &data[position..];
            let count = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..count]);
            this.prefix.set_position((position + count) as u64);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PrefixedStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

struct MemberEntry {
    name: String,
    tx: mpsc::UnboundedSender<ServerMessage>,
}

struct Room {
    host_id: String,
    order: Vec<String>,
    members: HashMap<String, MemberEntry>,
    last_state: Option<SessionState>,
    guest_queue_enabled: bool,
    reactions_enabled: bool,
    is_private: bool,
}

impl Room {
    fn member_list(&self) -> Vec<Member> {
        self.order
            .iter()
            .filter_map(|id| {
                self.members.get(id).map(|member| Member {
                    id: id.clone(),
                    name: member.name.clone(),
                    is_host: *id == self.host_id,
                })
            })
            .collect()
    }

    fn broadcast(&self, except: Option<&str>, message: &ServerMessage) {
        for (id, member) in &self.members {
            if Some(id.as_str()) == except {
                continue;
            }
            let _ = member.tx.send(message.clone());
        }
    }

    fn send_to(&self, id: &str, message: &ServerMessage) {
        if let Some(member) = self.members.get(id) {
            let _ = member.tx.send(message.clone());
        }
    }
}

fn generate_code(rooms: &HashMap<String, Room>) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::thread_rng();
    loop {
        let code: String = (0..CODE_LEN)
            .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
            .collect();
        if !rooms.contains_key(&code) {
            return code;
        }
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let update_cfg = updater::UpdateConfig::from_env();

    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("hush-sync {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--update") {
        match updater::check_and_install(&update_cfg.repo).await {
            Ok(Some(tag)) => {
                eprintln!("[hush-sync] updated to {tag}");
                return;
            }
            Ok(None) => {
                eprintln!(
                    "[hush-sync] already up to date ({})",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            Err(err) => {
                eprintln!("[hush-sync] update failed: {err}");
                std::process::exit(1);
            }
        }
    }

    let bind = std::env::var("HUSH_SYNC_BIND").unwrap_or_else(|_| "0.0.0.0:8787".to_string());
    let listener = match TcpListener::bind(&bind).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("[hush-sync] could not bind {bind}: {err}");
            std::process::exit(1);
        }
    };

    eprintln!(
        "[hush-sync] v{} listening on {bind}",
        env!("CARGO_PKG_VERSION")
    );
    let registry: Registry = Arc::new(Mutex::new(HashMap::new()));
    let covers: CoverStore = Arc::new(Mutex::new(HashMap::new()));
    let (restart_tx, mut restart_rx) = watch::channel(false);

    if update_cfg.enabled {
        eprintln!(
            "[hush-sync] auto-update enabled (repo: {}, interval: {}s)",
            update_cfg.repo,
            update_cfg.interval.as_secs()
        );
        let update_registry = registry.clone();
        let update_restart = restart_tx.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(update_cfg.interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            // Wait 30s after boot before the first check so startup is instant.
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            loop {
                match updater::check_and_install(&update_cfg.repo).await {
                    Ok(Some(tag)) => {
                        eprintln!(
                            "[hush-sync] installed update {tag}; waiting for active sessions to finish before restarting"
                        );
                        loop {
                            let active_rooms = update_registry.lock().await.len();
                            if active_rooms == 0 {
                                eprintln!("[hush-sync] restarting into {tag}");
                                let _ = update_restart.send(true);
                                return;
                            }
                            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        eprintln!("[hush-sync] auto-update check failed: {err}");
                    }
                }
                ticker.tick().await;
            }
        });
    }

    let should_restart = loop {
        tokio::select! {
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        let registry = registry.clone();
                        let covers = covers.clone();
                        tokio::spawn(async move {
                            handle_connection(stream, registry, covers).await;
                        });
                    }
                    Err(err) => {
                        eprintln!("[hush-sync] accept error: {err}");
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                }
            }
            changed = restart_rx.changed() => {
                if changed.is_ok() && *restart_rx.borrow() {
                    break true;
                }
            }
        }
    };

    // Release the listening socket before exec'ing the updated binary.
    drop(listener);
    if should_restart {
        updater::restart_self();
    }
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|window| window == b"\r\n\r\n")
}

async fn read_request_head(
    mut stream: TcpStream,
) -> io::Result<(String, usize, Vec<u8>, TcpStream)> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    loop {
        if let Some(position) = find_head_end(&buf) {
            let head_len = position + 4;
            let head = String::from_utf8_lossy(&buf[..head_len]).to_string();
            return Ok((head, head_len, buf, stream));
        }
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "connection closed before request headers",
            ));
        }
        buf.extend_from_slice(&chunk[..read]);
        if buf.len() > 128 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request headers too large",
            ));
        }
    }
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if key.trim().eq_ignore_ascii_case(name) {
            Some(value.trim())
        } else {
            None
        }
    })
}

fn safe_content_type(value: Option<&str>) -> String {
    let mime = value
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_ascii_lowercase());
    match mime.as_deref() {
        Some("image/jpeg" | "image/jpg") => "image/jpeg".to_string(),
        Some("image/png") => "image/png".to_string(),
        Some("image/webp") => "image/webp".to_string(),
        Some("image/gif") => "image/gif".to_string(),
        _ => "image/jpeg".to_string(),
    }
}

async fn write_http_response_with_cache(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    cache_control: &str,
    body: &[u8],
    include_body: bool,
) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\nCache-Control: {cache_control}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    if include_body {
        let _ = stream.write_all(body).await;
    }
    let _ = stream.shutdown().await;
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    include_body: bool,
) {
    write_http_response_with_cache(
        stream,
        status,
        content_type,
        "public, max-age=86400",
        body,
        include_body,
    )
    .await;
}

async fn handle_rooms_http(mut stream: TcpStream, registry: Registry, method: &str) {
    if method != "GET" && method != "HEAD" {
        write_http_response_with_cache(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            "no-store",
            b"method not allowed",
            true,
        )
        .await;
        return;
    }

    let list: Vec<PublicRoom> = {
        let rooms = registry.lock().await;
        let mut out: Vec<PublicRoom> = rooms
            .iter()
            .filter(|(_, room)| !room.members.is_empty() && !room.is_private)
            .map(|(code, room)| {
                let host_name = room
                    .members
                    .get(&room.host_id)
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| "Listener".to_string());
                let (track, playing) = match &room.last_state {
                    Some(state) => (state.track.clone(), state.playing),
                    None => (None, false),
                };
                PublicRoom {
                    code: code.clone(),
                    host_name,
                    member_count: room.members.len(),
                    track,
                    playing,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.member_count
                .cmp(&a.member_count)
                .then(a.host_name.cmp(&b.host_name))
        });
        out
    };

    let body = serde_json::to_vec(&list).unwrap_or_else(|_| b"[]".to_vec());
    write_http_response_with_cache(
        &mut stream,
        "200 OK",
        "application/json",
        "no-store",
        &body,
        method == "GET",
    )
    .await;
}

async fn handle_cover_http(
    mut stream: TcpStream,
    covers: CoverStore,
    method: &str,
    path: &str,
    head: &str,
    head_len: usize,
    buffered: &[u8],
) {
    let path = path.split('?').next().unwrap_or(path);
    match method {
        "POST" => {
            let length = header_value(head, "content-length")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            if length == 0 || length > 8 * 1024 * 1024 {
                write_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    b"bad size",
                    true,
                )
                .await;
                return;
            }

            let body_start = head_len.min(buffered.len());
            let mut body = buffered[body_start..].to_vec();
            if body.len() > length {
                body.truncate(length);
            }
            while body.len() < length {
                let mut chunk = vec![0u8; (length - body.len()).min(64 * 1024)];
                match stream.read(&mut chunk).await {
                    Ok(0) => break,
                    Ok(read) => body.extend_from_slice(&chunk[..read]),
                    Err(_) => break,
                }
            }
            if body.len() != length {
                write_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    b"incomplete body",
                    true,
                )
                .await;
                return;
            }

            let token = format!("{:032x}", rand::random::<u128>());
            let content_type = safe_content_type(header_value(head, "content-type"));
            {
                let mut store = covers.lock().await;
                if store.len() >= 128 {
                    store.clear();
                }
                store.insert(
                    token.clone(),
                    StoredCover {
                        content_type,
                        bytes: body,
                    },
                );
            }
            let payload = format!("{{\"token\":\"{token}\"}}");
            write_http_response(
                &mut stream,
                "201 Created",
                "application/json",
                payload.as_bytes(),
                true,
            )
            .await;
        }
        "GET" | "HEAD" => {
            let token = path.rsplit('/').next().unwrap_or_default();
            let cover = {
                let store = covers.lock().await;
                store
                    .get(token)
                    .map(|cover| (cover.content_type.clone(), cover.bytes.clone()))
            };
            let Some((content_type, bytes)) = cover else {
                write_http_response(
                    &mut stream,
                    "404 Not Found",
                    "text/plain",
                    b"not found",
                    method == "GET",
                )
                .await;
                return;
            };
            write_http_response(
                &mut stream,
                "200 OK",
                &content_type,
                &bytes,
                method == "GET",
            )
            .await;
        }
        _ => {
            write_http_response(
                &mut stream,
                "405 Method Not Allowed",
                "text/plain",
                b"method not allowed",
                true,
            )
            .await;
        }
    }
}

async fn handle_connection(stream: TcpStream, registry: Registry, covers: CoverStore) {
    let (head, head_len, buffered, stream) = match read_request_head(stream).await {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("[hush-sync] read error: {err}");
            return;
        }
    };

    let first_line = head.lines().next().unwrap_or_default();
    let mut request = first_line.split_whitespace();
    let method = request.next().unwrap_or_default();
    let path = request.next().unwrap_or_default();
    let is_cover_path = path == "/cover"
        || path.ends_with("/cover")
        || path.starts_with("/cover/")
        || path.contains("/cover/");
    if is_cover_path {
        handle_cover_http(stream, covers, method, path, &head, head_len, &buffered).await;
        return;
    }

    let clean_path = path.split('?').next().unwrap_or(path);
    if clean_path == "/rooms" || clean_path.ends_with("/rooms") {
        handle_rooms_http(stream, registry, method).await;
        return;
    }

    if clean_path == "/health" || clean_path.ends_with("/health") {
        let rooms = registry.lock().await.len();
        let body = format!(
            "{{\"version\":\"{}\",\"rooms\":{rooms}}}",
            env!("CARGO_PKG_VERSION")
        );
        let mut stream = stream;
        write_http_response(
            &mut stream,
            "200 OK",
            "application/json",
            body.as_bytes(),
            method == "GET",
        )
        .await;
        return;
    }

    let stream = PrefixedStream {
        prefix: std::io::Cursor::new(buffered),
        inner: stream,
    };
    let ws = match tokio_tungstenite::accept_async(stream).await {
        Ok(ws) => ws,
        Err(err) => {
            eprintln!("[hush-sync] handshake failed: {err}");
            return;
        }
    };

    let (mut sink, mut source) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<ServerMessage>();
    let writer = tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            let text = match serde_json::to_string(&message) {
                Ok(text) => text,
                Err(_) => continue,
            };
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    let id = format!("{:016x}", rand::random::<u64>());
    let _ = tx.send(ServerMessage::Welcome { id: id.clone() });

    let mut name = "Listener".to_string();
    let mut joined: Option<String> = None;

    while let Some(frame) = source.next().await {
        let frame = match frame {
            Ok(frame) => frame,
            Err(err) => {
                eprintln!("[hush-sync] read error: {err}");
                break;
            }
        };

        let text = match frame {
            Message::Text(text) => text.to_string(),
            Message::Close(_) => break,
            _ => continue,
        };

        let message: ClientMessage = match serde_json::from_str(&text) {
            Ok(message) => message,
            Err(_) => {
                let _ = tx.send(ServerMessage::Error {
                    message: "invalid message".into(),
                });
                continue;
            }
        };

        match message {
            ClientMessage::Hello {
                name: requested,
                protocol,
            } => {
                if protocol != PROTOCOL_VERSION {
                    let _ = tx.send(ServerMessage::Error {
                        message: format!(
                            "protocol mismatch (relay {PROTOCOL_VERSION}, client {protocol})"
                        ),
                    });
                    break;
                }
                let trimmed: String = requested.trim().chars().take(40).collect();
                if !trimmed.is_empty() {
                    name = trimmed;
                }
            }
            ClientMessage::Create { is_private } => {
                if joined.is_some() {
                    let _ = tx.send(ServerMessage::Error {
                        message: "already in a session".into(),
                    });
                    continue;
                }

                let mut rooms = registry.lock().await;
                let code = generate_code(&rooms);
                let mut room = Room {
                    host_id: id.clone(),
                    order: vec![id.clone()],
                    members: HashMap::new(),
                    last_state: None,
                    guest_queue_enabled: true,
                    reactions_enabled: true,
                    is_private,
                };
                room.members.insert(
                    id.clone(),
                    MemberEntry {
                        name: name.clone(),
                        tx: tx.clone(),
                    },
                );
                let members = room.member_list();
                let guest_queue_enabled = room.guest_queue_enabled;
                let reactions_enabled = room.reactions_enabled;
                rooms.insert(code.clone(), room);
                drop(rooms);

                joined = Some(code.clone());
                let _ = tx.send(ServerMessage::Created { code: code.clone() });
                let _ = tx.send(ServerMessage::Joined {
                    code: code.clone(),
                    host_id: id.clone(),
                    members,
                    guest_queue_enabled,
                    reactions_enabled,
                    is_private,
                });
                eprintln!("[hush-sync] room {code} created by {name} (private={is_private})");
            }
            ClientMessage::Join { code } => {
                if joined.is_some() {
                    let _ = tx.send(ServerMessage::Error {
                        message: "already in a session".into(),
                    });
                    continue;
                }

                let mut rooms = registry.lock().await;
                let Some(room) = rooms.get_mut(&code) else {
                    let _ = tx.send(ServerMessage::Error {
                        message: "session not found".into(),
                    });
                    continue;
                };
                if room.members.len() >= MAX_MEMBERS {
                    let _ = tx.send(ServerMessage::Error {
                        message: "session is full".into(),
                    });
                    continue;
                }

                room.order.push(id.clone());
                room.members.insert(
                    id.clone(),
                    MemberEntry {
                        name: name.clone(),
                        tx: tx.clone(),
                    },
                );
                let members = room.member_list();
                let host_id = room.host_id.clone();
                let last_state = room.last_state.clone();
                let guest_queue_enabled = room.guest_queue_enabled;
                let reactions_enabled = room.reactions_enabled;
                let is_private = room.is_private;
                room.broadcast(
                    Some(&id),
                    &ServerMessage::MemberJoined {
                        member: Member {
                            id: id.clone(),
                            name: name.clone(),
                            is_host: false,
                        },
                    },
                );
                drop(rooms);

                joined = Some(code.clone());
                let _ = tx.send(ServerMessage::Joined {
                    code: code.clone(),
                    host_id,
                    members,
                    guest_queue_enabled,
                    reactions_enabled,
                    is_private,
                });
                if let Some(state) = last_state {
                    let _ = tx.send(ServerMessage::State { state });
                }
                eprintln!("[hush-sync] {name} joined room {code}");
            }
            ClientMessage::State { state } => {
                let mut rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get_mut(code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = tx.send(ServerMessage::Error {
                        message: "only the host can update playback".into(),
                    });
                    continue;
                }
                room.last_state = Some(state.clone());
                room.broadcast(Some(&id), &ServerMessage::State { state });
            }
            ClientMessage::SyncReq { nonce, t0 } => {
                let rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get(code) else {
                    continue;
                };
                if room.host_id == id {
                    continue;
                }
                let host_id = room.host_id.clone();
                room.send_to(
                    &host_id,
                    &ServerMessage::SyncReq {
                        from: id.clone(),
                        nonce,
                        t0,
                    },
                );
            }
            ClientMessage::SyncResp { to, nonce, t1, t2 } => {
                let rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get(code) else {
                    continue;
                };
                if room.host_id != id {
                    continue;
                }
                room.send_to(&to, &ServerMessage::SyncResp { nonce, t1, t2 });
            }
            ClientMessage::QueueAdd { track, play_next } => {
                let rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get(code) else {
                    continue;
                };
                if !room.guest_queue_enabled && room.host_id != id {
                    let _ = tx.send(ServerMessage::Error {
                        message: "the host has disabled guest queueing".into(),
                    });
                    continue;
                }
                room.broadcast(
                    None,
                    &ServerMessage::QueueAdded {
                        from_id: id.clone(),
                        from_name: name.clone(),
                        track,
                        play_next,
                    },
                );
            }
            ClientMessage::SetGuestQueue { enabled } => {
                let mut rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get_mut(code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = tx.send(ServerMessage::Error {
                        message: "only the host can change Jam settings".into(),
                    });
                    continue;
                }
                room.guest_queue_enabled = enabled;
                room.broadcast(None, &ServerMessage::GuestQueueChanged { enabled });
            }
            ClientMessage::SetReactionsEnabled { enabled } => {
                let mut rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get_mut(code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = tx.send(ServerMessage::Error {
                        message: "only the host can change Jam settings".into(),
                    });
                    continue;
                }
                room.reactions_enabled = enabled;
                room.broadcast(None, &ServerMessage::ReactionsEnabledChanged { enabled });
            }
            ClientMessage::SetPrivate { is_private } => {
                let mut rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get_mut(code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = tx.send(ServerMessage::Error {
                        message: "only the host can change Jam settings".into(),
                    });
                    continue;
                }
                room.is_private = is_private;
                room.broadcast(None, &ServerMessage::PrivateChanged { is_private });
            }
            ClientMessage::Kick { id: target_id } => {
                let mut rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get_mut(code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = tx.send(ServerMessage::Error {
                        message: "only the host can remove listeners".into(),
                    });
                    continue;
                }
                if target_id == id {
                    continue;
                }
                if let Some(removed) = room.members.remove(&target_id) {
                    room.order.retain(|m| m != &target_id);
                    let _ = removed.tx.send(ServerMessage::Kicked {
                        reason: "Removed by the host".into(),
                    });
                    room.broadcast(None, &ServerMessage::MemberLeft { id: target_id });
                }
            }
            ClientMessage::TransferHost { to } => {
                let mut rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get_mut(code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = tx.send(ServerMessage::Error {
                        message: "only the host can hand off DJ control".into(),
                    });
                    continue;
                }
                if to == id || !room.members.contains_key(&to) {
                    continue;
                }
                room.host_id = to.clone();
                room.last_state = None;
                room.broadcast(
                    None,
                    &ServerMessage::HostChanged {
                        host_id: to.clone(),
                    },
                );
                eprintln!("[hush-sync] room {code}: host handed off to {to}");
            }
            ClientMessage::React { emoji } => {
                let trimmed = emoji.trim();
                if trimmed.is_empty() || trimmed.chars().count() > 16 || trimmed.len() > 64 {
                    continue;
                }
                let rooms = registry.lock().await;
                let Some(code) = joined.as_ref() else {
                    continue;
                };
                let Some(room) = rooms.get(code) else {
                    continue;
                };
                let is_host = room.host_id == id;
                if !room.reactions_enabled && !is_host {
                    continue;
                }
                room.broadcast(
                    None,
                    &ServerMessage::Reaction {
                        from_id: id.clone(),
                        from_name: name.clone(),
                        emoji: trimmed.to_string(),
                    },
                );
            }
            ClientMessage::Leave => break,
            ClientMessage::Heartbeat => {}
        }
    }

    if let Some(code) = joined {
        let mut rooms = registry.lock().await;
        let mut remove_room = false;

        if let Some(room) = rooms.get_mut(&code) {
            room.members.remove(&id);
            room.order.retain(|member| member != &id);

            if room.members.is_empty() {
                remove_room = true;
            } else {
                room.broadcast(None, &ServerMessage::MemberLeft { id: id.clone() });
                if room.host_id == id {
                    if let Some(next) = room.order.first().cloned() {
                        room.host_id = next.clone();
                        room.last_state = None;
                        room.broadcast(
                            None,
                            &ServerMessage::HostChanged {
                                host_id: next.clone(),
                            },
                        );
                        eprintln!("[hush-sync] room {code}: host migrated to {next}");
                    }
                }
            }
        }

        if remove_room {
            rooms.remove(&code);
            eprintln!("[hush-sync] room {code} closed");
        }
    }

    drop(tx);
    let _ = writer.await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_codes_are_unique_and_six_characters() {
        let rooms = HashMap::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let code = generate_code(&rooms);
            assert_eq!(code.len(), CODE_LEN);
            assert!(code.chars().all(|ch| ch.is_ascii_alphanumeric()));
            assert!(seen.insert(code));
        }
    }

    #[test]
    fn content_types_are_sanitized() {
        assert_eq!(safe_content_type(Some("image/png")), "image/png");
        assert_eq!(
            safe_content_type(Some("image/webp; charset=utf-8")),
            "image/webp"
        );
        assert_eq!(safe_content_type(Some("text/html")), "image/jpeg");
        assert_eq!(safe_content_type(Some("image/svg+xml")), "image/jpeg");
        assert_eq!(safe_content_type(Some("text/html\r\nX: y")), "image/jpeg");
        assert_eq!(safe_content_type(None), "image/jpeg");
    }

    #[test]
    fn header_lookup_is_case_insensitive() {
        let head = "GET / HTTP/1.1\r\nContent-Type: image/png\r\nContent-Length: 4\r\n\r\n";
        assert_eq!(header_value(head, "content-type"), Some("image/png"));
        assert_eq!(header_value(head, "Content-Length"), Some("4"));
        assert_eq!(header_value(head, "missing"), None);
    }
}
