# 220. Detailed sessions is one switch for the fleet

Status: accepted, 2027-01-02

## Context

Claude Code folds each command and its output into one line, and shows nothing of its thinking. A person who opens a session's terminal to see what it did has to unfold it by hand. Claude Code has two settings that show more, `verbose` and `showThinkingSummaries`. Measured with Claude Code 2.1.358, both are needed together. A Labs experiment lives in one browser, and a session's settings file is written by the daemon of the machine it starts on, which cannot read a browser.

## Decision

- **The switch is a shared setting.** `detailed_sessions` syncs to every machine with a stamp of its own, as the fleet's limits do, and waits for a coordinator that speaks `DETAILED_SESSIONS_SINCE`. Labs shows it in a section of its own, `On every machine`, apart from the experiments a browser keeps.
- **The two keys are written in one place, together.** Every kind of Claude session chooses its settings first. `show_details` then adds both keys to whichever was chosen, so a new kind of session follows the switch with no change of its own.
- **Off leaves the file as it was.** Neither key is written as `false`, so Claude Code decides as it did before.
- **The value is read at the start, and again at a resume.** The file of a running session is not written again.
- **No prompt changes.** The switch shows what Claude Code already has to show, and no session is asked to explain its thinking.

## Consequences

- Sessions that are already running keep the form they started with until they are resumed.
- A machine that has not yet synced starts sessions on the value it holds.
- Codex, Antigravity and Grok sessions, runs on Vims and the processes review-gate starts do not follow the switch.

## Code

- `crates/foundry-proto/src/messages.rs`: `DETAILED_SESSIONS_SINCE`
- `crates/foundry-proto/src/settings.rs`: `detailed_sessions`
- `crates/foundryd/src/sessions/claude.rs`: `show_details`
- `web/src/SettingsLabs.tsx`: `EveryMachine`
- `web/src/labsApi.ts`: `setDetailedSessions`
