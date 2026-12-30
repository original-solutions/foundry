# Specs

This table is where each spec's build status lives. A spec's own `Status:` line keeps its approval and review history and points here. When a spec's last issue merges, change its row.

A status is one of:

- `draft`: still being written or reviewed.
- `approved`: approved, and nothing of it is built.
- `building`: some of it is on `main`, and the rest is still to build, in open issues or held as the spec says.
- `built`: all the code it specifies is on `main`. A step that is not code, such as a setting turned on for this repo or a check run by hand, is listed under the table until it is done.

| Spec | Status | Plan | Code |
|------|--------|------|------|
| [P1: Core](P1-core.md) | built | [P1-core-plan.md](P1-core-plan.md) | `crates/foundryd/src/sessions/`, `crates/foundryd/src/sync/`, `crates/foundryd/src/store/`, `crates/foundryd/src/workspaces/`, `crates/foundryd/src/api/`, `crates/foundry-holder/`, `crates/foundry-proto/`, `web/src/` |
| [P2: Factory](P2-factory.md) | built | [P2-factory-plan.md](P2-factory-plan.md) | `crates/foundryd/src/factory/` |
| [P2c: Hosts, and the Vims host](P2c-vims-host.md) | built | none | `crates/foundryd/src/factory/vims/` |
| [P2d: Coordinator issue snapshot](P2d-issue-cache.md) | built | none | `crates/foundryd/src/factory/pass.rs`, `crates/foundryd/src/factory/github/` |
| [P2e: Vims in the pool](P2e-vims-pool.md) | built | [P2e-vims-pool-plan.md](P2e-vims-pool-plan.md) | `crates/foundryd/src/factory/vims/relay/` |
| [P2f: Overflow](P2f-overflow.md) | built | none | `crates/foundryd/src/factory/pass.rs`, `crates/foundryd/src/factory/runs/start.rs`, `crates/foundryd/src/factory/runs/mod.rs`, `crates/foundryd/src/factory/mod.rs`, `crates/foundryd/src/attention.rs`, `crates/foundryd/src/coordinator.rs`, `crates/foundry-proto/src/messages.rs`, `web/src/SettingsProjects.tsx`, `web/src/FactorySettings.tsx` |
| [P3: Settings](P3-settings.md) | built | [P3-settings-plan.md](P3-settings-plan.md) | `crates/foundryd/src/coordinator.rs`, `crates/foundryd/src/join.rs`, `crates/foundry-proto/src/settings.rs`, `web/src/SettingsPage.tsx` |
| [P4: Scheduled tasks](P4-schedules.md) | built | none | `crates/foundryd/src/schedule.rs`, `crates/foundryd/src/api/schedules.rs`, `web/src/SettingsSchedules.tsx` |
| [P5: Skill library and delivery](P5-skills.md) | built | [skills-plan.md](skills-plan.md) | `crates/foundryd/src/skills/`, `crates/foundryd/src/api/skills.rs`, `web/src/SettingsSkills.tsx` |
| [P6: Skill lessons](P6-skill-lessons.md) | built | [skills-plan.md](skills-plan.md) | `crates/foundryd/src/api/lessons.rs`, `crates/foundryd/src/lessons.rs`, `web/src/lessonsApi.ts` |
| [P2b: The review stage](P2b-review-stage.md) | building | none | `crates/foundryd/src/factory/runs/gating.rs`, `crates/foundryd/src/workspaces/` |
| [CI as the gate](ci-gate.md) | built | none | `crates/foundryd/src/factory/gate.rs`, `crates/foundryd/src/factory/config.rs`, `.github/workflows/check.yml` |
| [The gate session](gate-session.md) | built | none | `crates/foundryd/src/factory/runs/gating.rs`, `crates/foundryd/src/factory/messages.rs`, `crates/foundryd/src/workspaces/` |
| [Flow board](flow-board.md) | building | none | `web/src/App.tsx`, `web/src/flow/`, `crates/foundry-proto/src/factory.rs`, `crates/foundryd/src/factory/pass.rs` |
| [Long skill prompts](long-skill-prompts.md) | built | [skills-plan.md](skills-plan.md) | `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/mod.rs` |
| [Machine storage](machine-storage.md) | built | none | `crates/foundryd/src/storage.rs`, `crates/foundryd/src/workspaces/`, `crates/foundryd/src/store/`, `crates/foundryd/src/machine.rs`, `web/src/Machines.tsx`, `web/src/MachineStorage.tsx`, `web/src/DiskBar.tsx`, `web/src/diskStorage.ts` |
| [Manual updates](manual-updates.md) | built | none | `crates/foundryd/src/update.rs`, `web/src/UpdateChecklist.tsx` |
| [AI accounts](ai-accounts.md) | built | none | `crates/foundry-proto/src/settings.rs`, `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/claude.rs`, `web/src/NewSession.tsx` |
| [Optional gateway](optional-gateway.md) | built | none | `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/gateway.rs`, `crates/foundryd/src/daemon.rs` |
| [Pool pressure](pool-pressure.md) | built | [pool-pressure-plan.md](pool-pressure-plan.md) | `crates/foundryd/src/gateway.rs`, `crates/foundryd/src/factory/pass.rs` |
| [Project defaults](project-defaults.md) | built | none | `crates/foundry-proto/src/factory.rs`, `crates/foundryd/src/coordinator/edit_rules.rs`, `crates/foundryd/src/coordinator/merge.rs`, `crates/foundryd/src/api/factory.rs`, `web/src/SettingsProjects.tsx` |
| [Scoped session credentials](scoped-session-credentials.md) | built | [scoped-session-credentials-plan.md](scoped-session-credentials-plan.md) | `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/gateway.rs` |
| [Settled sessions](settled-sessions.md) | built | none | `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/workspaces/tidy.rs`, `crates/foundryd/src/workspaces/create.rs`, `crates/foundry-proto/src/record.rs`, `crates/foundryd/src/sync/mod.rs`, `web/src/fleet.ts`, `web/src/panes.ts`, `web/src/JumpPalette.tsx`, `web/src/TerminalPane.tsx` |
| [Settings clarity](settings-clarity.md) | built | none | `crates/foundry-proto/src/settings.rs`, `crates/foundry-proto/src/factory.rs`, `crates/foundryd/src/factory/placing.rs`, `crates/foundryd/src/factory/config.rs`, `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/api/`, `crates/foundryd/src/main.rs`, `web/src/SettingsFactory.tsx`, `web/src/SettingsDirector.tsx`, `web/src/SettingsProjects.tsx`, `web/src/SettingsSchedules.tsx`, `web/src/SettingsMachine.tsx`, `web/src/SettingsAccounts.tsx`, `web/src/Composer.tsx`, `web/src/settingSpots.ts` |
| [Stuck rounds](stuck-rounds.md) | built | none | `crates/foundryd/src/factory/pass.rs`, `crates/foundryd/src/factory/config.rs`, `crates/foundryd/src/factory/stuck_rounds.rs` |
| [Stuck runs](stuck-runs.md) | building | none | `crates/foundryd/src/factory/`, `crates/foundryd/src/sessions/`, `crates/foundry-proto/src/settings.rs`, `web/src/flow/`, `web/src/SettingsProjects.tsx` |
| [Unattended work](unattended-work.md) | built | none | `crates/foundryd/src/schedule.rs`, `crates/foundryd/src/attention.rs`, `web/src/Away.tsx` |
| [The arbiter](arbiter.md) | built | none | `crates/foundryd/src/factory/config.rs`, `crates/foundryd/src/factory/messages.rs`, `crates/foundry-proto/src/messages.rs`, `crates/foundryd/src/sessions/factory.rs`, `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/api/carry.rs`, `crates/foundryd/src/api/factory.rs`, `crates/foundryd/src/api/mod.rs`, `crates/foundryd/src/factory/placing.rs`, `crates/foundryd/src/factory/gate.rs`, `crates/foundryd/src/factory/runs/progress.rs`, `crates/foundryd/src/factory/ledger/steps.rs`, `crates/foundryd/src/factory/runs/building.rs`, `crates/foundryd/src/factory/github/read.rs`, `crates/foundryd/src/factory/credential.rs`, `crates/foundryd/src/factory/review.rs`, `crates/foundryd/src/factory/runs/gating.rs`, `crates/foundryd/src/factory/runs/gating/reviewing.rs`, `crates/foundryd/src/factory/arbiter.rs`, `crates/foundryd/src/api/arbiter.rs`, `crates/foundryd/src/factory/runs/ruling.rs` |
| [The Director](director.md) | built | none | `crates/foundryd/src/factory/`, `crates/foundryd/src/sessions/factory.rs`, `web/src/flow/NeedYou.tsx`, `web/src/SettingsPage.tsx` |
| [One Director](one-director.md) | built | none | `crates/foundryd/src/factory/`, `crates/foundryd/src/api/director_settings.rs`, `web/src/SettingsDirector.tsx`, `web/src/flow/` |
| [The Director thread](director-thread.md) | built | none | `web/src/`, `crates/foundryd/src/factory/` |
| [The Director acts](director-acts.md) | draft | none | `crates/foundryd/src/factory/`, `crates/foundryd/src/api/director_thread.rs`, `crates/foundryd/src/sessions/`, `web/src/DirectorPage.tsx` |
| [Session permissions](session-permissions.md) | built | none | `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/factory.rs`, `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/factory/placing.rs`, `crates/foundryd/src/factory/runs/resume.rs`, `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/factory/messages.rs`, `crates/foundry-proto/src/factory.rs` |
| [Machine skills](machine-skills.md) | built | none | `crates/foundryd/src/skills/`, `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/lessons.rs`, `web/src/SettingsSkills.tsx` |
| [The council](council.md) | built | none | `crates/foundryd/src/factory/council.rs`, `crates/foundryd/src/factory/runs/gating/`, `crates/foundryd/src/factory/config.rs`, `crates/foundryd/src/sessions/factory.rs`, `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/api/council_settings.rs`, `crates/foundryd/src/api/council_review.rs`, `web/src/SettingsCouncil.tsx` |
| [The merge queue](merge-queue.md) | built | none | `crates/foundryd/src/factory/`, `crates/foundry-proto/src/settings.rs`, `web/src/flow/`, `web/src/SettingsProjects.tsx` |
| [Onboarding personas](onboarding-personas.md) | building | none | `docs/install.md`, `docs/guide/`, `web/e2e/global-setup.ts`, `docs/feature-map/launch.sh`, `crates/foundry-fake-agent/`, `crates/foundryd/tests/fleet/factory/` |
| [Grok sessions](grok.md) | built | none | `crates/foundry-proto/src/factory.rs`, `crates/foundryd/src/sessions/`, `crates/foundryd/src/accounts.rs`, `web/src/SettingsAccounts.tsx`, `web/src/NewSession.tsx` |
| [Agent providers](agent-providers.md) | building | none | `crates/foundry-proto/src/factory.rs`, `crates/foundry-proto/src/settings.rs`, `crates/foundryd/src/coordinator.rs`, `crates/foundryd/src/coordinator/`, `crates/foundryd/src/sessions/`, `crates/foundryd/src/accounts.rs`, `crates/foundryd/src/secrets.rs`, `crates/foundryd/src/factory/held.rs`, `web/src/SettingsAccounts.tsx`, `web/src/NewSession.tsx` |
| [Antigravity sessions](antigravity.md) | built | none | `crates/foundry-proto/src/factory.rs`, `crates/foundryd/src/sessions/`, `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/accounts.rs`, `web/src/SettingsAccounts.tsx`, `web/src/NewSession.tsx` |
| [Splitting foundryd into crates](foundryd-crates.md) | draft | none | `crates/foundryd/src/`, `crates/foundryd/tests/module_graph.rs`, `crates/foundryd/tests/no_comments.rs` |

Steps that are not code and are still open:

- [P1: Core](P1-core.md): the acceptance run, plan task 19, has not been recorded.
- [Pool pressure](pool-pressure.md): turning `defer_bulk` on for foundry.
- [Scoped session credentials](scoped-session-credentials.md): every machine moved to `issued`; then absent `FOUNDRY_GATEWAY_KEYS` made `issued`.
- [P2e: Vims in the pool](P2e-vims-pool.md): its exit criterion on tc-supplier-portal-v2, then the one issue that deletes the supervisor and the `relay` setting (phase 5).
- [P2f: Overflow](P2f-overflow.md): its exit-criterion day on tc-supplier-portal-v2.
- [Stuck rounds](stuck-rounds.md): its 7-day trial on foundry with `stuck_rounds: 3`.
- [The gate session](gate-session.md): its exit criterion over the first 10 foundry pull requests that reach `factory:pr-open` with `review_gate` on.
- [The arbiter](arbiter.md): rulings post under the project's Director login, the one login below, or through the project's own GitHub connection when that is blank, so there is no second account and no **Arbiter** field ([one-director.md](one-director.md), M3); once the code is on every fleet machine, setting **Disputed finding** to `Rule` in Settings → Director, with Pause off. The `factory.arbiter` key in `.dw/config.yml` does not turn rulings on: it is read and ignored whatever its value, and a project whose file sets it shows the note "`factory.arbiter` is ignored. Turn rulings on in Settings → Director." in Settings → Projects ([one-director.md](one-director.md), M2).
- [The Director](director.md): once the code is on every fleet machine, setting the modes in Settings → Director. Answers and retries post through the project's own GitHub connection and need no login of their own. Rulings on review-gate findings need none either: with the **Director** field blank they post through the same connection ([arbiter.md](arbiter.md), A12). Only for a project whose rulings are to post under a login of their own: creating the director login, a dedicated account that is no person's, not one of the project's GitHub logins and not an instructor; giving it write access to the repo, as it posts rulings' settle comments on pull requests; setting its token with `foundryd secret set github:<login>` on every machine that can coordinate; and naming it in the **Director** field of Settings → Projects.
- [The council](council.md): `review: shadow` beside `review_gate: true` on foundry; the first exit criterion, then Tom's choice of `review: council`, keeping `shadow`, or dropping the council; a ruleset on `main` that requires status checks with branches up to date, with no bypass for the factory login or App; the second exit criterion, then Tom's choice of `autonomy: merge`. No issue in its Cut sets either key for Foundry.

The plans for P1, P2, P2e and P3, and [skills-plan.md](skills-plan.md), are historical cut lists: a path one of their closed tasks names may since have moved or gone. [machine-skills.md](machine-skills.md) (#1908 to #1911) replaces P5's library and P6's write-back.
