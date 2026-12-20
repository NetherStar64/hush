use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use hush_session_protocol::{
    ClientMessage, Member, ServerMessage, SessionState, SessionTrack, CODE_LEN, PROTOCOL_VERSION,
};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Listener};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;

use super::{server_id_for_url, SessionCommand, SessionRole, SessionSnapshot, SyncStatus};
use crate::config::{ConfigStore, Settings};
use crate::player::{Command, PlaybackStatus, PlayerHandle, PlayerSnapshot};

static CLOCK: OnceLock<Instant> = OnceLock::new();

fn now_secs() -> f64 {
    CLOCK.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn display_name(settings: &Settings) -> String {
    let name = settings.session_name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    let user = settings.username.trim();
    if !user.is_empty() {
        user.to_string()
    } else {
        "Listener".to_string()
    }
}

fn relay_url(settings: &Settings) -> String {
    let raw = settings.session_relay_url.trim();
    let url = if raw.is_empty() {
        "ws://127.0.0.1:8787"
    } else {
        raw
    };
    if let Some(rest) = url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if let Some(rest) = url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else {
        url.to_string()
    }
}

#[derive(Clone, Default)]
struct LocalPlayback {
    track: Option<SessionTrack>,
    position: f64,
    playing: bool,
    updated_at: f64,
}

enum ConnectionEvent {
    Connected(u64),
    Message(u64, ServerMessage),
    Closed(u64, String),
}

struct Controller {
    app: AppHandle,
    player: PlayerHandle,
    config: Arc<ConfigStore>,
    http: reqwest::Client,
    snapshot: Arc<Mutex<SessionSnapshot>>,
    local: Arc<Mutex<LocalPlayback>>,
    local_notify: Arc<Notify>,
    in_session: Arc<AtomicBool>,
    events_tx: UnboundedSender<ConnectionEvent>,

    connection: Option<UnboundedSender<ClientMessage>>,
    generation: u64,
    pending_role: Option<SessionRole>,
    my_id: Option<String>,
    name: String,
    role: SessionRole,
    code: Option<String>,
    host_id: Option<String>,
    members: Vec<Member>,
    connected: bool,
    guest_queue_enabled: bool,
    reactions_enabled: bool,
    is_private: bool,
    local_paused: bool,
    sync: SyncStatus,
    drift_ms: Option<f64>,
    error: Option<String>,

    offset: Option<f64>,
    sync_counter: u64,
    pending_sync: HashMap<u64, f64>,
    last_host_state: Option<SessionState>,
    last_state_sent: Instant,
    last_seek_at: Instant,
    settle_until: Instant,
    loading_track: Option<(String, Instant)>,

    // Always-on server presence state.
    active_relay_url: Option<String>,
    active_server_id: Option<String>,
    reconnect_at: Option<Instant>,
    reconnect_backoff_secs: u64,
    last_presence: Option<(bool, Option<String>, bool)>,
    /// Set when an older relay rejects `ClientMessage::Presence` with
    /// `"invalid message"` so we stop resending presence on every track change.
    presence_unsupported: bool,
}

pub async fn run(
    app: AppHandle,
    player: PlayerHandle,
    config: Arc<ConfigStore>,
    http: reqwest::Client,
    mut commands: UnboundedReceiver<SessionCommand>,
    snapshot: Arc<Mutex<SessionSnapshot>>,
) {
    let (events_tx, mut events_rx) = tokio::sync::mpsc::unbounded_channel();
    let local = Arc::new(Mutex::new(LocalPlayback::default()));
    let local_notify = Arc::new(Notify::new());
    let in_session = Arc::new(AtomicBool::new(false));

    install_listeners(
        &app,
        local.clone(),
        local_notify.clone(),
        in_session.clone(),
    );

    let settings = config.get();
    let mut controller = Controller {
        app,
        player,
        config,
        http,
        snapshot,
        local,
        local_notify: local_notify.clone(),
        in_session,
        events_tx,
        connection: None,
        generation: 0,
        pending_role: None,
        my_id: None,
        name: display_name(&settings),
        role: SessionRole::None,
        code: None,
        host_id: None,
        members: Vec::new(),
        connected: false,
        guest_queue_enabled: true,
        reactions_enabled: true,
        is_private: settings.session_private,
        local_paused: false,
        sync: SyncStatus::Idle,
        drift_ms: None,
        error: None,
        offset: None,
        sync_counter: 0,
        pending_sync: HashMap::new(),
        last_host_state: None,
        last_state_sent: Instant::now() - Duration::from_secs(1),
        last_seek_at: Instant::now() - Duration::from_secs(1),
        settle_until: Instant::now() - Duration::from_secs(1),
        loading_track: None,
        active_relay_url: None,
        active_server_id: None,
        reconnect_at: None,
        reconnect_backoff_secs: 3,
        last_presence: None,
        presence_unsupported: false,
    };
    controller.ensure_presence_connection();
    controller.publish();

    let mut host_tick = tokio::time::interval(Duration::from_millis(300));
    let mut drift_tick = tokio::time::interval(Duration::from_secs(1));
    let mut sync_tick = tokio::time::interval(Duration::from_secs(10));
    host_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    drift_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    sync_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            command = commands.recv() => {
                match command {
                    Some(SessionCommand::Create { is_private }) => controller.create(is_private),
                    Some(SessionCommand::Join { code }) => controller.join(code),
                    Some(SessionCommand::JoinUser { target_id }) => controller.join_user(target_id),
                    Some(SessionCommand::Leave) => controller.leave(),
                    Some(SessionCommand::RefreshConfig) => controller.refresh_config(),
                    Some(SessionCommand::QueueAdd { track, play_next }) => {
                        controller.queue_add(track, play_next);
                    }
                    Some(SessionCommand::SetGuestQueue { enabled }) => {
                        controller.set_guest_queue(enabled);
                    }
                    Some(SessionCommand::SetReactionsEnabled { enabled }) => {
                        controller.set_reactions_enabled(enabled);
                    }
                    Some(SessionCommand::SetPrivate { is_private }) => {
                        controller.set_private(is_private);
                    }
                    Some(SessionCommand::Kick { id }) => {
                        controller.kick(id);
                    }
                    Some(SessionCommand::TransferHost { to }) => {
                        controller.transfer_host(to);
                    }
                    Some(SessionCommand::React { emoji }) => {
                        controller.react(emoji);
                    }
                    Some(SessionCommand::SetLocalPaused { paused }) => {
                        controller.set_local_paused(paused);
                    }
                    None => break,
                }
            }
            event = events_rx.recv() => {
                if let Some(event) = event {
                    controller.handle_event(event);
                }
            }
            _ = local_notify.notified() => controller.on_local_change(),
            _ = host_tick.tick(), if controller.role == SessionRole::Host && controller.connected => {
                controller.on_host_tick();
            }
            _ = drift_tick.tick(), if controller.role == SessionRole::Guest && controller.connected => {
                controller.on_drift_tick();
            }
            _ = sync_tick.tick(), if controller.role == SessionRole::Guest && controller.connected => {
                controller.on_sync_tick();
            }
            _ = async {
                if let Some(when) = controller.reconnect_at {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(when)).await;
                }
            }, if controller.reconnect_at.is_some() && controller.connection.is_none() => {
                controller.on_reconnect_timer();
            }
        }
    }

    controller.leave();
}

impl Controller {
    fn hello_message(&self, settings: &Settings, is_private: bool) -> ClientMessage {
        ClientMessage::Hello {
            name: self.name.clone(),
            protocol: PROTOCOL_VERSION,
            server_id: server_id_for_url(&settings.server_url),
            is_private,
        }
    }

    fn current_presence_message(&self, is_private: bool) -> ClientMessage {
        let local = self
            .local
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        ClientMessage::Presence {
            is_private,
            track: local.track,
            playing: local.playing,
        }
    }

    fn ensure_presence_connection(&mut self) {
        let settings = self.config.get();
        let server_id = server_id_for_url(&settings.server_url);
        if server_id.is_none() {
            // Not configured for a music server yet: close any idle presence socket.
            if self.role == SessionRole::None && self.pending_role.is_none() {
                self.connection = None;
                self.connected = false;
                self.my_id = None;
                self.active_relay_url = None;
                self.active_server_id = None;
                self.reconnect_at = None;
            }
            return;
        }
        let url = relay_url(&settings);
        let name = display_name(&settings);
        let config_changed = self.active_relay_url.as_deref() != Some(url.as_str())
            || self.active_server_id != server_id
            || self.name != name;

        self.name = name;
        if self.role == SessionRole::None {
            self.is_private = settings.session_private;
        }

        if self.connection.is_some() && !config_changed {
            if self.connected && self.role == SessionRole::None {
                self.send_presence(true);
            }
            return;
        }

        // Only recycle an existing socket if we're not actively in a session.
        if self.role != SessionRole::None || self.pending_role.is_some() {
            return;
        }

        self.active_relay_url = Some(url.clone());
        self.active_server_id = server_id;
        self.reconnect_at = None;
        self.last_presence = None;
        self.presence_unsupported = false;
        let hello = self.hello_message(&settings, self.is_private);
        let presence = self.current_presence_message(self.is_private);
        self.start_connection(url, vec![hello, presence]);
    }

    fn refresh_config(&mut self) {
        let settings = self.config.get();
        let new_name = display_name(&settings);
        let new_url = relay_url(&settings);
        let new_server = server_id_for_url(&settings.server_url);

        if self.role == SessionRole::None {
            self.is_private = settings.session_private;
        }

        let endpoint_changed = self.active_relay_url.as_deref() != Some(new_url.as_str())
            || self.active_server_id != new_server
            || self.name != new_name;

        self.name = new_name;
        if endpoint_changed && self.role == SessionRole::None && self.pending_role.is_none() {
            self.connection = None;
            self.connected = false;
            self.my_id = None;
            self.reconnect_backoff_secs = 3;
            self.ensure_presence_connection();
        } else if self.role == SessionRole::None && self.connected {
            self.send_presence(true);
        } else if self.connection.is_none() {
            self.reconnect_backoff_secs = 3;
            self.ensure_presence_connection();
        }
        self.publish();
    }

    fn send_presence(&mut self, force: bool) {
        if !self.connected || self.role != SessionRole::None || self.presence_unsupported {
            return;
        }
        let local = self
            .local
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        let key = (
            self.is_private,
            local.track.as_ref().map(|t| t.id.clone()),
            local.playing,
        );
        if !force && self.last_presence.as_ref() == Some(&key) {
            return;
        }
        self.last_presence = Some(key);
        self.send(ClientMessage::Presence {
            is_private: self.is_private,
            track: local.track,
            playing: local.playing,
        });
    }

    fn create(&mut self, is_private: bool) {
        if self.role != SessionRole::None {
            return;
        }

        let settings = self.config.get();
        self.name = display_name(&settings);
        self.error = None;
        self.is_private = is_private;
        self.pending_role = Some(SessionRole::Host);

        if self.connected && self.connection.is_some() {
            self.send(ClientMessage::Create { is_private });
        } else {
            self.connected = false;
            let url = relay_url(&settings);
            self.active_relay_url = Some(url.clone());
            self.active_server_id = server_id_for_url(&settings.server_url);
            let hello = self.hello_message(&settings, settings.session_private);
            self.start_connection(url, vec![hello, ClientMessage::Create { is_private }]);
        }
        self.publish();
    }

    fn join(&mut self, code: String) {
        if self.role != SessionRole::None {
            return;
        }

        let code = code.trim().to_uppercase();
        if code.chars().count() != CODE_LEN {
            self.error = Some(format!("Enter a {CODE_LEN}-character session code."));
            self.publish();
            return;
        }

        let settings = self.config.get();
        self.name = display_name(&settings);
        self.error = None;
        self.pending_role = Some(SessionRole::Guest);

        if self.connected && self.connection.is_some() {
            self.send(ClientMessage::Join { code });
        } else {
            self.connected = false;
            let url = relay_url(&settings);
            self.active_relay_url = Some(url.clone());
            self.active_server_id = server_id_for_url(&settings.server_url);
            let hello = self.hello_message(&settings, settings.session_private);
            self.start_connection(url, vec![hello, ClientMessage::Join { code }]);
        }
        self.publish();
    }

    fn join_user(&mut self, target_id: String) {
        if self.role != SessionRole::None {
            return;
        }
        let target_id = target_id.trim().to_string();
        if target_id.is_empty() {
            return;
        }

        let settings = self.config.get();
        self.name = display_name(&settings);
        self.error = None;
        self.pending_role = Some(SessionRole::Guest);

        if self.connected && self.connection.is_some() {
            self.send(ClientMessage::JoinUser { target_id });
        } else {
            self.connected = false;
            let url = relay_url(&settings);
            self.active_relay_url = Some(url.clone());
            self.active_server_id = server_id_for_url(&settings.server_url);
            let hello = self.hello_message(&settings, settings.session_private);
            self.start_connection(url, vec![hello, ClientMessage::JoinUser { target_id }]);
        }
        self.publish();
    }

    fn reset_room_state(&mut self) {
        let settings = self.config.get();
        self.pending_role = None;
        self.role = SessionRole::None;
        self.in_session.store(false, Ordering::Relaxed);
        self.code = None;
        self.host_id = None;
        self.members.clear();
        self.guest_queue_enabled = true;
        self.reactions_enabled = true;
        self.is_private = settings.session_private;
        self.local_paused = false;
        self.sync = SyncStatus::Idle;
        self.drift_ms = None;
        self.error = None;
        self.offset = None;
        self.pending_sync.clear();
        self.last_host_state = None;
        self.loading_track = None;
    }

    fn leave(&mut self) {
        if self.connected && self.connection.is_some() {
            self.send(ClientMessage::Leave);
            self.reset_room_state();
            self.send_presence(true);
            self.publish();
            return;
        }
        self.connection = None;
        self.generation = self.generation.wrapping_add(1);
        self.my_id = None;
        self.connected = false;
        self.reset_room_state();
        self.publish();
    }

    fn queue_add(&mut self, track: SessionTrack, play_next: bool) {
        if self.role == SessionRole::None || !self.connected {
            return;
        }
        self.send(ClientMessage::QueueAdd { track, play_next });
    }

    fn set_guest_queue(&mut self, enabled: bool) {
        if self.role != SessionRole::Host || !self.connected {
            return;
        }
        self.send(ClientMessage::SetGuestQueue { enabled });
    }

    fn set_reactions_enabled(&mut self, enabled: bool) {
        if self.role != SessionRole::Host || !self.connected {
            return;
        }
        self.send(ClientMessage::SetReactionsEnabled { enabled });
    }

    fn set_private(&mut self, is_private: bool) {
        if self.role == SessionRole::Host {
            if self.connected {
                self.send(ClientMessage::SetPrivate { is_private });
            }
            return;
        }
        if self.role == SessionRole::None {
            self.is_private = is_private;
            self.send_presence(true);
            self.publish();
        }
    }

    fn kick(&mut self, id: String) {
        if self.role != SessionRole::Host || !self.connected {
            return;
        }
        self.send(ClientMessage::Kick { id });
    }

    fn set_local_paused(&mut self, paused: bool) {
        if self.role != SessionRole::Guest || !self.connected {
            return;
        }
        if self.local_paused == paused {
            return;
        }
        self.local_paused = paused;
        if !paused {
            if let Some(state) = self.last_host_state.clone() {
                self.apply_guest_state(&state);
            }
        }
        self.publish();
    }

    fn transfer_host(&mut self, to: String) {
        if self.role != SessionRole::Host || !self.connected {
            return;
        }
        self.send(ClientMessage::TransferHost { to });
    }

    fn react(&mut self, emoji: String) {
        if self.role == SessionRole::None || !self.connected {
            return;
        }
        self.send(ClientMessage::React { emoji });
    }

    fn start_connection(&mut self, url: String, initial: Vec<ClientMessage>) {
        self.connection = None;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let (outbound_tx, outbound_rx) = tokio::sync::mpsc::unbounded_channel();
        self.connection = Some(outbound_tx);
        let events = self.events_tx.clone();
        let relay_token = Some(self.config.get().session_relay_token.trim().to_string())
            .filter(|t| !t.is_empty());

        tokio::spawn(async move {
            connection_task(url, relay_token, initial, outbound_rx, events, generation).await;
        });
    }

    fn handle_event(&mut self, event: ConnectionEvent) {
        match event {
            ConnectionEvent::Connected(generation) => {
                if generation != self.generation {
                    return;
                }
                self.connected = true;
                self.reconnect_at = None;
                self.reconnect_backoff_secs = 3;
                self.publish();
            }
            ConnectionEvent::Message(generation, message) => {
                if generation != self.generation {
                    return;
                }
                self.handle_message(message);
            }
            ConnectionEvent::Closed(generation, reason) => {
                if generation != self.generation {
                    return;
                }
                let was_active = self.role != SessionRole::None || self.pending_role.is_some();
                self.connection = None;
                self.my_id = None;
                self.connected = false;
                self.reset_room_state();
                if was_active {
                    self.sync = SyncStatus::Disconnected;
                    self.error = Some(reason);
                }
                // Schedule quiet background reconnect for server presence.
                let delay = self.reconnect_backoff_secs;
                self.reconnect_backoff_secs = (self.reconnect_backoff_secs * 2).min(30);
                self.reconnect_at = Some(Instant::now() + Duration::from_secs(delay));
                self.publish();
            }
        }
    }

    fn handle_message(&mut self, message: ServerMessage) {
        match message {
            ServerMessage::Welcome { id } => {
                self.my_id = Some(id);
                self.publish();
            }
            ServerMessage::Created { code } => {
                if self.pending_role != Some(SessionRole::Host) {
                    return;
                }
                self.role = SessionRole::Host;
                self.enter_session_position_tracking();
                self.code = Some(code);
                self.host_id = self.my_id.clone();
                self.connected = true;
                self.sync = SyncStatus::Synced;
                self.error = None;
                self.publish();
                self.local_notify.notify_one();
            }
            ServerMessage::Joined {
                code,
                host_id,
                members,
                guest_queue_enabled,
                reactions_enabled,
                is_private,
            } => {
                let am_host = self.pending_role == Some(SessionRole::Host)
                    || self.my_id.as_deref() == Some(host_id.as_str());
                self.code = Some(code);
                self.host_id = Some(host_id);
                self.members = members;
                self.guest_queue_enabled = guest_queue_enabled;
                self.reactions_enabled = reactions_enabled;
                self.is_private = is_private;
                self.local_paused = false;
                self.connected = true;
                if am_host {
                    self.role = SessionRole::Host;
                    self.sync = SyncStatus::Synced;
                } else {
                    self.role = SessionRole::Guest;
                    self.sync = SyncStatus::Idle;
                }
                self.enter_session_position_tracking();
                self.pending_role = None;
                self.error = None;
                self.publish();
                if self.role == SessionRole::Guest {
                    self.send_sync_req();
                } else {
                    self.maybe_send_state(true);
                    self.local_notify.notify_one();
                }
            }
            ServerMessage::MemberJoined { member } => {
                self.members.retain(|existing| existing.id != member.id);
                self.members.push(member);
                self.publish();
                if self.role == SessionRole::Host {
                    self.local_notify.notify_one();
                }
            }
            ServerMessage::MemberLeft { id } => {
                self.members.retain(|member| member.id != id);
                self.publish();
            }
            ServerMessage::HostChanged { host_id } => {
                self.host_id = Some(host_id.clone());
                for member in &mut self.members {
                    member.is_host = member.id == host_id;
                }
                self.role = if self.my_id.as_deref() == Some(host_id.as_str()) {
                    SessionRole::Host
                } else {
                    SessionRole::Guest
                };
                self.offset = None;
                self.pending_sync.clear();
                self.last_host_state = None;
                self.drift_ms = None;
                self.sync = if self.role == SessionRole::Host {
                    SyncStatus::Synced
                } else {
                    SyncStatus::Idle
                };
                self.publish();
                if self.role == SessionRole::Host {
                    self.local_notify.notify_one();
                } else {
                    self.send_sync_req();
                }
            }
            ServerMessage::State { state } => {
                if self.role != SessionRole::Guest {
                    return;
                }
                let changed = self
                    .last_host_state
                    .as_ref()
                    .map(|previous| {
                        previous.track.as_ref().map(|track| &track.id)
                            != state.track.as_ref().map(|track| &track.id)
                            || previous.playing != state.playing
                    })
                    .unwrap_or(true);
                self.last_host_state = Some(state.clone());
                self.apply_guest_state(&state);
                if changed {
                    self.publish();
                }
            }
            ServerMessage::SyncReq { from, nonce, t0 } => {
                if self.role != SessionRole::Host {
                    return;
                }
                let _ = t0;
                let now = now_secs();
                self.send(ClientMessage::SyncResp {
                    to: from,
                    nonce,
                    t1: now,
                    t2: now,
                });
            }
            ServerMessage::SyncResp { nonce, t1, t2 } => {
                let Some(t0) = self.pending_sync.remove(&nonce) else {
                    return;
                };
                if !t1.is_finite() || !t2.is_finite() {
                    return;
                }
                let t3 = now_secs();
                let offset = ((t1 - t0) + (t2 - t3)) / 2.0;
                if !offset.is_finite() {
                    return;
                }
                self.offset = Some(match self.offset {
                    Some(existing) if existing.is_finite() => existing * 0.7 + offset * 0.3,
                    _ => offset,
                });
            }
            ServerMessage::QueueAdded {
                from_id,
                from_name,
                track,
                play_next,
            } => {
                let is_self = self.my_id.as_deref() == Some(from_id.as_str());
                let payload = QueueAddEventPayload {
                    from_id,
                    from_name,
                    track,
                    play_next,
                    apply_to_local_queue: self.role == SessionRole::Host,
                    is_self,
                };
                let _ = self.app.emit("hush://session/queue-add", payload);
            }
            ServerMessage::GuestQueueChanged { enabled } => {
                self.guest_queue_enabled = enabled;
                self.publish();
            }
            ServerMessage::ReactionsEnabledChanged { enabled } => {
                self.reactions_enabled = enabled;
                self.publish();
            }
            ServerMessage::PrivateChanged { is_private } => {
                self.is_private = is_private;
                self.publish();
            }
            ServerMessage::Kicked { reason } => {
                self.reset_room_state();
                self.error = Some(reason);
                self.send_presence(true);
                self.publish();
            }
            ServerMessage::Reaction {
                from_id,
                from_name,
                emoji,
            } => {
                let payload = ReactionEventPayload {
                    from_id,
                    from_name,
                    emoji,
                };
                let _ = self.app.emit("hush://session/reaction", payload);
            }
            ServerMessage::Error { message } => {
                let in_room = self.role != SessionRole::None;
                let was_idle_presence = !in_room && self.pending_role.is_none();
                if !in_room && self.pending_role.is_some() {
                    self.pending_role = None;
                }
                if was_idle_presence && message.eq_ignore_ascii_case("invalid message") {
                    self.presence_unsupported = true;
                }
                self.error = Some(friendly_relay_error(message, in_room));
                self.publish();
            }
        }
    }

    fn apply_guest_state(&mut self, state: &SessionState) {
        let local = self
            .local
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();

        let Some(track) = state.track.clone() else {
            self.player.send(Command::Stop);
            self.loading_track = None;
            return;
        };

        let same_track = local
            .track
            .as_ref()
            .map(|current| current.id == track.id)
            .unwrap_or(false);

        if !same_track {
            if let Some((loading, since)) = &self.loading_track {
                if *loading == track.id && since.elapsed() < Duration::from_secs(8) {
                    return;
                }
            }

            self.loading_track = Some((track.id.clone(), Instant::now()));
            let info = crate::player::TrackInfo {
                id: track.id.clone(),
                title: track.title.clone(),
                artist: non_empty(track.artist.clone()),
                artist_id: None,
                album: non_empty(track.album.clone()),
                album_id: None,
                album_artist: None,
                cover_art: track.cover_art.clone(),
                cover_url: None,
                cover_source_url: None,
                server: None,
                duration: Some(track.duration.max(0.0).round() as u32),
                format: None,
                bit_rate: None,
                bit_depth: None,
                sampling_rate: None,
                channel_count: None,
                explicit_status: None,
                isrc: Vec::new(),
            };

            let settings = self.config.get();
            let target_pos = if state.playing && state.position > 0.5 {
                state.position + 0.5
            } else {
                state.position.max(0.0)
            };
            if let Err(err) = crate::playback::load_track_with_play(
                &self.player,
                &settings,
                &self.http,
                info,
                target_pos,
                state.playing,
                None,
            ) {
                self.error = Some(err.to_string());
                self.loading_track = None;
                self.publish();
                return;
            }

            if target_pos > 0.5 {
                self.last_seek_at = Instant::now();
                self.settle_until = Instant::now() + Duration::from_secs(2);
            }
            return;
        }

        if !state.playing {
            // Host paused: clear any guest-local pause override so resuming
            // follows the host cleanly.
            self.local_paused = false;
        }

        if self.local_paused {
            if local.playing {
                self.player.send(Command::Pause);
            }
            return;
        }

        if state.playing && !local.playing {
            self.player.send(Command::Play);
        } else if !state.playing && local.playing {
            self.player.send(Command::Pause);
        }

        if state.playing {
            self.correct_drift(state, &local);
        } else {
            if (local.position - state.position).abs() > 0.75
                && self.last_seek_at.elapsed() >= Duration::from_millis(500)
            {
                self.player.send(Command::Seek(state.position.max(0.0)));
                self.last_seek_at = Instant::now();
            }
            self.set_sync(SyncStatus::Synced, Some(0.0));
        }
    }

    fn correct_drift(&mut self, state: &SessionState, local: &LocalPlayback) {
        let Some(offset) = self.offset else {
            return;
        };
        if local.updated_at <= 0.0 {
            return;
        }

        let now = now_secs();
        let sample_guest_time = state.host_clock - offset;

        // Compare the local position against the host position at the *time the
        // local sample was taken*, not "now". Position events arrive every
        // ~300 ms, so using `now` would invent a few hundred ms of fake drift.
        let expected_at_sample = if state.playing {
            (state.position + (local.updated_at - sample_guest_time)).max(0.0)
        } else {
            state.position
        };
        if Instant::now() < self.settle_until {
            return;
        }

        let drift = local.position - expected_at_sample;
        let magnitude = drift.abs();

        if magnitude > 2.5 {
            let expected_now = if state.playing {
                (state.position + (now - sample_guest_time)).max(0.0)
            } else {
                state.position
            };
            if self.last_seek_at.elapsed() > Duration::from_millis(1000) {
                let target = (expected_now + 0.5).max(0.0);
                self.player.send(Command::Seek(target));
                self.last_seek_at = Instant::now();
                self.settle_until = Instant::now() + Duration::from_secs(2);
            }
            self.set_sync(SyncStatus::Drifting, Some(drift * 1000.0));
        } else {
            self.set_sync(SyncStatus::Synced, Some(drift * 1000.0));
        }
    }

    fn on_local_change(&mut self) {
        if let Some((loading, _)) = &self.loading_track {
            let matched = self
                .local
                .lock()
                .map(|guard| {
                    guard
                        .track
                        .as_ref()
                        .map(|track| track.id == *loading)
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if matched {
                self.loading_track = None;
                // Re-apply latest host state now that the track finished loading
                // (e.g. if the host paused while this guest was still buffering).
                if self.role == SessionRole::Guest {
                    if let Some(state) = self.last_host_state.clone() {
                        self.apply_guest_state(&state);
                    }
                }
            }
        }

        if self.role == SessionRole::Host {
            self.maybe_send_state(true);
            self.publish();
        } else if self.role == SessionRole::None && self.connected {
            self.send_presence(false);
        }
    }

    fn on_host_tick(&mut self) {
        if self.role == SessionRole::Host && self.connected {
            self.maybe_send_state(false);
        }
    }

    fn on_reconnect_timer(&mut self) {
        if let Some(when) = self.reconnect_at {
            if Instant::now() >= when && self.connection.is_none() {
                self.reconnect_at = None;
                self.ensure_presence_connection();
            }
        }
    }

    fn on_drift_tick(&mut self) {
        self.on_reconnect_timer();
        if self.role != SessionRole::Guest
            || !self.connected
            || self.local_paused
            || self.loading_track.is_some()
            || Instant::now() < self.settle_until
        {
            return;
        }
        let Some(state) = self.last_host_state.clone() else {
            return;
        };
        if !state.playing {
            return;
        }
        let local_position = self
            .local
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        self.correct_drift(&state, &local_position);
    }

    fn on_sync_tick(&mut self) {
        if self.role == SessionRole::Guest && self.connected {
            self.send_sync_req();
        }
    }

    fn send_sync_req(&mut self) {
        if self.role != SessionRole::Guest || !self.connected {
            return;
        }
        self.sync_counter = self.sync_counter.wrapping_add(1);
        let nonce = self.sync_counter;
        let t0 = now_secs();
        if self.pending_sync.len() >= 8 {
            self.pending_sync.clear();
        }
        self.pending_sync.insert(nonce, t0);
        self.send(ClientMessage::SyncReq { nonce, t0 });
    }

    fn maybe_send_state(&mut self, force: bool) {
        if self.role != SessionRole::Host || !self.connected {
            return;
        }
        let now = Instant::now();
        if !force && now.duration_since(self.last_state_sent) < Duration::from_millis(100) {
            return;
        }

        let local = match self.local.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => return,
        };

        if !force {
            if local.track.is_none() {
                return;
            }
            // While paused, send a slower 2s heartbeat so late-settling guests
            // converge to the host's paused state and position.
            if !local.playing && now.duration_since(self.last_state_sent) < Duration::from_secs(2) {
                return;
            }
        }

        self.last_state_sent = now;
        let now_s = now_secs();
        let position = if local.playing && local.updated_at > 0.0 {
            let elapsed = (now_s - local.updated_at).clamp(0.0, 2.0);
            local.position + elapsed
        } else {
            local.position
        };
        self.send(ClientMessage::State {
            state: SessionState {
                track: local.track,
                position,
                playing: local.playing,
                host_clock: now_s,
            },
        });
    }

    fn set_sync(&mut self, status: SyncStatus, drift_ms: Option<f64>) {
        let changed = self.sync != status
            || self
                .drift_ms
                .map(|previous| (previous - drift_ms.unwrap_or(previous)).abs() > 80.0)
                .unwrap_or(true);
        self.sync = status;
        self.drift_ms = drift_ms;
        if changed {
            self.publish();
        }
    }

    fn send(&self, message: ClientMessage) {
        if let Some(connection) = &self.connection {
            let _ = connection.send(message);
        }
    }

    fn snapshot_value(&self) -> SessionSnapshot {
        let settings = self.config.get();
        let (now_playing, playing) = if self.role == SessionRole::Guest {
            match &self.last_host_state {
                Some(state) => (state.track.clone(), state.playing),
                None => (None, false),
            }
        } else {
            match self.local.lock() {
                Ok(guard) => (guard.track.clone(), guard.playing),
                Err(_) => (None, false),
            }
        };

        SessionSnapshot {
            role: self.role,
            self_id: self.my_id.clone(),
            code: self.code.clone(),
            name: self.name.clone(),
            relay_url: relay_url(&settings),
            host_id: self.host_id.clone(),
            members: self.members.clone(),
            connected: self.connected,
            sync: self.sync,
            drift_ms: self.drift_ms,
            now_playing,
            playing,
            guest_queue_enabled: self.guest_queue_enabled,
            reactions_enabled: self.reactions_enabled,
            is_private: self.is_private,
            local_paused: self.local_paused,
            error: self.error.clone(),
        }
    }

    fn enter_session_position_tracking(&self) {
        let was_active = self.in_session.swap(true, Ordering::Relaxed);
        if !was_active {
            let snap = self.player.snapshot();
            if let Ok(mut guard) = self.local.lock() {
                guard.position = snap.position;
                guard.updated_at = now_secs();
            }
        }
    }

    fn publish(&self) {
        self.in_session
            .store(self.role != SessionRole::None, Ordering::Relaxed);
        let snapshot = self.snapshot_value();
        if let Ok(mut guard) = self.snapshot.lock() {
            *guard = snapshot.clone();
        }
        let _ = self.app.emit("hush://session/state", snapshot);
    }
}

fn non_empty(value: String) -> Option<String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value)
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct QueueAddEventPayload {
    from_id: String,
    from_name: String,
    track: SessionTrack,
    play_next: bool,
    apply_to_local_queue: bool,
    is_self: bool,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReactionEventPayload {
    from_id: String,
    from_name: String,
    emoji: String,
}

#[derive(Deserialize)]
struct PositionPayload {
    position: f64,
    #[allow(dead_code)]
    duration: f64,
}

fn install_listeners(
    app: &AppHandle,
    local: Arc<Mutex<LocalPlayback>>,
    notify: Arc<Notify>,
    in_session: Arc<AtomicBool>,
) {
    let state_local = local.clone();
    let state_notify = notify;
    app.listen("player://state", move |event| {
        if let Ok(snapshot) = serde_json::from_str::<PlayerSnapshot>(event.payload()) {
            if let Ok(mut guard) = state_local.lock() {
                guard.track = snapshot.track.map(|track| SessionTrack {
                    id: track.id,
                    title: track.title,
                    artist: track.artist.unwrap_or_default(),
                    album: track.album.unwrap_or_default(),
                    cover_art: track.cover_art,
                    duration: track
                        .duration
                        .map(|duration| duration as f64)
                        .unwrap_or(0.0),
                });
                guard.position = snapshot.position;
                guard.playing = snapshot.status == PlaybackStatus::Playing;
                guard.updated_at = now_secs();
            }
            state_notify.notify_one();
        }
    });

    let position_local = local;
    app.listen("player://position", move |event| {
        if !in_session.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(payload) = serde_json::from_str::<PositionPayload>(event.payload()) {
            if let Ok(mut guard) = position_local.lock() {
                guard.position = payload.position;
                guard.updated_at = now_secs();
            }
        }
    });
}

async fn connection_task(
    url: String,
    relay_token: Option<String>,
    initial: Vec<ClientMessage>,
    mut outbound: UnboundedReceiver<ClientMessage>,
    events: UnboundedSender<ConnectionEvent>,
    generation: u64,
) {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::HeaderValue;

    let mut request = match url.into_client_request() {
        Ok(req) => req,
        Err(err) => {
            let _ = events.send(ConnectionEvent::Closed(
                generation,
                format!("Invalid relay URL: {err}"),
            ));
            return;
        }
    };
    if let Some(token) = relay_token {
        let ts = hush_session_protocol::unix_timestamp_secs();
        let path = request.uri().path();
        let sig = hush_session_protocol::sign_request(&token, ts, "GET", path);
        let ts_val = match HeaderValue::from_str(&ts.to_string()) {
            Ok(v) => v,
            Err(_) => {
                let _ = events.send(ConnectionEvent::Closed(
                    generation,
                    "Could not encode auth timestamp.".to_string(),
                ));
                return;
            }
        };
        let sig_val = match HeaderValue::from_str(&sig) {
            Ok(v) => v,
            Err(_) => {
                let _ = events.send(ConnectionEvent::Closed(
                    generation,
                    "Could not encode auth signature.".to_string(),
                ));
                return;
            }
        };
        request
            .headers_mut()
            .insert(hush_session_protocol::AUTH_TIMESTAMP_HEADER, ts_val);
        request
            .headers_mut()
            .insert(hush_session_protocol::AUTH_SIGNATURE_HEADER, sig_val);
    }

    let ws = match tokio_tungstenite::connect_async(request).await {
        Ok((ws, _)) => ws,
        Err(err) => {
            let _ = events.send(ConnectionEvent::Closed(
                generation,
                format!("Could not reach the relay: {err}"),
            ));
            return;
        }
    };

    let (mut sink, mut stream) = ws.split();
    let _ = events.send(ConnectionEvent::Connected(generation));

    for message in initial {
        let text = match serde_json::to_string(&message) {
            Ok(text) => text,
            Err(_) => continue,
        };
        if sink.send(Message::Text(text.into())).await.is_err() {
            let _ = events.send(ConnectionEvent::Closed(
                generation,
                "Could not send to the relay.".to_string(),
            ));
            return;
        }
    }

    loop {
        tokio::select! {
            outgoing = outbound.recv() => {
                match outgoing {
                    Some(message) => {
                        let text = match serde_json::to_string(&message) {
                            Ok(text) => text,
                            Err(_) => continue,
                        };
                        if sink.send(Message::Text(text.into())).await.is_err() {
                            let _ = events.send(ConnectionEvent::Closed(
                                generation,
                                "Connection to the relay was lost.".to_string(),
                            ));
                            return;
                        }
                    }
                    None => break,
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(message) = serde_json::from_str::<ServerMessage>(text.as_str()) {
                            let _ = events.send(ConnectionEvent::Message(generation, message));
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        let _ = events.send(ConnectionEvent::Closed(
                            generation,
                            "The relay closed the connection.".to_string(),
                        ));
                        return;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        let _ = events.send(ConnectionEvent::Closed(
                            generation,
                            format!("Connection error: {err}"),
                        ));
                        return;
                    }
                }
            }
        }
    }

    let _ = events.send(ConnectionEvent::Closed(
        generation,
        "Disconnected from the relay.".to_string(),
    ));
}

/// Turn generic relay protocol errors (such as `"invalid message"` from an
/// older `hush-sync` server that predates server presence) into an actionable
/// hint for the user.
fn friendly_relay_error(message: String, in_room: bool) -> String {
    if message.trim().eq_ignore_ascii_case("invalid message") {
        if in_room {
            "The hush-sync relay rejected a message (protocol mismatch). Update hush-sync to the latest version."
                .to_string()
        } else {
            "Your hush-sync relay is outdated and does not support server presence. Update hush-sync to the latest version."
                .to_string()
        }
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::friendly_relay_error;

    #[test]
    fn rewrites_invalid_message_for_outdated_relays() {
        let idle = friendly_relay_error("invalid message".into(), false);
        assert!(idle.contains("hush-sync"));
        assert!(idle.contains("server presence"));

        let room = friendly_relay_error("Invalid Message".into(), true);
        assert!(room.contains("protocol mismatch"));
    }

    #[test]
    fn preserves_other_relay_errors() {
        assert_eq!(
            friendly_relay_error("Room not found.".into(), false),
            "Room not found."
        );
    }
}
