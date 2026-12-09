# 104. A holder ends its terminal when its socket is gone

Status: accepted, 2026-12-09

## Context

A holder served its socket until a `Close` arrived on it. A test that deleted its temp folder without closing left the holder and its child running, with nothing able to reach them again. On 9 December 2026 the five Linux workers had 213 to 811 such holders each, 2,374 in all, and the personal Mac had 30. Some children were busy loops. An idle worker sat at load 30 on 8 cores and forked about 1,000 processes a second, and every `git worktree add` took 3 to 10 times longer. Closing every test's holders fixes the tests of today, not those still to be written.

## Decision

A holder ends its terminal when its socket is gone, because nothing can reach it again.

- The holder notes the device and inode of its socket and of its lock file when it starts serving, and checks the socket path once a second.
- Nothing at the path, or a file with another device or inode, ends the terminal as a `Close` does: a SIGHUP to the child's process group while the child runs, then the holder exits.
- A look at the path that fails for any reason other than "no such file" or "not a directory", such as a folder that is unreadable for a moment, counts as the socket still there, so a passing error never ends a live terminal.
- A holder that could not note its socket when it started takes the first file it later finds at the path as its socket. Until then only "no such file" or "not a directory" ends it.
- A holder whose child has exited checks too. It keeps the exit code only while its socket is there.
- On the way out, the holder removes the socket and then the lock file, so no socket outlasts its lock file, and each only while it is still the file the holder noted. A file that took the socket's place belongs to someone else, and is left.
- `foundryd` removes a socket only after `connect` finds its holder gone, so no live terminal loses its socket on purpose. A test that moves a live holder's socket aside for a second or more ends that holder's terminal, so such a test proves nothing about a holder that answers once the socket is back.

## Code

- `crates/foundry-holder/src/server.rs`: `run`, `serve`, `check_socket`, `socket_is_gone`, `remove_own`, `FileId`, `Terminal::end`, `WATCH_EVERY`
