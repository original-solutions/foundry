# 103. The owner redraws a terminal for its viewer

Status: accepted, 2026-12-09

## Context

The holder keeps the raw bytes a terminal wrote, up to 8 MiB, and a viewer replayed them all to rebuild the screen. Claude Code draws on the alternate screen, which has no scrollback, so those bytes are thousands of redraws of one screen. Opening a session on another machine sent them all as hex over a 111 ms link: 1.3 to 13 seconds for sessions of 0.2 to 7.8 MB. A switch between sessions must take under a second.

## Decision

A viewer says the size of its screen when it attaches, in the socket's `cols` and `rows`, and the opener passes it on in the optional `size` of `PeerMessage::Relay`. The machine that owns the terminal replays the kept bytes at that size in `alacritty_terminal` and sends what they leave: the scrollback, the screen, the screen under an alternate one, the cursor, the modes, the scroll region, the palette and the links. The 7.8 MB session becomes 2.5 KB. The holder still keeps raw bytes, so a holder started by an older build is redrawn too.

- `unfinished` finds an escape sequence or character the kept bytes end inside, and it goes out as it is, last, because the live bytes that follow finish it.
- `Term` does not expose its scroll region. `redraw` turns on origin mode, where the first and last row the cursor can reach are the region's.
- `NeverHeld` applies a synchronized update as it arrives, as xterm.js parses it. Kept bytes that end inside one would otherwise lose it.
- A cursor move follows each wide or combining character, because xterm.js and `alacritty_terminal` disagree on the width of some of them.
- A redraw that is no smaller than the kept bytes, or that fails, sends the kept bytes.
- A size wider than 500 columns or taller than 300 rows is not drawn, and its viewer gets the kept bytes. A daemon draws one screen at a time, and a redraw keeps its turn until it ends, even when its viewer has left. A daemon never holds more than one redrawn terminal, of at most 500 columns by 300 rows with 10,000 lines of scrollback.
- `RedrawCache` keeps the last 32 redraws, keyed by the kept bytes' SHA-256 and length and the size, and no more than 8 MiB of redrawn bytes in all. Viewers that attach with the same bytes and size share one redraw: the first one draws, and the rest wait for it and get its result. A redraw that has its turn finishes and is shared even when its viewer left; a viewer that leaves while still waiting for the turn draws nothing, and a viewer still waiting draws instead. The bytes are hashed off the async workers. A redraw that failed is not kept. New output changes the kept bytes and so the key, so a stale screen is never sent.
- An opener that sends a size also reads a deflated snapshot, so the owner deflates it and marks the frame `deflated`. An opener that sends none gets the kept bytes, plain. An older owner ignores the size and sends them plain, which a newer opener reads.

`alacritty_terminal` was chosen over `vt100` because `vt100` drops hyperlinks, strikethrough and underline styles.

## Code

- `crates/foundryd/src/redraw.rs`: `redrawn`, `redraw`, `unfinished`, `NeverHeld`, `drawable`, `RedrawCache`
- `crates/foundryd/src/terminals.rs`: `Open::redrawn`
- `crates/foundryd/src/sync/relay.rs`: `serve`, `open_terminal`
- `crates/foundryd/src/api/terminals.rs`: `Viewer`
- `crates/foundry-proto/src/messages.rs`: `TerminalSize`
- `web/src/TerminalPane.tsx`: `TerminalPane`
