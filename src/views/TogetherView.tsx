import {
  AlertCircle,
  Check,
  Copy,
  Crown,
  Handshake,
  LogIn,
  LogOut,
  Music2,
  Plus,
  RefreshCw,
  UserX,
  UsersRound,
  WifiOff,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router-dom";

import { Artwork } from "../components/ui/Artwork";
import { JamReactionBar } from "../components/ui/JamReactions";
import { Loading } from "../components/ui/States";
import { Switch } from "../components/ui/Switch";
import { formatTime } from "../lib/format";
import { api } from "../lib/ipc";
import { useWindowVisible } from "../lib/power";
import type {
  PublicListener,
  SessionMember,
  SessionSnapshot,
  SyncStatus,
  TrackInfo,
} from "../lib/types";
import { usePlayer } from "../store/player";
import { useSession } from "../store/session";
import { useSettings } from "../store/settings";
import styles from "../styles/together.module.css";
import ui from "../styles/ui.module.css";

function syncLabel(sync: SyncStatus): string {
  switch (sync) {
    case "synced":
      return "In sync";
    case "drifting":
      return "Syncing";
    case "disconnected":
      return "Disconnected";
    default:
      return "Connecting";
  }
}

function SyncBadge({
  sync,
  driftMs,
}: {
  sync: SyncStatus;
  driftMs?: number | null;
}) {
  const tone =
    sync === "synced"
      ? styles.syncSynced
      : sync === "drifting"
        ? styles.syncDrifting
        : sync === "disconnected"
          ? styles.syncDisconnected
          : "";
  return (
    <span className={`${styles.syncBadge} ${tone}`}>
      <span className={styles.syncDot} />
      {syncLabel(sync)}
      {sync === "drifting" && driftMs != null
        ? ` · ${Math.round(Math.abs(driftMs))} ms`
        : ""}
    </span>
  );
}

function MemberRow({
  member,
  canTransfer,
  onTransfer,
  onKick,
}: {
  member: SessionMember;
  canTransfer: boolean;
  onTransfer: (id: string, name: string) => void;
  onKick: (id: string, name: string) => void;
}) {
  const initial = member.name.trim().charAt(0).toUpperCase() || "?";
  return (
    <div className={styles.member}>
      <div className={styles.avatar}>{initial}</div>
      <div className={styles.memberName}>{member.name}</div>
      {member.isHost ? (
        <span className={styles.hostTag}>Host</span>
      ) : canTransfer ? (
        <div className={styles.memberActions}>
          <button
            type="button"
            className={styles.makeDjBtn}
            onClick={() => onTransfer(member.id, member.name)}
            title={`Hand off DJ control to ${member.name}`}
          >
            <Crown size={12} />
            Make DJ
          </button>
          <button
            type="button"
            className={styles.kickBtn}
            onClick={() => onKick(member.id, member.name)}
            title={`Remove ${member.name} from session`}
            aria-label={`Remove ${member.name}`}
          >
            <UserX size={13} />
          </button>
        </div>
      ) : null}
    </div>
  );
}

function SetupPanel({
  settingsName,
  relay,
  code,
  setCode,
  listeners,
  loadingListeners,
  onRefreshListeners,
  onJoinListener,
  onJoin,
  onCreate,
  privateSession,
  onTogglePrivateSession,
  presenceConnected,
  loading,
}: {
  settingsName: string;
  relay: string;
  code: string;
  setCode: (code: string) => void;
  listeners: PublicListener[];
  loadingListeners: boolean;
  onRefreshListeners: () => void;
  onJoinListener: (listener: PublicListener) => void;
  onJoin: () => void;
  onCreate: (isPrivate: boolean) => void;
  privateSession: boolean;
  onTogglePrivateSession: (value: boolean) => void;
  presenceConnected: boolean;
  loading: boolean;
}) {
  const [createPrivate, setCreatePrivate] = useState(privateSession);

  return (
    <div className={styles.setupWrap}>
      <section className={styles.lobbyCard}>
        <div className={styles.lobbyHead}>
          <div>
            <div className={styles.cardTitle}>On this server</div>
            <p className={styles.cardText}>
              Everyone listening on your server is joinable unless they turn on
              a private session — no room setup required.
            </p>
          </div>
          <button
            type="button"
            className={`${ui.button} ${ui.ghost}`}
            onClick={onRefreshListeners}
            disabled={loadingListeners}
            title="Refresh listeners on this server"
          >
            <RefreshCw size={14} />
            Refresh
          </button>
        </div>

        <div className={styles.presenceBar}>
          <div className={styles.settingText}>
            <div className={styles.settingTitle}>Private session</div>
            <div className={styles.settingSub}>
              {privateSession
                ? "Hidden — others on this server cannot see or join you."
                : presenceConnected
                  ? "Visible to others on this server — friends can join your playback."
                  : "Connecting to relay…"}
            </div>
          </div>
          <Switch
            checked={privateSession}
            onChange={onTogglePrivateSession}
            label="Private session"
          />
        </div>

        {listeners.length > 0 ? (
          <div className={styles.lobbyList}>
            {listeners.map((listener) => (
              <div key={listener.id} className={styles.lobbyRow}>
                <div className={styles.avatar}>
                  {listener.name.trim().charAt(0).toUpperCase() || "?"}
                </div>
                <div className={styles.lobbyInfo}>
                  <div className={styles.lobbyHost}>
                    <span>{listener.name}</span>
                    {listener.memberCount > 1 ? (
                      <span className={styles.lobbyMeta}>
                        {listener.memberCount} listeners
                      </span>
                    ) : null}
                  </div>
                  <div className={styles.lobbyTrack}>
                    {listener.track
                      ? `${listener.track.title}${listener.track.artist ? ` · ${listener.track.artist}` : ""}`
                      : "Online · not playing yet"}
                  </div>
                </div>
                <span
                  className={`${styles.stateBadge} ${listener.playing ? styles.statePlaying : ""}`}
                >
                  {listener.playing
                    ? "Playing"
                    : listener.track
                      ? "Paused"
                      : "Idle"}
                </span>
                <button
                  type="button"
                  className={`${ui.button} ${ui.primary}`}
                  onClick={() => onJoinListener(listener)}
                  disabled={loading}
                >
                  <LogIn size={14} />
                  Join
                </button>
              </div>
            ))}
          </div>
        ) : (
          <div className={styles.lobbyEmpty}>
            {loadingListeners
              ? "Checking who's listening on this server…"
              : "No one else is online on this server right now."}
          </div>
        )}
      </section>

      <div className={styles.setupGrid}>
        <section className={styles.setupCard}>
          <div>
            <div className={styles.cardTitle}>Start a session</div>
            <p className={styles.cardText}>
              Create a dedicated room with a shareable 6-character code.
            </p>
          </div>
          <div className={styles.identityStrip}>
            <span className={styles.identityText}>
              <strong>{settingsName}</strong> · {relay}
            </span>
            <Link to="/settings">Settings</Link>
          </div>
          <div className={styles.settingRow}>
            <div className={styles.settingText}>
              <div className={styles.settingTitle}>Invite-only room</div>
              <div className={styles.settingSub}>
                Hide this room from the server list; code required to join.
              </div>
            </div>
            <Switch
              checked={createPrivate}
              onChange={setCreatePrivate}
              label="Invite-only room"
            />
          </div>
          <div className={styles.cardFooter}>
            <button
              type="button"
              className={`${ui.button} ${ui.primary}`}
              style={{ width: "100%", justifyContent: "center" }}
              onClick={() => onCreate(createPrivate)}
              disabled={loading}
            >
              <Plus size={15} />
              Create session
            </button>
          </div>
        </section>

        <section className={styles.setupCard}>
          <div>
            <div className={styles.cardTitle}>Join by code</div>
            <p className={styles.cardText}>
              Have a six-character session code? Enter it directly here.
            </p>
          </div>
          <div className={styles.joinRow}>
            <input
              className={styles.codeInput}
              value={code}
              onChange={(event) =>
                setCode(
                  event.target.value
                    .toUpperCase()
                    .replace(/[^A-Z0-9]/g, "")
                    .slice(0, 6),
                )
              }
              onKeyDown={(event) => {
                if (event.key === "Enter" && code.length === 6) onJoin();
              }}
              placeholder="ABC123"
              maxLength={6}
              aria-label="Session code"
              spellCheck={false}
              autoComplete="off"
            />
            <button
              type="button"
              className={`${ui.button} ${ui.primary}`}
              onClick={onJoin}
              disabled={code.length !== 6 || loading}
            >
              <LogIn size={15} />
              Join
            </button>
          </div>
          <p className={styles.note}>
            Everyone must use the same Navidrome server and the same relay. The
            relay only carries playback state — no audio or credentials.
          </p>
        </section>
      </div>
    </div>
  );
}

function ActiveSession({
  session,
  playerTrack,
  position,
  duration,
  copied,
  onCopy,
  onLeave,
}: {
  session: SessionSnapshot;
  playerTrack: TrackInfo | null;
  position: number;
  duration: number;
  copied: boolean;
  onCopy: () => void;
  onLeave: () => void;
}) {
  const isHost = session.role === "host";
  const setGuestQueue = useSession((state) => state.setGuestQueue);
  const setReactionsEnabled = useSession((state) => state.setReactionsEnabled);
  const setPrivate = useSession((state) => state.setPrivate);
  const kick = useSession((state) => state.kick);
  const transferHost = useSession((state) => state.transferHost);
  const guestQueueEnabled = session.guestQueueEnabled !== false;
  const reactionsEnabled = session.reactionsEnabled !== false;
  const isPrivate = Boolean(session.isPrivate);
  const localPaused = Boolean(session.localPaused);
  const host = session.members.find((member) => member.id === session.hostId);
  const hostName = host?.name ?? (isHost ? session.name : "the host");
  const now = session.nowPlaying ?? null;
  const matches = Boolean(now && playerTrack?.id === now.id);
  const progress =
    matches && duration > 0
      ? Math.min(1, Math.max(0, position / duration))
      : 0;

  return (
    <>
      <section className={styles.heroCard}>
        <div className={styles.heroLeft}>
          <div className={styles.kind}>
            {isHost ? "Hosting" : "Listening with"}
          </div>
          <div className={styles.heroTitle}>
            {isHost ? "Your session" : hostName}
          </div>
          {isHost ? (
            <>
              <div className={styles.codeRow}>
                <span className={styles.code}>{session.code}</span>
                <button
                  type="button"
                  className={ui.iconBtn}
                  onClick={onCopy}
                  aria-label="Copy session code"
                  title="Copy code"
                >
                  {copied ? <Check size={16} /> : <Copy size={16} />}
                </button>
              </div>
              <div className={styles.codeHint}>
                Share this code with friends on the same server.
              </div>
            </>
          ) : (
            <div className={styles.codeHint}>
              Session <strong>{session.code}</strong> · playback follows{" "}
              {hostName}.
            </div>
          )}
        </div>
        <div className={styles.heroActions}>
          <button
            type="button"
            className={`${ui.button} ${ui.ghost}`}
            onClick={onLeave}
          >
            <LogOut size={15} />
            Leave
          </button>
        </div>
      </section>

      <div className={styles.columns}>
        <section className={styles.card}>
          <div className={styles.cardHead}>
            <UsersRound size={16} />
            <span>In this session</span>
            <span className={styles.count}>{session.members.length}</span>
          </div>
          <div className={styles.members}>
            {session.members.map((member) => (
              <MemberRow
                key={member.id}
                member={member}
                canTransfer={isHost && !member.isHost}
                onTransfer={(id) => {
                  void transferHost(id).catch((err: unknown) =>
                    usePlayer.getState().reportError(String(err)),
                  );
                }}
                onKick={(id) => {
                  void kick(id).catch((err: unknown) =>
                    usePlayer.getState().reportError(String(err)),
                  );
                }}
              />
            ))}
          </div>
          {isHost ? (
            <>
              <div className={styles.jamSettingRow}>
                <div>
                  <div className={styles.jamSettingLabel}>
                    Allow guests to add to queue
                  </div>
                  <div className={styles.jamSettingHint}>
                    Friends can right-click any song to queue it into this Jam.
                  </div>
                </div>
                <Switch
                  checked={guestQueueEnabled}
                  onChange={(value) => void setGuestQueue(value)}
                  label="Allow guests to add to queue"
                />
              </div>
              <div className={styles.jamSettingRow}>
                <div>
                  <div className={styles.jamSettingLabel}>
                    Allow guest emoji reactions
                  </div>
                  <div className={styles.jamSettingHint}>
                    Send live emoji reactions to the room.
                  </div>
                </div>
                <Switch
                  checked={reactionsEnabled}
                  onChange={(value) => void setReactionsEnabled(value)}
                  label="Allow guest emoji reactions"
                />
              </div>
              <div className={styles.jamSettingRow}>
                <div>
                  <div className={styles.jamSettingLabel}>Private session</div>
                  <div className={styles.jamSettingHint}>
                    Hidden from the server list; invite-code only.
                  </div>
                </div>
                <Switch
                  checked={isPrivate}
                  onChange={(value) => void setPrivate(value)}
                  label="Private session"
                />
              </div>
            </>
          ) : (
            <div className={styles.note}>
              {guestQueueEnabled
                ? "Right-click any song in your library to add it to this Jam's queue."
                : "Guest queueing is paused by the host."}
            </div>
          )}
          <div className={styles.note}>
            Everyone streams from their own copy of the same Navidrome library.
          </div>
        </section>

        <section className={styles.card}>
          <div className={styles.cardHead}>
            <Music2 size={16} />
            <span>Now playing</span>
          </div>
          {now ? (
            <div className={styles.now}>
              <Artwork
                coverId={now.coverArt}
                size={240}
                alt={now.album}
                style={{ width: 96, height: 96, flexShrink: 0 }}
              />
              <div className={styles.nowBody}>
                <div className={styles.nowTitle}>{now.title}</div>
                <div className={styles.nowArtist}>
                  {now.artist || "Unknown artist"}
                </div>
                <div className={styles.nowAlbum}>{now.album}</div>
                <div className={styles.progress}>
                  <div
                    className={styles.progressFill}
                    style={{ width: `${progress * 100}%` }}
                  />
                </div>
                <div className={styles.nowFooter}>
                  <span
                    className={`${styles.stateBadge} ${session.playing && !localPaused ? styles.statePlaying : ""}`}
                  >
                    {localPaused
                      ? "Paused locally"
                      : session.playing
                        ? "Playing"
                        : "Paused"}
                  </span>
                  <span>
                    {formatTime(matches ? position : 0)} /{" "}
                    {formatTime(now.duration)}
                  </span>
                </div>
              </div>
            </div>
          ) : (
            <div className={styles.waiting}>
              <WifiOff size={18} />
              <div>
                <div className={styles.waitingTitle}>
                  {isHost ? "Nothing playing" : `Waiting for ${hostName}`}
                </div>
                <div className={styles.waitingText}>
                  Play a track in hush and it will appear here.
                </div>
              </div>
            </div>
          )}
          {reactionsEnabled || isHost ? (
            <div className={styles.reactionsSection}>
              <JamReactionBar />
            </div>
          ) : (
            <div className={styles.note}>
              Emoji reactions are disabled by the host.
            </div>
          )}
        </section>
      </div>
    </>
  );
}

export function TogetherView() {
  const settings = useSettings((state) => state.settings);
  const saveSettings = useSettings((state) => state.save);
  const session = useSession((state) => state.snapshot);
  const loading = useSession((state) => state.loading);
  const storeError = useSession((state) => state.error);
  const create = useSession((state) => state.create);
  const join = useSession((state) => state.join);
  const joinUser = useSession((state) => state.joinUser);
  const leave = useSession((state) => state.leave);
  const setPrivate = useSession((state) => state.setPrivate);

  const windowVisible = useWindowVisible();
  const nowPlayingOpen = usePlayer((state) => state.nowPlayingOpen);
  const playerTrack = usePlayer((state) => state.track);
  const position = usePlayer((state) => state.position);
  const duration = usePlayer((state) => state.duration);

  const [searchParams] = useSearchParams();
  const invite = (searchParams.get("code") ?? "").trim().toUpperCase();
  const [code, setCode] = useState("");
  const [copied, setCopied] = useState(false);
  const [listeners, setListeners] = useState<PublicListener[]>([]);
  const [loadingListeners, setLoadingListeners] = useState(false);
  const autoJoined = useRef(false);

  const selfId = session?.selfId ?? null;

  const refreshListeners = useCallback(async () => {
    setLoadingListeners(true);
    try {
      const list = await api.sessionListListeners();
      setListeners(selfId ? list.filter((item) => item.id !== selfId) : list);
    } catch {
      setListeners([]);
    } finally {
      setLoadingListeners(false);
    }
  }, [selfId]);

  useEffect(() => {
    if (session?.role && session.role !== "none") return;
    if (!windowVisible || nowPlayingOpen) return;
    void refreshListeners();
    const timer = window.setInterval(() => {
      void refreshListeners();
    }, 5000);
    return () => window.clearInterval(timer);
  }, [session?.role, refreshListeners, windowVisible, nowPlayingOpen]);

  useEffect(() => {
    if (invite.length === 6) setCode(invite);
  }, [invite]);

  useEffect(() => {
    if (autoJoined.current) return;
    if (!settings || !session || session.role !== "none") return;
    if (invite.length !== 6 || loading) return;
    autoJoined.current = true;
    void join(invite);
  }, [settings, session, invite, loading, join]);

  if (!settings || !session) {
    return (
      <div className={styles.page}>
        <Loading label="Loading session…" />
      </div>
    );
  }

  const role = session.role;
  const error = session.error ?? storeError;
  const displayName =
    settings.sessionName || settings.username || "Listener";
  const relay = settings.sessionRelayUrl || "ws://127.0.0.1:8787";

  const copyCode = async () => {
    if (!session.code) return;
    try {
      await navigator.clipboard.writeText(session.code);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setCopied(false);
    }
  };

  return (
    <div className={styles.page}>
      <div className={styles.head}>
        <div>
          <h1 className={styles.title}>Listen together</h1>
          <div className={styles.subtitle}>
            Share a session and keep playback in sync with friends.
          </div>
        </div>
        {role !== "none" ? (
          <SyncBadge sync={session.sync} driftMs={session.driftMs} />
        ) : (
          <span
            className={`${styles.syncBadge} ${
              settings.sessionPrivate
                ? ""
                : session.connected
                  ? styles.syncSynced
                  : ""
            }`}
          >
            <span className={styles.syncDot} />
            {settings.sessionPrivate
              ? "Private"
              : session.connected
                ? "Online · joinable"
                : "Connecting"}
          </span>
        )}
      </div>

      {error ? (
        <div className={styles.error}>
          <AlertCircle size={16} />
          <span>{error}</span>
        </div>
      ) : null}

      {role === "none" ? (
        loading ? (
          <div className={styles.connecting}>
            <Loading label="Connecting to the relay…" />
          </div>
        ) : (
          <SetupPanel
            settingsName={displayName}
            relay={relay}
            code={code}
            setCode={setCode}
            listeners={listeners}
            loadingListeners={loadingListeners}
            onRefreshListeners={() => void refreshListeners()}
            onJoinListener={(listener) => {
              if (listener.roomCode) {
                void join(listener.roomCode);
              } else {
                void joinUser(listener.id);
              }
            }}
            onJoin={() => void join(code)}
            onCreate={(isPrivate) => void create(isPrivate)}
            privateSession={Boolean(settings.sessionPrivate)}
            onTogglePrivateSession={(value) => {
              void setPrivate(value);
              void saveSettings({ ...settings, sessionPrivate: value });
            }}
            presenceConnected={Boolean(session.connected)}
            loading={loading}
          />
        )
      ) : (
        <ActiveSession
          session={session}
          playerTrack={playerTrack}
          position={position}
          duration={duration}
          copied={copied}
          onCopy={() => void copyCode()}
          onLeave={() => void leave()}
        />
      )}

      {role === "none" ? (
        <div className={styles.footnote}>
          <Handshake size={15} />
          <span>
            Self-host the tiny relay from <code>hush-sync/</code> and set it in
            Settings → Listen together.
          </span>
        </div>
      ) : null}
    </div>
  );
}
