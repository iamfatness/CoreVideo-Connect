# LAN lab

Connect on the owner's Mac for an iPhone on the same LAN (plan decision 18), with TLS throughout,
for the latency probe (Task 12) and the iPhone acceptance (Task 13). macOS only.

| Piece | Where | Reached at |
|---|---|---|
| Worker (`wrangler dev`, `ALLOW_TEST_KEY=1`) | 127.0.0.1:8787 | `https://<mac>.local:8444` (Caddy) |
| Dev harness (seeds the show) | 127.0.0.1:8788 | loopback only |
| Node (`devnode`) | control 127.0.0.1:8080, media UDP 0.0.0.0:3479 | `https://<mac>.local:8443` as the Worker answers it (`STATIC_NODE_URL`); clients join `wss://<mac>.local:8443/ws` (Caddy); media direct to the LAN IP |
| Caddy, `tls internal` | :8443, :8444 | its own local CA |

`<mac>` is `scutil --get LocalHostName`; the LAN IP is the wired interface's (pass `--ip` for
another, `--host` for another name).

Trusted LAN only: the lab's Worker signs join tokens with the committed test key. The node secrets
(`NODE_SECRET`, `NODE_SECRET_KEY`) are random per run (`openssl rand`), passed to the Worker and
devnode, and kept only in `target/lan-lab/worker.env` (mode 600).

## Once

1. `brew install caddy node` and Rust (`rustup`); `npm ci` at the repo root.
2. Start the lab once (below), then in a second terminal `caddy trust`: the Mac (and so
   `connect-probe`) trusts Caddy's root.
3. Install the root on the iPhone: AirDrop `target/lan-lab/caddy-root.crt` to it, open
   **Settings > Profile Downloaded > Install**, then **General > About > Certificate Trust
   Settings** and switch the root **on**.

## Run

```sh
tools/lan-lab/lan-lab.sh            # or --ip 192.168.1.20
```

It builds `devnode` and `connect-probe` (release), starts the four pieces, seeds a two-channel show
and prints two one-use guest links (also in `target/lan-lab/links.json`):

- **iPhone**: talk 1, listen 2. Paste it into the app's guest join (a Debug build accepts the lab's
  origin).
- **Reference**: talk 2, listen 1. For `connect-probe` on the Mac:

```sh
target/release/connect-probe run --link '<reference link>' --name Reference --talk 2 --seconds 300 --out ref.json
```

On the iPhone: Settings > Probe, Talk on 1, Start, wait out the run, Stop, Share JSON (AirDrop to
the Mac as `iphone.json`). Then each direction:

```sh
target/release/connect-probe pair iphone.json ref.json   # iPhone -> Mac
target/release/connect-probe pair ref.json iphone.json   # Mac -> iPhone
```

Ctrl-C stops everything. Logs, the local D1 and the links are in `target/lan-lab/`; each start
seeds a fresh show with fresh links.

## After

Remove the root from the iPhone (**General > VPN & Device Management**, the Caddy profile,
**Remove Profile**) and from the Mac (`caddy untrust`).
