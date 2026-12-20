mod updater;

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::task::{Context, Poll};
use std::time::Instant;

use futures_util::{SinkExt, StreamExt};
use hush_session_protocol::{
    sign_request, unix_timestamp_secs, ClientMessage, Member, PublicListener, PublicRoom,
    ServerMessage, SessionState, SessionTrack, AUTH_MAX_SKEW_SECS, AUTH_SIGNATURE_HEADER,
    AUTH_TIMESTAMP_HEADER, CODE_LEN, MAX_MEMBERS, PROTOCOL_VERSION,
};
use rand::Rng;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

type RelayState = Arc<RwLock<RelayInner>>;
type CoverStore = Arc<StdMutex<CoverCache>>;

const MAX_CONNECTIONS: usize = 128;
const MAX_CONNECTIONS_PER_IP: usize = 16;
const OUTGOING_QUEUE_CAPACITY: usize = 32;
const MAX_WS_MESSAGE_SIZE: usize = 64 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const CONNECTION_HEADER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const WS_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
const COVER_BODY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const MAX_COVERS: usize = 128;
const MAX_COVER_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// Token budget for room creation and joins per IP: a burst of 20, refilling at 20/minute.
const JOIN_BURST: f64 = 20.0;
const JOIN_REFILL_PER_SEC: f64 = 20.0 / 60.0;
/// Token budget for cover uploads per IP: a burst of 120, refilling at
/// 30/minute. Uploads happen once per track change and are only used when
/// Discord Rich Presence is enabled.
const COVER_BURST: f64 = 120.0;
const COVER_REFILL_PER_SEC: f64 = 0.5;
/// Token budget for the public directory endpoints per IP: a burst of 240,
/// refilling at 240/minute. hush polls `/listeners` every few seconds while the
/// Listen Together view is open, and several clients behind one reverse proxy
/// share the proxy's address, so this only needs to stop scrapers.
const DIRECTORY_BURST: f64 = 240.0;
const DIRECTORY_REFILL_PER_SEC: f64 = 4.0;
/// Cap the per-IP bucket map so a spoofed/rotating source cannot grow it forever.
const MAX_RATE_LIMIT_BUCKETS: usize = 4096;
const RATE_LIMIT_BUCKET_TTL: std::time::Duration = std::time::Duration::from_secs(600);

/// Simple per-IP token bucket used to throttle unauthenticated endpoints.
#[derive(Default)]
struct RateLimiter {
    buckets: StdMutex<HashMap<IpAddr, TokenBucket>>,
}

struct TokenBucket {
    tokens: f64,
    last: Instant,
}

impl RateLimiter {
    fn allow(&self, ip: IpAddr, burst: f64, refill_per_sec: f64) -> bool {
        let now = Instant::now();
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if buckets.len() >= MAX_RATE_LIMIT_BUCKETS {
            buckets.retain(|_, bucket| now.duration_since(bucket.last) < RATE_LIMIT_BUCKET_TTL);
            if buckets.len() >= MAX_RATE_LIMIT_BUCKETS && !buckets.contains_key(&ip) {
                if let Some(oldest_ip) = buckets
                    .iter()
                    .min_by_key(|(_, bucket)| bucket.last)
                    .map(|(k, _)| *k)
                {
                    buckets.remove(&oldest_ip);
                }
            }
        }
        let bucket = buckets.entry(ip).or_insert(TokenBucket {
            tokens: burst,
            last: now,
        });
        let elapsed = now.duration_since(bucket.last).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * refill_per_sec).min(burst);
        bucket.last = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Per-process relay options shared by every connection.
struct RelayCtx {
    limiter: RateLimiter,
    /// Whether `/rooms` and `/listeners` may publish who is listening to what.
    directory_enabled: bool,
    /// Optional shared bearer token (`HUSH_SYNC_TOKEN`). When set, all control
    /// and upload endpoints require `Authorization: Bearer <token>`.
    auth_token: Option<String>,
    /// Active concurrent TCP connections per source IP.
    per_ip: StdMutex<HashMap<IpAddr, usize>>,
}

struct IpPermit<'a> {
    ctx: &'a RelayCtx,
    ip: IpAddr,
}

impl Drop for IpPermit<'_> {
    fn drop(&mut self) {
        let mut counts = self.ctx.per_ip.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = counts.get_mut(&self.ip) {
            if *count <= 1 {
                counts.remove(&self.ip);
            } else {
                *count -= 1;
            }
        }
    }
}

impl RelayCtx {
    fn from_env() -> Self {
        let auth_token = std::env::var("HUSH_SYNC_TOKEN")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        Self {
            limiter: RateLimiter::default(),
            directory_enabled: env_flag("HUSH_SYNC_PUBLIC_DIRECTORY", true),
            auth_token,
            per_ip: StdMutex::new(HashMap::new()),
        }
    }

    fn is_authorized(&self, head: &str, method: &str, path: &str) -> bool {
        let Some(expected) = self.auth_token.as_deref() else {
            return true;
        };
        let sig_count = header_count(head, AUTH_SIGNATURE_HEADER);
        let ts_count = header_count(head, AUTH_TIMESTAMP_HEADER);
        if sig_count > 0 || ts_count > 0 {
            if sig_count != 1 || ts_count != 1 {
                return false;
            }
            let Some(ts_raw) = header_value(head, AUTH_TIMESTAMP_HEADER) else {
                return false;
            };
            let Some(sig) = header_value(head, AUTH_SIGNATURE_HEADER) else {
                return false;
            };
            let Ok(ts) = ts_raw.trim().parse::<u64>() else {
                return false;
            };
            let now = unix_timestamp_secs();
            if now.abs_diff(ts) > AUTH_MAX_SKEW_SECS {
                return false;
            }
            let expected_sig = sign_request(expected, ts, method, path);
            return ct_eq(
                sig.trim().to_ascii_lowercase().as_bytes(),
                expected_sig.as_bytes(),
            );
        }
        if header_count(head, "authorization") != 1 {
            return false;
        }
        let Some(provided) = extract_bearer(head) else {
            return false;
        };
        ct_eq(provided.as_bytes(), expected.as_bytes())
    }

    fn try_acquire_ip(&self, ip: IpAddr) -> Option<IpPermit<'_>> {
        let mut counts = self.per_ip.lock().unwrap_or_else(|e| e.into_inner());
        let count = counts.entry(ip).or_insert(0);
        if *count >= MAX_CONNECTIONS_PER_IP {
            return None;
        }
        *count += 1;
        Some(IpPermit { ctx: self, ip })
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn extract_bearer(head: &str) -> Option<&str> {
    let value = header_value(head, "authorization")?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

fn is_valid_cover_token(token: &str) -> bool {
    token.len() == 32
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn sniff_image_content_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    None
}

fn header_count(head: &str, name: &str) -> usize {
    head.lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .count()
}

fn env_flag(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(value) => parse_flag(&value),
        Err(_) => default,
    }
}

fn parse_flag(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off" | ""
    )
}

/// Reads the peer address before the accepted stream is moved into a task.
fn peer_ip(stream: &TcpStream) -> IpAddr {
    stream
        .peer_addr()
        .map(|addr| addr.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
}

fn websocket_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_MESSAGE_SIZE))
        .max_frame_size(Some(MAX_WS_MESSAGE_SIZE))
}

fn try_connection_permit(
    connections: &Arc<tokio::sync::Semaphore>,
) -> Option<tokio::sync::OwnedSemaphorePermit> {
    connections.clone().try_acquire_owned().ok()
}

#[derive(Clone)]
struct ClientTx {
    tx: mpsc::Sender<Arc<str>>,
    overloaded: watch::Sender<bool>,
}

impl ClientTx {
    fn send_raw(&self, text: Arc<str>) -> bool {
        match self.tx.try_send(text) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.overloaded.send_replace(true);
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }

    fn send(&self, message: ServerMessage) -> bool {
        let Ok(json) = serde_json::to_string(&message) else {
            return false;
        };
        self.send_raw(Arc::from(json))
    }
}

#[derive(Default)]
struct RelayInner {
    rooms: HashMap<String, Room>,
    clients: HashMap<String, ClientEntry>,
}

struct ClientEntry {
    name: String,
    server_id: Option<String>,
    is_private: bool,
    track: Option<SessionTrack>,
    playing: bool,
    room_code: Option<String>,
    tx: ClientTx,
}

/// A cover uploaded by a hush client. The bytes are kept in memory only so
/// Discord can fetch an unauthenticated image URL without ever seeing the
/// music server's credentials.
struct StoredCover {
    content_type: &'static str,
    bytes: Arc<[u8]>,
}

#[derive(Default)]
struct CoverCache {
    entries: HashMap<String, StoredCover>,
    order: VecDeque<String>,
    total_bytes: usize,
}

impl CoverCache {
    fn insert(&mut self, token: String, content_type: &'static str, bytes: Vec<u8>) {
        let size = bytes.len();
        while self.entries.len() >= MAX_COVERS
            || (self.total_bytes.saturating_add(size) > MAX_COVER_CACHE_BYTES
                && !self.entries.is_empty())
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes.len());
            }
        }
        if let Some(previous) = self.entries.insert(
            token.clone(),
            StoredCover {
                content_type,
                bytes: Arc::from(bytes),
            },
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(previous.bytes.len());
        }
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.order.push_back(token);
    }

    fn get(&self, token: &str) -> Option<(&'static str, Arc<[u8]>)> {
        self.entries
            .get(token)
            .map(|cover| (cover.content_type, Arc::clone(&cover.bytes)))
    }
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
    tx: ClientTx,
}

struct Room {
    host_id: String,
    order: Vec<String>,
    members: HashMap<String, MemberEntry>,
    last_state: Option<SessionState>,
    guest_queue_enabled: bool,
    reactions_enabled: bool,
    is_private: bool,
    server_id: Option<String>,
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
        let Ok(json) = serde_json::to_string(message) else {
            return;
        };
        let text: Arc<str> = Arc::from(json);
        for (id, member) in &self.members {
            if Some(id.as_str()) == except {
                continue;
            }
            let _ = member.tx.send_raw(Arc::clone(&text));
        }
    }

    fn send_to(&self, id: &str, message: &ServerMessage) {
        if let Some(member) = self.members.get(id) {
            let Ok(json) = serde_json::to_string(message) else {
                return;
            };
            let _ = member.tx.send_raw(Arc::from(json));
        }
    }
}

impl RelayInner {
    fn leave_room(&mut self, id: &str) {
        let code = self.clients.get_mut(id).and_then(|c| c.room_code.take());
        let Some(code) = code else {
            return;
        };

        let mut remove_room = false;
        if let Some(room) = self.rooms.get_mut(&code) {
            room.members.remove(id);
            room.order.retain(|member| member != id);

            if room.members.is_empty() {
                remove_room = true;
            } else {
                room.broadcast(None, &ServerMessage::MemberLeft { id: id.to_string() });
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
            self.rooms.remove(&code);
            eprintln!("[hush-sync] room {code} closed");
        }
    }

    fn public_listeners(&self, server_id: Option<&str>) -> Vec<PublicListener> {
        let mut out: Vec<PublicListener> = Vec::new();

        // 1. Public multi-person (or explicitly created) rooms on this server.
        for (code, room) in &self.rooms {
            if room.members.is_empty() || room.is_private {
                continue;
            }
            if let Some(filter) = server_id {
                if room.server_id.as_deref() != Some(filter) {
                    continue;
                }
            }
            let host_name = room
                .members
                .get(&room.host_id)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| "Listener".to_string());
            let (track, playing) = match &room.last_state {
                Some(state) => (state.track.clone(), state.playing),
                None => self
                    .clients
                    .get(&room.host_id)
                    .map(|c| (c.track.clone(), c.playing))
                    .unwrap_or((None, false)),
            };
            out.push(PublicListener {
                id: room.host_id.clone(),
                name: host_name,
                track,
                playing,
                room_code: Some(code.clone()),
                member_count: room.members.len(),
            });
        }

        // 2. Solo connected listeners who are not in a room and not in a private session.
        for (id, client) in &self.clients {
            if client.room_code.is_some() || client.is_private {
                continue;
            }
            if let Some(filter) = server_id {
                if client.server_id.as_deref() != Some(filter) {
                    continue;
                }
            }
            out.push(PublicListener {
                id: id.clone(),
                name: client.name.clone(),
                track: client.track.clone(),
                playing: client.playing,
                room_code: None,
                member_count: 1,
            });
        }

        out.sort_by(|a, b| {
            b.playing
                .cmp(&a.playing)
                .then(b.member_count.cmp(&a.member_count))
                .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }
}

fn query_param<'a>(path: &'a str, key: &str) -> Option<&'a str> {
    let query = path.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == key && !v.is_empty() {
            Some(v)
        } else {
            None
        }
    })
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
    if args.iter().any(|a| a == "--generate-token") {
        let mut bytes = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut bytes);
        for b in bytes {
            print!("{b:02x}");
        }
        println!();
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
    let state: RelayState = Arc::new(RwLock::new(RelayInner::default()));
    let covers: CoverStore = Arc::new(StdMutex::new(CoverCache::default()));
    let connections = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    let (restart_tx, mut restart_rx) = watch::channel(false);
    let ctx = Arc::new(RelayCtx::from_env());

    if !ctx.directory_enabled {
        eprintln!("[hush-sync] public directory disabled (HUSH_SYNC_PUBLIC_DIRECTORY)");
    }
    if ctx.auth_token.is_some() {
        eprintln!("[hush-sync] bearer token auth enabled (HUSH_SYNC_TOKEN)");
    } else {
        eprintln!(
            "[hush-sync] WARNING: running without HUSH_SYNC_TOKEN; all endpoints are unauthenticated"
        );
    }

    if update_cfg.enabled {
        eprintln!(
            "[hush-sync] auto-update enabled (repo: {}, interval: {}s)",
            update_cfg.repo,
            update_cfg.interval.as_secs()
        );
        let update_state = state.clone();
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
                            let active_rooms = update_state
                                .read()
                                .unwrap_or_else(|e| e.into_inner())
                                .rooms
                                .len();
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
                        let Some(permit) = try_connection_permit(&connections) else {
                            drop(stream);
                            continue;
                        };
                        let state = state.clone();
                        let covers = covers.clone();
                        let ctx = ctx.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            handle_connection(stream, state, covers, ctx).await;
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
        if buf.len() > MAX_HEADER_BYTES {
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

async fn write_unauthorized(stream: &mut TcpStream) {
    let body = b"unauthorized";
    let head = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nWWW-Authenticate: Bearer realm=\"hush-sync\"\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}

async fn write_cover_response(
    stream: &mut TcpStream,
    content_type: &str,
    body: &[u8],
    include_body: bool,
) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nContent-Length: {}\r\nCache-Control: public, max-age=86400\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    if include_body {
        let _ = stream.write_all(body).await;
    }
    let _ = stream.shutdown().await;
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

async fn handle_rooms_http(mut stream: TcpStream, state: RelayState, method: &str, path: &str) {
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

    let server_filter = query_param(path, "server_id");
    let list: Vec<PublicRoom> = {
        let guard = state.read().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<PublicRoom> = guard
            .rooms
            .iter()
            .filter(|(_, room)| {
                !room.members.is_empty()
                    && !room.is_private
                    && server_filter
                        .map(|f| room.server_id.as_deref() == Some(f))
                        .unwrap_or(true)
            })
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

async fn handle_listeners_http(mut stream: TcpStream, state: RelayState, method: &str, path: &str) {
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

    let server_filter = query_param(path, "server_id");
    let list = {
        let guard = state.read().unwrap_or_else(|e| e.into_inner());
        guard.public_listeners(server_filter)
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
            if header_value(head, "transfer-encoding").is_some()
                || header_count(head, "content-length") != 1
            {
                write_http_response_with_cache(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    "no-store",
                    b"bad framing",
                    true,
                )
                .await;
                return;
            }
            let length = header_value(head, "content-length")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            if length == 0 || length > 8 * 1024 * 1024 {
                write_http_response_with_cache(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    "no-store",
                    b"bad size",
                    true,
                )
                .await;
                return;
            }

            let body_start = head_len.min(buffered.len());
            let initial_slice = &buffered[body_start..];
            let initial_len = initial_slice.len().min(length);
            let mut body = Vec::with_capacity(length);
            body.extend_from_slice(&initial_slice[..initial_len]);

            let read_ok = if body.len() < length {
                let mut chunk = vec![0u8; (length - body.len()).min(64 * 1024)];
                tokio::time::timeout(COVER_BODY_TIMEOUT, async {
                    while body.len() < length {
                        let max_read = (length - body.len()).min(chunk.len());
                        match stream.read(&mut chunk[..max_read]).await {
                            Ok(0) => break,
                            Ok(read) => body.extend_from_slice(&chunk[..read]),
                            Err(_) => break,
                        }
                    }
                })
                .await
                .is_ok()
            } else {
                true
            };
            if !read_ok || body.len() != length {
                write_http_response_with_cache(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    "no-store",
                    b"incomplete body",
                    true,
                )
                .await;
                return;
            }

            let Some(content_type) = sniff_image_content_type(&body) else {
                write_http_response_with_cache(
                    &mut stream,
                    "415 Unsupported Media Type",
                    "text/plain",
                    "no-store",
                    b"unsupported image type",
                    true,
                )
                .await;
                return;
            };
            let token = format!("{:032x}", rand::random::<u128>());
            {
                let mut store = covers.lock().unwrap_or_else(|e| e.into_inner());
                store.insert(token.clone(), content_type, body);
            }
            let payload = format!("{{\"token\":\"{token}\"}}");
            write_http_response_with_cache(
                &mut stream,
                "201 Created",
                "application/json",
                "no-store",
                payload.as_bytes(),
                true,
            )
            .await;
        }
        "GET" | "HEAD" => {
            let token = path.rsplit('/').next().unwrap_or_default();
            if !is_valid_cover_token(token) {
                write_http_response_with_cache(
                    &mut stream,
                    "404 Not Found",
                    "text/plain",
                    "no-store",
                    b"not found",
                    method == "GET",
                )
                .await;
                return;
            }
            let cover = {
                let store = covers.lock().unwrap_or_else(|e| e.into_inner());
                store.get(token)
            };
            let Some((content_type, bytes)) = cover else {
                write_http_response_with_cache(
                    &mut stream,
                    "404 Not Found",
                    "text/plain",
                    "no-store",
                    b"not found",
                    method == "GET",
                )
                .await;
                return;
            };
            write_cover_response(&mut stream, content_type, &bytes, method == "GET").await;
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

async fn handle_connection(
    stream: TcpStream,
    state: RelayState,
    covers: CoverStore,
    ctx: Arc<RelayCtx>,
) {
    let peer = peer_ip(&stream);
    let Some(_ip_permit) = ctx.try_acquire_ip(peer) else {
        drop(stream);
        return;
    };
    let (head, head_len, buffered, mut stream) =
        match tokio::time::timeout(CONNECTION_HEADER_TIMEOUT, read_request_head(stream)).await {
            Err(_) => {
                eprintln!("[hush-sync] request header timed out");
                return;
            }
            Ok(Ok(parts)) => parts,
            Ok(Err(err)) => {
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
        if method == "POST" {
            if !ctx.is_authorized(&head, method, path) {
                write_unauthorized(&mut stream).await;
                return;
            }
            if !ctx.limiter.allow(peer, COVER_BURST, COVER_REFILL_PER_SEC) {
                write_http_response_with_cache(
                    &mut stream,
                    "429 Too Many Requests",
                    "text/plain",
                    "no-store",
                    b"too many cover uploads",
                    true,
                )
                .await;
                return;
            }
        }
        handle_cover_http(stream, covers, method, path, &head, head_len, &buffered).await;
        return;
    }

    let clean_path = path.split('?').next().unwrap_or(path);
    if clean_path == "/rooms" || clean_path.ends_with("/rooms") {
        if !ctx.directory_enabled {
            write_http_response_with_cache(
                &mut stream,
                "404 Not Found",
                "text/plain",
                "no-store",
                b"not found",
                true,
            )
            .await;
            return;
        }
        if !ctx.is_authorized(&head, method, path) {
            write_unauthorized(&mut stream).await;
            return;
        }
        if !ctx
            .limiter
            .allow(peer, DIRECTORY_BURST, DIRECTORY_REFILL_PER_SEC)
        {
            write_http_response_with_cache(
                &mut stream,
                "429 Too Many Requests",
                "text/plain",
                "no-store",
                b"too many requests",
                true,
            )
            .await;
            return;
        }
        handle_rooms_http(stream, state, method, path).await;
        return;
    }

    if clean_path == "/listeners" || clean_path.ends_with("/listeners") {
        if !ctx.directory_enabled {
            write_http_response_with_cache(
                &mut stream,
                "404 Not Found",
                "text/plain",
                "no-store",
                b"not found",
                true,
            )
            .await;
            return;
        }
        if !ctx.is_authorized(&head, method, path) {
            write_unauthorized(&mut stream).await;
            return;
        }
        if !ctx
            .limiter
            .allow(peer, DIRECTORY_BURST, DIRECTORY_REFILL_PER_SEC)
        {
            write_http_response_with_cache(
                &mut stream,
                "429 Too Many Requests",
                "text/plain",
                "no-store",
                b"too many requests",
                true,
            )
            .await;
            return;
        }
        handle_listeners_http(stream, state, method, path).await;
        return;
    }

    if clean_path == "/health" || clean_path.ends_with("/health") {
        let body = if ctx.auth_token.is_some() && !ctx.is_authorized(&head, method, path) {
            "{\"ok\":true}".to_string()
        } else {
            let (rooms, listeners) = {
                let guard = state.read().unwrap_or_else(|e| e.into_inner());
                (guard.rooms.len(), guard.clients.len())
            };
            format!(
                "{{\"version\":\"{}\",\"rooms\":{rooms},\"listeners\":{listeners}}}",
                env!("CARGO_PKG_VERSION")
            )
        };
        let mut stream = stream;
        write_http_response_with_cache(
            &mut stream,
            "200 OK",
            "application/json",
            "no-store",
            body.as_bytes(),
            method == "GET",
        )
        .await;
        return;
    }

    if !ctx.is_authorized(&head, method, path) {
        write_unauthorized(&mut stream).await;
        return;
    }

    let stream = PrefixedStream {
        prefix: std::io::Cursor::new(buffered),
        inner: stream,
    };
    let ws =
        match tokio_tungstenite::accept_async_with_config(stream, Some(websocket_config())).await {
            Ok(ws) => ws,
            Err(err) => {
                eprintln!("[hush-sync] handshake failed: {err}");
                return;
            }
        };

    let (mut sink, mut source) = ws.split();
    let (tx, mut rx) = mpsc::channel::<Arc<str>>(OUTGOING_QUEUE_CAPACITY);
    let (overloaded_tx, mut overloaded_rx) = watch::channel(false);
    let client_tx = ClientTx {
        tx,
        overloaded: overloaded_tx,
    };
    let writer = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            match tokio::time::timeout(
                std::time::Duration::from_secs(10),
                sink.send(Message::Text(text.as_ref().into())),
            )
            .await
            {
                Ok(Ok(())) => {}
                _ => break,
            }
        }
    });

    let id = format!("{:016x}", rand::random::<u64>());
    let _ = client_tx.send(ServerMessage::Welcome { id: id.clone() });

    let mut name = "Listener".to_string();
    let mut greeted = false;
    {
        let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
        guard.clients.insert(
            id.clone(),
            ClientEntry {
                name: name.clone(),
                server_id: None,
                is_private: true,
                track: None,
                playing: false,
                room_code: None,
                tx: client_tx.clone(),
            },
        );
    }

    loop {
        let next_frame = tokio::select! {
            changed = overloaded_rx.changed() => {
                if changed.is_err() || *overloaded_rx.borrow() {
                    eprintln!("[hush-sync] disconnecting slow client {id}");
                    break;
                }
                continue;
            }
            frame = tokio::time::timeout(WS_IDLE_TIMEOUT, source.next()) => {
                match frame {
                    Ok(frame) => frame,
                    Err(_) => {
                        eprintln!("[hush-sync] disconnecting idle client {id}");
                        break;
                    }
                }
            }
        };
        let Some(frame) = next_frame else {
            break;
        };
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
                let _ = client_tx.send(ServerMessage::Error {
                    message: "invalid message".into(),
                });
                continue;
            }
        };

        match message {
            ClientMessage::Hello {
                name: requested,
                protocol,
                server_id,
                is_private,
            } => {
                if protocol != PROTOCOL_VERSION {
                    let _ = client_tx.send(ServerMessage::Error {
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
                let clean_server = server_id
                    .map(|s| s.trim().chars().take(64).collect::<String>())
                    .filter(|s| !s.is_empty());
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                let active_room = guard.clients.get_mut(&id).and_then(|client| {
                    client.name = name.clone();
                    client.server_id = clean_server;
                    client.is_private = is_private;
                    client.room_code.clone()
                });
                if let Some(code) = active_room {
                    if let Some(room) = guard.rooms.get_mut(&code) {
                        if let Some(member) = room.members.get_mut(&id) {
                            member.name = name.clone();
                        }
                    }
                }
                greeted = true;
            }
            ClientMessage::Presence {
                is_private,
                track,
                playing,
            } => {
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                if let Some(client) = guard.clients.get_mut(&id) {
                    client.is_private = is_private;
                    client.track = track;
                    client.playing = playing;
                }
            }
            ClientMessage::Create { is_private } => {
                if !greeted {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "send hello before creating a session".into(),
                    });
                    continue;
                }
                if !ctx.limiter.allow(peer, JOIN_BURST, JOIN_REFILL_PER_SEC) {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "too many room requests; try again shortly".into(),
                    });
                    continue;
                }
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                if guard
                    .clients
                    .get(&id)
                    .and_then(|c| c.room_code.as_ref())
                    .is_some()
                {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "already in a session".into(),
                    });
                    continue;
                }

                let server_id = guard.clients.get(&id).and_then(|c| c.server_id.clone());
                let code = generate_code(&guard.rooms);
                let mut room = Room {
                    host_id: id.clone(),
                    order: vec![id.clone()],
                    members: HashMap::new(),
                    last_state: None,
                    guest_queue_enabled: true,
                    reactions_enabled: true,
                    is_private,
                    server_id,
                };
                room.members.insert(
                    id.clone(),
                    MemberEntry {
                        name: name.clone(),
                        tx: client_tx.clone(),
                    },
                );
                let members = room.member_list();
                let guest_queue_enabled = room.guest_queue_enabled;
                let reactions_enabled = room.reactions_enabled;
                guard.rooms.insert(code.clone(), room);
                if let Some(client) = guard.clients.get_mut(&id) {
                    client.room_code = Some(code.clone());
                }
                drop(guard);

                let _ = client_tx.send(ServerMessage::Created { code: code.clone() });
                let _ = client_tx.send(ServerMessage::Joined {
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
                if !greeted {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "send hello before joining a session".into(),
                    });
                    continue;
                }
                if !ctx.limiter.allow(peer, JOIN_BURST, JOIN_REFILL_PER_SEC) {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "too many join attempts; try again shortly".into(),
                    });
                    continue;
                }
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                if guard
                    .clients
                    .get(&id)
                    .and_then(|c| c.room_code.as_ref())
                    .is_some()
                {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "already in a session".into(),
                    });
                    continue;
                }

                let Some(room) = guard.rooms.get_mut(&code) else {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "session not found".into(),
                    });
                    continue;
                };
                if room.members.len() >= MAX_MEMBERS {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "session is full".into(),
                    });
                    continue;
                }

                room.order.push(id.clone());
                room.members.insert(
                    id.clone(),
                    MemberEntry {
                        name: name.clone(),
                        tx: client_tx.clone(),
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
                if let Some(client) = guard.clients.get_mut(&id) {
                    client.room_code = Some(code.clone());
                }
                drop(guard);

                let _ = client_tx.send(ServerMessage::Joined {
                    code: code.clone(),
                    host_id,
                    members,
                    guest_queue_enabled,
                    reactions_enabled,
                    is_private,
                });
                if let Some(state) = last_state {
                    let _ = client_tx.send(ServerMessage::State { state });
                }
                eprintln!("[hush-sync] {name} joined room {code}");
            }
            ClientMessage::JoinUser { target_id } => {
                if !greeted {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "send hello before joining a session".into(),
                    });
                    continue;
                }
                if !ctx.limiter.allow(peer, JOIN_BURST, JOIN_REFILL_PER_SEC) {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "too many join attempts; try again shortly".into(),
                    });
                    continue;
                }
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                if target_id == id {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "cannot join your own session".into(),
                    });
                    continue;
                }
                if guard
                    .clients
                    .get(&id)
                    .and_then(|c| c.room_code.as_ref())
                    .is_some()
                {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "already in a session".into(),
                    });
                    continue;
                }

                let my_server = guard.clients.get(&id).and_then(|c| c.server_id.clone());
                let Some((target_name, target_server, target_private, target_room, target_tx)) =
                    guard.clients.get(&target_id).map(|c| {
                        (
                            c.name.clone(),
                            c.server_id.clone(),
                            c.is_private,
                            c.room_code.clone(),
                            c.tx.clone(),
                        )
                    })
                else {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "listener is no longer online".into(),
                    });
                    continue;
                };

                if my_server != target_server {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "listener is on a different server".into(),
                    });
                    continue;
                }

                if let Some(existing_code) = target_room {
                    let Some(room) = guard.rooms.get_mut(&existing_code) else {
                        let _ = client_tx.send(ServerMessage::Error {
                            message: "session not found".into(),
                        });
                        continue;
                    };
                    if room.is_private {
                        let _ = client_tx.send(ServerMessage::Error {
                            message: "that session is private".into(),
                        });
                        continue;
                    }
                    if room.members.len() >= MAX_MEMBERS {
                        let _ = client_tx.send(ServerMessage::Error {
                            message: "session is full".into(),
                        });
                        continue;
                    }
                    room.order.push(id.clone());
                    room.members.insert(
                        id.clone(),
                        MemberEntry {
                            name: name.clone(),
                            tx: client_tx.clone(),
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
                    if let Some(client) = guard.clients.get_mut(&id) {
                        client.room_code = Some(existing_code.clone());
                    }
                    drop(guard);

                    let _ = client_tx.send(ServerMessage::Joined {
                        code: existing_code.clone(),
                        host_id,
                        members,
                        guest_queue_enabled,
                        reactions_enabled,
                        is_private,
                    });
                    if let Some(state) = last_state {
                        let _ = client_tx.send(ServerMessage::State { state });
                    }
                    eprintln!("[hush-sync] {name} joined {target_name}'s room {existing_code}");
                } else {
                    if target_private {
                        let _ = client_tx.send(ServerMessage::Error {
                            message: "that listener is in a private session".into(),
                        });
                        continue;
                    }
                    let code = generate_code(&guard.rooms);
                    let mut room = Room {
                        host_id: target_id.clone(),
                        order: vec![target_id.clone(), id.clone()],
                        members: HashMap::new(),
                        last_state: None,
                        guest_queue_enabled: true,
                        reactions_enabled: true,
                        is_private: false,
                        server_id: target_server.or(my_server),
                    };
                    room.members.insert(
                        target_id.clone(),
                        MemberEntry {
                            name: target_name.clone(),
                            tx: target_tx.clone(),
                        },
                    );
                    room.members.insert(
                        id.clone(),
                        MemberEntry {
                            name: name.clone(),
                            tx: client_tx.clone(),
                        },
                    );
                    let members = room.member_list();
                    let guest_queue_enabled = room.guest_queue_enabled;
                    let reactions_enabled = room.reactions_enabled;
                    guard.rooms.insert(code.clone(), room);
                    if let Some(client) = guard.clients.get_mut(&target_id) {
                        client.room_code = Some(code.clone());
                    }
                    if let Some(client) = guard.clients.get_mut(&id) {
                        client.room_code = Some(code.clone());
                    }
                    drop(guard);

                    let _ = target_tx.send(ServerMessage::Joined {
                        code: code.clone(),
                        host_id: target_id.clone(),
                        members: members.clone(),
                        guest_queue_enabled,
                        reactions_enabled,
                        is_private: false,
                    });
                    let _ = client_tx.send(ServerMessage::Joined {
                        code: code.clone(),
                        host_id: target_id,
                        members,
                        guest_queue_enabled,
                        reactions_enabled,
                        is_private: false,
                    });
                    eprintln!("[hush-sync] {name} joined {target_name} (auto-created room {code})");
                }
            }
            ClientMessage::State {
                state: playback_state,
            } => {
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.clone()) else {
                    continue;
                };
                if let Some(client) = guard.clients.get_mut(&id) {
                    client.track = playback_state.track.clone();
                    client.playing = playback_state.playing;
                }
                let Some(room) = guard.rooms.get_mut(&code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "only the host can update playback".into(),
                    });
                    continue;
                }
                room.last_state = Some(playback_state.clone());
                room.broadcast(
                    Some(&id),
                    &ServerMessage::State {
                        state: playback_state,
                    },
                );
            }
            ClientMessage::SyncReq { nonce, t0 } => {
                let guard = state.read().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.as_ref()) else {
                    continue;
                };
                let Some(room) = guard.rooms.get(code) else {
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
                let guard = state.read().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.as_ref()) else {
                    continue;
                };
                let Some(room) = guard.rooms.get(code) else {
                    continue;
                };
                if room.host_id != id {
                    continue;
                }
                room.send_to(&to, &ServerMessage::SyncResp { nonce, t1, t2 });
            }
            ClientMessage::QueueAdd { track, play_next } => {
                let guard = state.read().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.as_ref()) else {
                    continue;
                };
                let Some(room) = guard.rooms.get(code) else {
                    continue;
                };
                if !room.guest_queue_enabled && room.host_id != id {
                    let _ = client_tx.send(ServerMessage::Error {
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
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.clone()) else {
                    continue;
                };
                let Some(room) = guard.rooms.get_mut(&code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "only the host can change Jam settings".into(),
                    });
                    continue;
                }
                room.guest_queue_enabled = enabled;
                room.broadcast(None, &ServerMessage::GuestQueueChanged { enabled });
            }
            ClientMessage::SetReactionsEnabled { enabled } => {
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.clone()) else {
                    continue;
                };
                let Some(room) = guard.rooms.get_mut(&code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "only the host can change Jam settings".into(),
                    });
                    continue;
                }
                room.reactions_enabled = enabled;
                room.broadcast(None, &ServerMessage::ReactionsEnabledChanged { enabled });
            }
            ClientMessage::SetPrivate { is_private } => {
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.clone()) else {
                    continue;
                };
                let Some(room) = guard.rooms.get_mut(&code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = client_tx.send(ServerMessage::Error {
                        message: "only the host can change Jam settings".into(),
                    });
                    continue;
                }
                room.is_private = is_private;
                room.broadcast(None, &ServerMessage::PrivateChanged { is_private });
            }
            ClientMessage::Kick { id: target_id } => {
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.clone()) else {
                    continue;
                };
                let mut kicked = false;
                if let Some(room) = guard.rooms.get_mut(&code) {
                    if room.host_id != id {
                        let _ = client_tx.send(ServerMessage::Error {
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
                        room.broadcast(
                            None,
                            &ServerMessage::MemberLeft {
                                id: target_id.clone(),
                            },
                        );
                        kicked = true;
                    }
                }
                if kicked {
                    if let Some(client) = guard.clients.get_mut(&target_id) {
                        client.room_code = None;
                    }
                }
            }
            ClientMessage::TransferHost { to } => {
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.clone()) else {
                    continue;
                };
                let Some(room) = guard.rooms.get_mut(&code) else {
                    continue;
                };
                if room.host_id != id {
                    let _ = client_tx.send(ServerMessage::Error {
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
                let guard = state.read().unwrap_or_else(|e| e.into_inner());
                let Some(code) = guard.clients.get(&id).and_then(|c| c.room_code.as_ref()) else {
                    continue;
                };
                let Some(room) = guard.rooms.get(code) else {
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
            ClientMessage::Leave => {
                let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
                guard.leave_room(&id);
            }
            ClientMessage::Heartbeat => {}
        }
    }

    {
        let mut guard = state.write().unwrap_or_else(|e| e.into_inner());
        guard.leave_room(&id);
        guard.clients.remove(&id);
    }

    drop(client_tx);
    let _ = writer.await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_client_tx() -> ClientTx {
        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        let (overloaded, _receiver) = watch::channel(false);
        ClientTx { tx, overloaded }
    }

    #[test]
    fn websocket_payload_and_connection_limits_are_enforced() {
        let config = websocket_config();
        assert_eq!(config.max_message_size, Some(MAX_WS_MESSAGE_SIZE));
        assert_eq!(config.max_frame_size, Some(MAX_WS_MESSAGE_SIZE));

        let connections = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = try_connection_permit(&connections).expect("first connection is admitted");
        assert!(try_connection_permit(&connections).is_none());
        drop(permit);
        assert!(try_connection_permit(&connections).is_some());
    }

    #[test]
    fn slow_client_is_marked_for_disconnect_when_its_queue_fills() {
        let (tx, _rx) = mpsc::channel(1);
        let (overloaded, mut receiver) = watch::channel(false);
        let client = ClientTx { tx, overloaded };

        assert!(client.send(ServerMessage::Welcome { id: "first".into() }));
        assert!(!client.send(ServerMessage::Welcome {
            id: "second".into()
        }));
        assert!(receiver.has_changed().unwrap());
        assert!(*receiver.borrow_and_update());
    }

    #[tokio::test]
    async fn websocket_rejects_oversized_client_messages() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let state = Arc::new(RwLock::new(RelayInner::default()));
        let covers = Arc::new(StdMutex::new(CoverCache::default()));
        let ctx = Arc::new(RelayCtx {
            limiter: RateLimiter::default(),
            directory_enabled: true,
            auth_token: None,
            per_ip: StdMutex::new(HashMap::new()),
        });
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_connection(stream, state, covers, ctx).await;
        });

        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
            .await
            .unwrap();
        let welcome = tokio::time::timeout(std::time::Duration::from_secs(2), client.next())
            .await
            .unwrap();
        assert!(matches!(welcome, Some(Ok(Message::Text(_)))));

        let oversized = "x".repeat(MAX_WS_MESSAGE_SIZE + 1);
        let _ = client.send(Message::Text(oversized.into())).await;
        let disconnected = tokio::time::timeout(std::time::Duration::from_secs(2), client.next())
            .await
            .expect("oversized payload is rejected promptly");
        assert!(matches!(
            disconnected,
            None | Some(Err(_)) | Some(Ok(Message::Close(_)))
        ));
        server.await.unwrap();
    }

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
    fn header_lookup_is_case_insensitive() {
        let head = "GET / HTTP/1.1\r\nContent-Type: image/png\r\nContent-Length: 4\r\n\r\n";
        assert_eq!(header_value(head, "content-type"), Some("image/png"));
        assert_eq!(header_value(head, "Content-Length"), Some("4"));
        assert_eq!(header_value(head, "missing"), None);
    }

    #[test]
    fn public_listeners_scopes_by_server_and_excludes_private() {
        let mut inner = RelayInner::default();
        let tx1 = test_client_tx();
        let tx2 = test_client_tx();
        let tx3 = test_client_tx();

        inner.clients.insert(
            "a".into(),
            ClientEntry {
                name: "Alice".into(),
                server_id: Some("srv1".into()),
                is_private: false,
                track: None,
                playing: true,
                room_code: None,
                tx: tx1,
            },
        );
        inner.clients.insert(
            "b".into(),
            ClientEntry {
                name: "Bob".into(),
                server_id: Some("srv1".into()),
                is_private: true,
                track: None,
                playing: true,
                room_code: None,
                tx: tx2,
            },
        );
        inner.clients.insert(
            "c".into(),
            ClientEntry {
                name: "Carol".into(),
                server_id: Some("srv2".into()),
                is_private: false,
                track: None,
                playing: true,
                room_code: None,
                tx: tx3,
            },
        );

        let srv1 = inner.public_listeners(Some("srv1"));
        assert_eq!(srv1.len(), 1);
        assert_eq!(srv1[0].id, "a");
        assert_eq!(srv1[0].room_code, None);
        assert_eq!(srv1[0].member_count, 1);

        let srv2 = inner.public_listeners(Some("srv2"));
        assert_eq!(srv2.len(), 1);
        assert_eq!(srv2[0].id, "c");
    }

    #[test]
    fn query_param_extracts_server_id() {
        assert_eq!(
            query_param("/listeners?server_id=abc123&foo=bar", "server_id"),
            Some("abc123")
        );
        assert_eq!(query_param("/listeners", "server_id"), None);
    }

    #[test]
    fn rate_limiter_allows_a_burst_then_throttles_per_ip() {
        let limiter = RateLimiter::default();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        for _ in 0..JOIN_BURST as usize {
            assert!(limiter.allow(ip, JOIN_BURST, JOIN_REFILL_PER_SEC));
        }
        assert!(!limiter.allow(ip, JOIN_BURST, JOIN_REFILL_PER_SEC));
        assert!(!limiter.allow(ip, JOIN_BURST, JOIN_REFILL_PER_SEC));

        // A different address keeps its own budget.
        let other: IpAddr = "203.0.113.8".parse().unwrap();
        assert!(limiter.allow(other, JOIN_BURST, JOIN_REFILL_PER_SEC));
    }

    #[test]
    fn parse_flag_accepts_common_spellings() {
        for on in ["1", "true", "TRUE", "yes", "on", " enabled "] {
            assert!(parse_flag(on), "{on} should be truthy");
        }
        for off in ["0", "false", "no", "off", "", "  "] {
            assert!(!parse_flag(off), "{off:?} should be falsy");
        }
    }

    #[tokio::test]
    async fn public_directory_can_be_disabled() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let ctx = Arc::new(RelayCtx {
            limiter: RateLimiter::default(),
            directory_enabled: false,
            auth_token: None,
            per_ip: StdMutex::new(HashMap::new()),
        });
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_connection(
                stream,
                Arc::new(RwLock::new(RelayInner::default())),
                Arc::new(StdMutex::new(CoverCache::default())),
                ctx,
            )
            .await;
        });

        let mut client = TcpStream::connect(address).await.unwrap();
        client
            .write_all(b"GET /rooms HTTP/1.1\r\nHost: relay\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.read_to_end(&mut response),
        )
        .await;
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 404"), "{text}");
        server.await.unwrap();
    }

    fn test_ctx_with_token(token: Option<&str>) -> Arc<RelayCtx> {
        Arc::new(RelayCtx {
            limiter: RateLimiter::default(),
            directory_enabled: true,
            auth_token: token.map(str::to_string),
            per_ip: StdMutex::new(HashMap::new()),
        })
    }

    #[test]
    fn constant_time_eq_checks_content_and_length() {
        assert!(ct_eq(b"secret", b"secret"));
        assert!(!ct_eq(b"secret", b"secreu"));
        assert!(!ct_eq(b"secret", b"secret!"));
        assert!(!ct_eq(b"", b"a"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn bearer_extraction_is_case_insensitive() {
        let head = "GET / HTTP/1.1\r\nAuthorization: bearer my-token\r\n\r\n";
        assert_eq!(extract_bearer(head), Some("my-token"));
        assert_eq!(
            extract_bearer("GET / HTTP/1.1\r\nAuthorization: Basic abc\r\n\r\n"),
            None
        );
        assert_eq!(
            extract_bearer("GET / HTTP/1.1\r\nAuthorization: Bearer   \r\n\r\n"),
            None
        );
    }

    #[test]
    fn cover_token_and_magic_byte_validation() {
        assert!(is_valid_cover_token("0123456789abcdef0123456789abcdef"));
        assert!(!is_valid_cover_token("0123456789ABCDEF0123456789abcdef"));
        assert!(!is_valid_cover_token("short"));
        assert_eq!(
            sniff_image_content_type(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some("image/jpeg")
        );
        assert_eq!(
            sniff_image_content_type(b"\x89PNG\r\n\x1a\nrest"),
            Some("image/png")
        );
        assert_eq!(
            sniff_image_content_type(b"RIFF\x10\0\0\0WEBPVP8 "),
            Some("image/webp")
        );
        assert_eq!(sniff_image_content_type(b"GIF89a..."), Some("image/gif"));
        assert_eq!(sniff_image_content_type(b"<html>"), None);
        assert_eq!(sniff_image_content_type(b"<svg>"), None);
    }

    #[test]
    fn per_ip_limit_is_enforced_and_released() {
        let ctx = test_ctx_with_token(None);
        let ip: IpAddr = "198.51.100.1".parse().unwrap();
        let other: IpAddr = "198.51.100.2".parse().unwrap();
        let mut permits = Vec::new();
        for _ in 0..MAX_CONNECTIONS_PER_IP {
            permits.push(ctx.try_acquire_ip(ip).expect("within per-IP limit"));
        }
        assert!(ctx.try_acquire_ip(ip).is_none());
        assert!(ctx.try_acquire_ip(other).is_some());
        drop(permits);
        assert!(ctx.try_acquire_ip(ip).is_some());
    }

    #[test]
    fn rate_limiter_stays_bounded_under_unique_ips() {
        let limiter = RateLimiter::default();
        for i in 0..(MAX_RATE_LIMIT_BUCKETS as u32 + 50) {
            let ip = IpAddr::V4(Ipv4Addr::from(0x0A00_0000 + i));
            let _ = limiter.allow(ip, 1.0, 0.0);
        }
        let len = limiter.buckets.lock().unwrap().len();
        assert!(len <= MAX_RATE_LIMIT_BUCKETS, "buckets grew to {len}");
    }

    #[tokio::test]
    async fn auth_token_protects_endpoints_and_hides_health_details() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let ctx = test_ctx_with_token(Some("s3cr3t"));
        let state = Arc::new(RwLock::new(RelayInner::default()));
        let covers = Arc::new(StdMutex::new(CoverCache::default()));

        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (stream, _) = listener.accept().await.unwrap();
                handle_connection(stream, state.clone(), covers.clone(), ctx.clone()).await;
            }
        });

        async fn send_raw(addr: std::net::SocketAddr, req: &[u8]) -> String {
            let mut client = TcpStream::connect(addr).await.unwrap();
            client.write_all(req).await.unwrap();
            let mut response = Vec::new();
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                client.read_to_end(&mut response),
            )
            .await;
            String::from_utf8_lossy(&response).to_string()
        }

        // Unauthenticated /rooms -> 401
        let r1 = send_raw(address, b"GET /rooms HTTP/1.1\r\nHost: relay\r\n\r\n").await;
        assert!(r1.starts_with("HTTP/1.1 401"), "{r1}");

        // Wrong token POST /cover -> 401
        let r2 = send_raw(
            address,
            b"POST /cover HTTP/1.1\r\nHost: relay\r\nAuthorization: Bearer nope\r\nContent-Length: 4\r\n\r\ntest",
        )
        .await;
        assert!(r2.starts_with("HTTP/1.1 401"), "{r2}");

        // Unauthenticated /health -> minimal {"ok":true}
        let r3 = send_raw(address, b"GET /health HTTP/1.1\r\nHost: relay\r\n\r\n").await;
        assert!(r3.starts_with("HTTP/1.1 200"), "{r3}");
        assert!(r3.contains("{\"ok\":true}"), "{r3}");
        assert!(!r3.contains("rooms"), "{r3}");

        // Authorized POST /cover with non-image -> 415
        let r4 = send_raw(
            address,
            b"POST /cover HTTP/1.1\r\nHost: relay\r\nAuthorization: Bearer s3cr3t\r\nContent-Length: 4\r\n\r\ntest",
        )
        .await;
        assert!(r4.starts_with("HTTP/1.1 415"), "{r4}");

        server.await.unwrap();
    }

    #[test]
    fn hmac_auth_accepts_valid_and_rejects_expired_or_wrong_target() {
        let ctx = test_ctx_with_token(Some("s3cr3t"));
        let now = unix_timestamp_secs();
        let sig = sign_request("s3cr3t", now, "GET", "/rooms?server_id=abc");
        let valid_head = format!(
            "GET /rooms?server_id=abc HTTP/1.1\r\nHost: relay\r\nX-Hush-Timestamp: {now}\r\nX-Hush-Signature: {sig}\r\n\r\n"
        );
        assert!(ctx.is_authorized(&valid_head, "GET", "/rooms?server_id=abc"));
        // Wrong path or method must fail.
        assert!(!ctx.is_authorized(&valid_head, "GET", "/listeners"));
        assert!(!ctx.is_authorized(&valid_head, "POST", "/rooms"));

        // Expired timestamp must fail.
        let old_ts = now.saturating_sub(AUTH_MAX_SKEW_SECS + 5);
        let old_sig = sign_request("s3cr3t", old_ts, "GET", "/rooms");
        let expired_head = format!(
            "GET /rooms HTTP/1.1\r\nHost: relay\r\nX-Hush-Timestamp: {old_ts}\r\nX-Hush-Signature: {old_sig}\r\n\r\n"
        );
        assert!(!ctx.is_authorized(&expired_head, "GET", "/rooms"));

        // Duplicate signature headers must fail.
        let dup_head = format!(
            "GET /rooms HTTP/1.1\r\nHost: relay\r\nX-Hush-Timestamp: {now}\r\nX-Hush-Signature: {sig}\r\nX-Hush-Signature: {sig}\r\n\r\n"
        );
        assert!(!ctx.is_authorized(&dup_head, "GET", "/rooms"));
    }
}
