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

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub role: SessionRole,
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
    Leave,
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

    pub fn leave(&self) {
        let _ = self.commands.send(SessionCommand::Leave);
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
