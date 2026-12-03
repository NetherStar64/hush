use serde::{Deserialize, Serialize};

/// Bump when the wire format changes in a breaking way.
pub const PROTOCOL_VERSION: u32 = 1;

/// Length of a room join code.
pub const CODE_LEN: usize = 6;

/// Maximum number of people in one room.
pub const MAX_MEMBERS: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub id: String,
    pub name: String,
    pub is_host: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_art: Option<String>,
    pub duration: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PublicRoom {
    pub code: String,
    pub host_name: String,
    pub member_count: usize,
    pub track: Option<SessionTrack>,
    pub playing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PublicListener {
    pub id: String,
    pub name: String,
    pub track: Option<SessionTrack>,
    pub playing: bool,
    #[serde(default)]
    pub room_code: Option<String>,
    #[serde(default)]
    pub member_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
    pub track: Option<SessionTrack>,
    /// Playback position in seconds at `host_clock`.
    pub position: f64,
    pub playing: bool,
    /// Host monotonic clock in seconds (host-local epoch).
    pub host_clock: f64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ClientMessage {
    Hello {
        name: String,
        protocol: u32,
        #[serde(default)]
        server_id: Option<String>,
        #[serde(default)]
        is_private: bool,
    },
    Presence {
        #[serde(default)]
        is_private: bool,
        #[serde(default)]
        track: Option<SessionTrack>,
        #[serde(default)]
        playing: bool,
    },
    Create {
        #[serde(default)]
        is_private: bool,
    },
    Join {
        code: String,
    },
    JoinUser {
        target_id: String,
    },
    Leave,
    State {
        state: SessionState,
    },
    SyncReq {
        nonce: u64,
        t0: f64,
    },
    SyncResp {
        to: String,
        nonce: u64,
        t1: f64,
        t2: f64,
    },
    QueueAdd {
        track: SessionTrack,
        #[serde(default)]
        play_next: bool,
    },
    SetGuestQueue {
        enabled: bool,
    },
    SetReactionsEnabled {
        enabled: bool,
    },
    SetPrivate {
        is_private: bool,
    },
    Kick {
        id: String,
    },
    TransferHost {
        to: String,
    },
    React {
        emoji: String,
    },
    Heartbeat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ServerMessage {
    Welcome {
        id: String,
    },
    Created {
        code: String,
    },
    Joined {
        code: String,
        host_id: String,
        members: Vec<Member>,
        #[serde(default = "default_true")]
        guest_queue_enabled: bool,
        #[serde(default = "default_true")]
        reactions_enabled: bool,
        #[serde(default)]
        is_private: bool,
    },
    MemberJoined {
        member: Member,
    },
    MemberLeft {
        id: String,
    },
    HostChanged {
        host_id: String,
    },
    State {
        state: SessionState,
    },
    SyncReq {
        from: String,
        nonce: u64,
        t0: f64,
    },
    SyncResp {
        nonce: u64,
        t1: f64,
        t2: f64,
    },
    QueueAdded {
        from_id: String,
        from_name: String,
        track: SessionTrack,
        play_next: bool,
    },
    GuestQueueChanged {
        enabled: bool,
    },
    ReactionsEnabledChanged {
        enabled: bool,
    },
    PrivateChanged {
        is_private: bool,
    },
    Kicked {
        reason: String,
    },
    Reaction {
        from_id: String,
        from_name: String,
        emoji: String,
    },
    Error {
        message: String,
    },
}
