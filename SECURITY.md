# Security policy

## Supported versions

Gnobbi is in beta. Only the latest revision of the main branch is considered for security fixes.

## Reporting a vulnerability

Use the repository's private vulnerability reporting feature (GitHub Security Advisories, under Security → Report a vulnerability). If it is unavailable, open an issue containing only “Security issue — please contact me privately” and a way to reach you.

**Do not open public issues or pull requests containing vulnerability details, exploits or proofs of concept.**

When possible, include in your private report:

- A description of the issue and its impact.
- Steps or a command to reproduce it.
- The version or commit, operating system and server used.

## Response and scope

Responses are best effort: we will acknowledge receipt and provide an assessment as soon as possible, then coordinate a fix and advisory responsibly.

The scope is the Gnobbi client (the code in this repository). Report homeserver, account or other service issues to their respective operators instead.

## Known choices

- **System proxy.** The map dialog of «Location» uses the `walkers` crate (MIT), which enables reqwest's `system-proxy` feature. Cargo unifies features, so on macOS and Windows the whole client, Matrix traffic included, follows the system proxy settings. It cannot be switched off from walkers' own features. Accepted for now; if it is not wanted, the dialog has to be written without walkers.
- **Map tiles.** Showing a map asks openstreetmap.org for the tiles around the point: the area, and the IP address, are visible to that server. A received position shows a map only after a tap. Tiles are kept in the app's cache folder (at most 32 MiB, only as long as the server's cache headers allow) and are deleted when an account is removed.
- **RUSTSEC-2026-0186** (`memmap2` 0.5.10, unsound): it comes in through walkers' HTTP cache (`cacache`), a dependency walkers does not make optional. That cache only runs when a cache folder is given to walkers; Gnobbi never gives one (the tile cache is its own code, and walkers' own downloader is not used either), so the code is built but not run; it is ignored in `deny.toml` for that reason.
