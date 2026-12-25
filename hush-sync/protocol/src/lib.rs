use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Header carrying the Unix timestamp (seconds) for HMAC relay auth.
pub const AUTH_TIMESTAMP_HEADER: &str = "x-hush-timestamp";
/// Header carrying the hex-encoded HMAC-SHA256 signature for HMAC relay auth.
pub const AUTH_SIGNATURE_HEADER: &str = "x-hush-signature";
/// Maximum allowed clock skew (seconds) for timestamped HMAC signatures.
pub const AUTH_MAX_SKEW_SECS: u64 = 60;

/// Compute lowercase hex-encoded HMAC-SHA256 (RFC 2104).
pub fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    const BLOCK_SIZE: usize = 64;
    let mut padded = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        padded[..digest.len()].copy_from_slice(&digest);
    } else {
        padded[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= padded[i];
        opad[i] ^= padded[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let digest = outer.finalize();

    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Normalize a request path (strip query string and fragment) for signing.
pub fn normalize_auth_path(raw: &str) -> &str {
    let no_query = raw.split('?').next().unwrap_or(raw);
    let no_frag = no_query.split('#').next().unwrap_or(no_query);
    if no_frag.is_empty() {
        "/"
    } else {
        no_frag
    }
}

/// Sign an HTTP or WebSocket upgrade request without transmitting `token`.
pub fn sign_request(token: &str, timestamp: u64, method: &str, path: &str) -> String {
    let payload = format!(
        "{timestamp}\n{}\n{}",
        method.to_ascii_uppercase(),
        normalize_auth_path(path)
    );
    hmac_sha256_hex(token.as_bytes(), payload.as_bytes())
}

/// Return the current Unix timestamp in seconds.
pub fn unix_timestamp_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_matches_rfc4231_case_2() {
        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        let mac = hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            mac,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn sign_request_normalizes_method_and_strips_query() {
        let a = sign_request("secret", 1_700_000_000, "get", "/listeners?server_id=abc");
        let b = sign_request("secret", 1_700_000_000, "GET", "/listeners");
        let c = sign_request("secret", 1_700_000_001, "GET", "/listeners");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }
}
