pub mod service;

use std::sync::{Arc, Mutex};

use hush_session_protocol::Member;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionRole {
    #[default]
    None,
    Host,
    Guest,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncStatus {
    #[default]
    Idle,
    Synced,
    Drifting,
    Disconnected,
}

/// Deterministic, privacy-preserving identifier for a music server URL so the
/// relay groups listeners on the same server without ever seeing raw URLs.
pub fn server_id_for_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = match url::Url::parse(trimmed) {
        Ok(u) => {
            let scheme = u.scheme().to_ascii_lowercase();
            let host = u.host_str().unwrap_or_default().to_ascii_lowercase();
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            let path = u.path().trim_end_matches('/');
            format!("{scheme}://{host}{port}{path}")
        }
        Err(_) => trimmed.trim_end_matches('/').to_ascii_lowercase(),
    };
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for &b in normalized.as_bytes() {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
        h2 ^= u64::from(b).wrapping_add(0x9e);
        h2 = h2.wrapping_mul(0x0100_0000_01b3);
    }
    Some(format!("{h1:016x}{h2:016x}"))
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub role: SessionRole,
    pub self_id: Option<String>,
    pub code: Option<String>,
    pub name: String,
    pub relay_url: String,
    pub host_id: Option<String>,
    pub members: Vec<Member>,
    pub connected: bool,
    pub sync: SyncStatus,
    pub drift_ms: Option<f64>,
    pub now_playing: Option<hush_session_protocol::SessionTrack>,
    pub playing: bool,
    pub guest_queue_enabled: bool,
    pub reactions_enabled: bool,
    pub is_private: bool,
    pub local_paused: bool,
    pub error: Option<String>,
}

pub enum SessionCommand {
    Create {
        is_private: bool,
    },
    Join {
        code: String,
    },
    JoinUser {
        target_id: String,
    },
    Leave,
    RefreshConfig,
    QueueAdd {
        track: hush_session_protocol::SessionTrack,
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
    SetLocalPaused {
        paused: bool,
    },
}

#[derive(Clone)]
pub struct SessionHandle {
    commands: tokio::sync::mpsc::UnboundedSender<SessionCommand>,
    snapshot: Arc<Mutex<SessionSnapshot>>,
}

impl SessionHandle {
    pub fn spawn(
        app: tauri::AppHandle,
        player: crate::player::PlayerHandle,
        config: Arc<crate::config::ConfigStore>,
        http: reqwest::Client,
    ) -> Self {
        let (commands, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let snapshot = Arc::new(Mutex::new(SessionSnapshot::default()));
        let snapshot_for_thread = snapshot.clone();

        let _ = std::thread::Builder::new()
            .name("hush-session".to_string())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        eprintln!("[hush] could not start session runtime: {err}");
                        return;
                    }
                };
                runtime.block_on(service::run(
                    app,
                    player,
                    config,
                    http,
                    command_rx,
                    snapshot_for_thread,
                ));
            });

        Self { commands, snapshot }
    }

    pub fn create(&self, is_private: bool) {
        let _ = self.commands.send(SessionCommand::Create { is_private });
    }

    pub fn join(&self, code: String) {
        let _ = self.commands.send(SessionCommand::Join { code });
    }

    pub fn join_user(&self, target_id: String) {
        let _ = self.commands.send(SessionCommand::JoinUser { target_id });
    }

    pub fn leave(&self) {
        let _ = self.commands.send(SessionCommand::Leave);
    }

    pub fn refresh_config(&self) {
        let _ = self.commands.send(SessionCommand::RefreshConfig);
    }

    pub fn queue_add(&self, track: hush_session_protocol::SessionTrack, play_next: bool) {
        let _ = self
            .commands
            .send(SessionCommand::QueueAdd { track, play_next });
    }

    pub fn set_guest_queue(&self, enabled: bool) {
        let _ = self
            .commands
            .send(SessionCommand::SetGuestQueue { enabled });
    }

    pub fn set_reactions_enabled(&self, enabled: bool) {
        let _ = self
            .commands
            .send(SessionCommand::SetReactionsEnabled { enabled });
    }

    pub fn set_private(&self, is_private: bool) {
        let _ = self
            .commands
            .send(SessionCommand::SetPrivate { is_private });
    }

    pub fn kick(&self, id: String) {
        let _ = self.commands.send(SessionCommand::Kick { id });
    }

    pub fn transfer_host(&self, to: String) {
        let _ = self.commands.send(SessionCommand::TransferHost { to });
    }

    pub fn react(&self, emoji: String) {
        let _ = self.commands.send(SessionCommand::React { emoji });
    }

    pub fn set_local_paused(&self, paused: bool) {
        let _ = self
            .commands
            .send(SessionCommand::SetLocalPaused { paused });
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        self.snapshot
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}
