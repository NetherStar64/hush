# hush-sync

A tiny self-hosted relay for **hush Listen Together**. It only routes small control messages between hush instances — no audio and no music credentials pass through it.

## Run it

```bash
cd hush-sync
cargo run --release
# [hush-sync] listening on 0.0.0.0:8787
```

Environment variables:

| Variable | Default | Meaning |
| --- | --- | --- |
| `HUSH_SYNC_BIND` | `0.0.0.0:8787` | Bind address/port |
| `HUSH_SYNC_TOKEN` | _(unset)_ | Optional shared secret required for WebSocket, `POST /cover`, `/rooms`, and `/listeners` via timestamped HMAC-SHA256 signing or bearer auth (generate with `hush-sync --generate-token`) |
| `HUSH_SYNC_PUBLIC_DIRECTORY` | `true` | Set to `0` / `false` to disable the public `/rooms` and `/listeners` endpoints |
| `HUSH_SYNC_AUTO_UPDATE` | `false` | Set to `1` / `true` to periodically self-update from GitHub Releases when idle |
| `HUSH_SYNC_UPDATE_INTERVAL_SECS` | `21600` | Check interval in seconds (minimum `300`) |
| `HUSH_SYNC_UPDATE_REPO` | `highimnoah/hush` | GitHub repository (`owner/repo`) to check for releases |

You can also run a one-shot update check manually with `hush-sync --update`. When enabling `HUSH_SYNC_AUTO_UPDATE=1` under systemd with `ProtectSystem=strict`, add `ReadWritePaths=/usr/local/bin` and `Restart=always` to the unit file.

Point hush at it in **Settings → Listen together → Relay URL**:

```
ws://your-host:8787
```

Each hush GitHub release also publishes a prebuilt Linux x86_64 binary named
`hush-sync-vX.Y.Z-linux-x86_64` together with its `.sha256` checksum and its
Minisign `.sig` signature, so a server does not need a Rust toolchain.

### systemd (Debian / Ubuntu)

```bash
sudo install -m 755 hush-sync-vX.Y.Z-linux-x86_64 /usr/local/bin/hush-sync
sudo tee /etc/systemd/system/hush-sync.service >/dev/null <<'EOF'
[Unit]
Description=hush-sync relay
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=/usr/local/bin/hush-sync
Environment=HUSH_SYNC_BIND=0.0.0.0:8787
Restart=on-failure
RestartSec=3
DynamicUser=yes
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes

[Install]
WantedBy=multi-user.target
EOF
sudo systemctl daemon-reload
sudo systemctl enable --now hush-sync
```

## Docker

```bash
docker build -t hush-sync .
docker run --rm -p 8787:8787 hush-sync
```

## TLS (recommended for anything beyond a LAN)

Put the relay behind a TLS-terminating reverse proxy and use `wss://`. Caddy example:

```caddyfile
sync.example.com {
    reverse_proxy 127.0.0.1:8787
}
```

Then set the hush relay URL to `wss://sync.example.com`.

## How it works

- A host creates a room and receives a 6-character code.
- Guests join with the code.
- The host forwards `{track, position, playing, hostClock}`; the relay fans it out.
- Guests estimate the host clock with NTP-style `syncReq`/`syncResp` messages and correct drift locally.
- When a host disconnects, the relay promotes the earliest remaining member and broadcasts `hostChanged`.
- Rooms are in memory and disappear when empty. There is no persistence.

## Security notes

- Anyone with the 6-character code can join a room. Treat codes like a shared secret.
- The relay sees display names and track metadata/positions, but never Navidrome credentials or audio.
- Use `wss://` and a firewall for anything beyond a trusted LAN.
- Rooms are capped at 16 members. The relay admits up to 128 concurrent TCP connections (up to 16 per source IP), limits HTTP headers to 16 KiB, limits WebSocket frames/messages to 64 KiB, disconnects idle WebSocket clients after 120 seconds, and disconnects clients whose bounded outbound queue fills. Incomplete HTTP request headers time out after 5 seconds.
- When `HUSH_SYNC_TOKEN` is set, WebSocket upgrades, `POST /cover`, `/rooms`, and `/listeners` require valid timestamped HMAC-SHA256 signatures (via `x-hush-timestamp` / `x-hush-signature`, or constant-time bearer verification) so the shared secret does not need to cross the wire; unauthenticated `/health` returns only `{ok:true}`.
- Joins (`Join` and `JoinUser`), room creation, cover uploads, and the public `/rooms` + `/listeners` endpoints are rate limited per source IP. When the relay sits behind a reverse proxy, every client shares the proxy's address (forwarded headers are not trusted), so the budgets are sized for a handful of clients and only stop abuse. Set `HUSH_SYNC_PUBLIC_DIRECTORY=0` to remove the directory endpoints entirely.
- `/rooms` and `/listeners` only publish clients that have opted in (`is_private=false`, the "Appear in Listen Together" setting in hush).
- Auto-updates are **Minisign-signed with the same release key as the desktop app** and the signature is required: a release without a matching `hush-sync-vX.Y.Z-<os>-<arch>.sig` asset (or with a tampered binary/version) is never installed, and `hush-sync --update` fails instead. The downloaded binary is also size-capped and must have the right executable magic bytes.

### Discord cover proxy

The relay also exposes a tiny in-memory cover cache on the same port:

- `POST /cover` — hush uploads the current cover bytes (strictly checking `Content-Length`, rejecting `Transfer-Encoding`, and sniffing JPEG/PNG/WebP/GIF magic bytes); the relay returns a random 32-char lowercase hex `token`.
- `GET` / `HEAD /cover/<token>` — Discord fetches the image from a credential-free URL (validated as exact 32-char lowercase hex, served with `Referrer-Policy: no-referrer` and `Content-Security-Policy: default-src 'none'`).

Images live only in memory, are capped at 8 MB each, and the cache keeps at most 128 entries. hush only uses this proxy when the relay URL is a public `wss://` URL, so Discord can reach it over HTTPS.

## Protocol

Types live in [`protocol/src/lib.rs`](./protocol/src/lib.rs) and are shared by hush and the relay.

Messages are JSON over WebSocket:

- client: `hello`, `presence`, `create`, `join`, `joinUser`, `leave`, `state`, `syncReq`, `syncResp`, `queueAdd`, `setGuestQueue`, `setReactionsEnabled`, `setPrivate`, `kick`, `transferHost`, `react`, `heartbeat`
- server: `welcome`, `created`, `joined`, `memberJoined`, `memberLeft`, `hostChanged`, `state`, `syncReq`, `syncResp`, `queueAdded`, `guestQueueChanged`, `reactionsEnabledChanged`, `privateChanged`, `kicked`, `reaction`, `error`
