import { ESLint, RuleTester, type Rule } from "eslint";
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import tseslint from "typescript-eslint";
import { describe, expect, it } from "vitest";
import oneRuleOwners, { FAKE_DAEMON, OWNERS } from "./one-rule-owners.js";

RuleTester.describe = describe;
RuleTester.it = it;

const tester = new RuleTester({
  languageOptions: {
    parser: tseslint.parser,
    parserOptions: { ecmaFeatures: { jsx: true } },
  },
});

const rule = oneRuleOwners as unknown as Rule.RuleModule;
const elsewhere = "/repo/web/src/fleet.ts";
const ended = [{ messageId: "ended" }];

tester.run("one-rule-owners: session ended", rule, {
  valid: [
    { code: "const done = s === 'finished';", filename: elsewhere },
    { code: "const bad = s === 'failed' || s === 'stuck';", filename: elsewhere },
    { code: "const glyphs = ['done', 'failed'];", filename: elsewhere },
    { code: "const at = glyph === 'done' || glyph === 'failed';", filename: elsewhere },
    { code: "const label = { finished: 'Ended', failed: 'Failed' };", filename: elsewhere },
    { code: "switch (s) { case 'finished': a(); break; case 'failed': b(); break; }", filename: elsewhere },
    { code: "type Over = 'finished' | 'failed';", filename: elsewhere },
    { code: "const x = s === 'finished'; const y = t === 'failed';", filename: elsewhere },
    { code: "const x = run.step === 'failed' || session.state === 'finished';", filename: elsewhere },
    { code: "const x = a === 'failed' ? 1 : b === 'finished' ? 2 : 3;", filename: elsewhere },
    { code: "export const sessionEnded = (s: string) => s === 'finished' || s === 'failed';", filename: "/repo/web/src/labels.ts" },
  ],
  invalid: [
    { code: "if (relay) return relay.state !== \"finished\" && relay.state !== \"failed\";", filename: elsewhere, errors: ended },
    { code: "const gone = state === undefined ? x : state === \"failed\" || state === \"finished\";", filename: elsewhere, errors: ended },
    { code: "const e = session.state === 'failed' || session.state === 'finished';", filename: elsewhere, errors: ended },
    { code: "const e = s == 'finished' || s == 'failed';", filename: elsewhere, errors: ended },
    { code: "const e = 'finished' === s || 'failed' === s;", filename: elsewhere, errors: ended },
    { code: "const e = s === `finished` || s === `failed`;", filename: elsewhere, errors: ended },
    { code: "const e = ok && (s === 'finished' || s === 'failed');", filename: elsewhere, errors: ended },
    { code: "const e = a || s === 'finished' || b || s === 'failed';", filename: elsewhere, errors: ended },
    { code: "const e = ['finished', 'failed'].includes(s);", filename: elsewhere, errors: ended },
    { code: "const e = new Set([\"failed\", \"stuck\", \"finished\"]);", filename: elsewhere, errors: ended },
    { code: "switch (s) { case 'finished': case 'failed': return true; }", filename: elsewhere, errors: ended },
    { code: "const e = s === 'finished' ? true : s === 'failed' ? true : false;", filename: elsewhere, errors: ended },
    { code: "const e = s === 'finished' || s === 'failed';", filename: "/repo/web/src/labels.test.ts", errors: ended },
    { code: "const e = s === 'finished' || s === 'failed';", filename: "/repo/web/src/other/labels.ts", errors: ended },
  ],
});

const workspaceName = [{ messageId: "workspaceName" }];

tester.run("one-rule-owners: factory workspace names", rule, {
  valid: [
    { code: "const name = runWorkspace(parts);", filename: elsewhere },
    { code: "const f = 'facts/1'; const g = 'face/2'; const h = /^fact\\//;", filename: elsewhere },
    { code: "const name = `fac/${issue}-${attempt}`; const gate = /^(fac\\/\\d+-\\d+)-g(\\d+)$/;", filename: "/repo/web/src/factory.ts" },
  ],
  invalid: [
    { code: "gates.set(`${status.project}/fac/${parts.issue}-${parts.attempt}`, mark);", filename: elsewhere, errors: workspaceName },
    { code: "const GATE_NAME = /^(fac\\/\\d+-\\d+)-g\\d+$/;", filename: elsewhere, errors: workspaceName },
    { code: "const name = new RegExp(`^fac/${parts.issue}-${parts.attempt}-g(\\\\d+)$`);", filename: elsewhere, errors: workspaceName },
    { code: "const name = new RegExp('^fac\\\\/\\\\d+');", filename: elsewhere, errors: workspaceName },
    { code: "const isRun = name.startsWith('fac/');", filename: elsewhere, errors: workspaceName },
    { code: "const name = 'fac/' + issue + '-' + attempt;", filename: elsewhere, errors: workspaceName },
    { code: "const el = <span title='fac/12-1' />;", filename: "/repo/web/src/Board.tsx", errors: workspaceName },
    { code: "const el = <span>fac/12-1</span>;", filename: "/repo/web/src/Board.tsx", errors: workspaceName },
    { code: "const name = `fac/${issue}-${attempt}`;", filename: "/repo/web/src/factory.test.ts", errors: workspaceName },
  ],
});

const runStep = [{ messageId: "runStep" }];

tester.run("one-rule-owners: run lifecycle steps", rule, {
  valid: [
    { code: "const lane = stepStage(run);", filename: elsewhere },
    { code: "const busy = card.column !== 'building' && card.column !== 'gate';", filename: elsewhere },
    { code: "const order = ['needs', 'working', 'triage', 'building', 'gate', 'review', 'quiet'];", filename: elsewhere },
    { code: "if (step === 'branch') go();", filename: elsewhere },
    { code: "const named = ATTEMPT_STEP.exec(data.step);", filename: elsewhere },
    { code: "const words = { building: 'Building', triage: 'Triage' };", filename: elsewhere },
    { code: "const lane = lanes.includes(card.lane);", filename: elsewhere },
    { code: "const steps = run.steps === 'building' || stepper.step2 === 'triage';", filename: elsewhere },
    { code: "const label = <span title='claims paused' />;", filename: "/repo/web/src/Board.tsx" },
    { code: "const merged = finished.outcome === 'pr-open';", filename: elsewhere },
    { code: "const foreign = f.state === 'claimed';", filename: elsewhere },
    { code: "const outcomes = { 'pr-open': 'Opened a PR', stuck: 'Stuck' };", filename: elsewhere },
    { code: "const states = ['claimed', 'open'];", filename: elsewhere },
    { code: "const fixture = { outcome: 'pr-open', state: 'claimed' };", filename: elsewhere },
    { code: "const run = { run: id, step: 'building' };", filename: elsewhere },
    { code: "export const PR_OPEN = 'pr-open'; export const inReview = (run) => run.step === PR_OPEN; const x = run.step === 'building'; switch (run.step) { case 'claimed': case 'triage': return 1; }", filename: "/repo/web/src/factory.ts" },
  ],
  invalid: [
    { code: "if (row.run.step === 'building') stop();", filename: elsewhere, errors: runStep },
    { code: "const dead = rows.filter((r) => r.dead && r.run.step === \"building\");", filename: elsewhere, errors: runStep },
    { code: "const now = run?.step === 'building' && !run.gating;", filename: elsewhere, errors: runStep },
    { code: "const now = 'triage' !== run.item.step;", filename: elsewhere, errors: runStep },
    { code: "const now = run.item.step == `building`;", filename: elsewhere, errors: runStep },
    { code: "const step = run.step; const now = step === 'triage';", filename: elsewhere, errors: runStep },
    { code: "const r = run.item.step === 'pr-open' ? 'merge' : undefined;", filename: elsewhere, errors: [{ messageId: "runStep" }] },
    { code: "switch (run.step) { case 'triage': return 'triage'; }", filename: elsewhere, errors: runStep },
    { code: "switch (run.step) { case 'claimed': case 'triage': return 'triage'; }", filename: elsewhere, errors: runStep },
    { code: "switch (run.step) { case 'pr-open': return 'merge'; }", filename: elsewhere, errors: runStep },
    { code: "const now = run.step === 'claimed';", filename: elsewhere, errors: runStep },
    { code: "const BUILDING_STEPS = ['claimed', 'triage', 'building'];", filename: elsewhere, errors: runStep },
    { code: "const mark = { run: id, step: 'pr-open' };", filename: elsewhere, errors: runStep },
    { code: "const mark = { run: id, step: `pr-open` };", filename: elsewhere, errors: runStep },
    { code: "const mark = { run: id, step: 'claimed' };", filename: elsewhere, errors: runStep },
    { code: "const mark = { run: id, 'step': 'pr-open' };", filename: elsewhere, errors: runStep },
    { code: "const LATE = ['building', 'pr-open'];", filename: elsewhere, errors: runStep },
    { code: "const lane = BUILDING_STEPS.includes(run.item.step);", filename: elsewhere, errors: runStep },
    { code: "const lane = STEPS.has(run?.step);", filename: elsewhere, errors: runStep },
    { code: "const lane = STEPS.indexOf(r.run.step) >= 0;", filename: elsewhere, errors: runStep },
    { code: "const word = stepWords[run.step];", filename: elsewhere, errors: runStep },
    { code: "const word = stepWords[run?.step ?? ''];", filename: elsewhere, errors: runStep },
    { code: "const lane = STEPS.includes(run.step ?? '');", filename: elsewhere, errors: runStep },
    { code: "const now = (run.step ?? '') === 'building';", filename: elsewhere, errors: runStep },
    { code: "const now = run.step! === 'building';", filename: elsewhere, errors: runStep },
    { code: "const now = (run.step as string) === 'triage';", filename: elsewhere, errors: runStep },
    { code: "const now = run['step'] === 'building';", filename: elsewhere, errors: runStep },
    { code: "const known = run.step in WORDS;", filename: elsewhere, errors: runStep },
    { code: "const known = Object.hasOwn(WORDS, run.step);", filename: elsewhere, errors: runStep },
    { code: "if (run.step === 'building') stop();", filename: "/repo/web/src/factory.test.ts", errors: runStep },
    { code: "if (run.step === 'building') stop();", filename: "/repo/web/src/flow/factory.ts", errors: runStep },
  ],
});

const relayState = [{ messageId: "relayState" }];
const board = "/repo/web/src/Board.tsx";

tester.run("one-rule-owners: a relay session's shown state", rule, {
  valid: [
    { code: "const state = relayState(session, machines);", filename: board },
    { code: "if (state === 'unreachable') return sessionLabel.unreachable;", filename: board },
    { code: "const off = m.status === 'offline';", filename: board },
    { code: "const word = { away: 'unreachable' };", filename: board },
    { code: "const shown = unreachable ? 'away' : state;", filename: board },
    { code: "export const relayState = (s, ms) => (s.state === 'unreachable' || owner(s, ms)?.status === 'offline' ? 'unreachable' : s.state);", filename: "/repo/web/src/fleet.ts" },
  ],
  invalid: [
    { code: "const unreachable = session.state === \"unreachable\" || machine?.status === \"offline\";", filename: board, errors: relayState },
    { code: "const unreachable = session.state === 'unreachable' || machines.find((m) => m.id === session.owner)?.status === 'offline';", filename: board, errors: relayState },
    { code: "const gone = 'offline' === machine.status || 'unreachable' === s.state;", filename: board, errors: relayState },
    { code: "const gone = ok && (machine.status === `offline` || s.state === `unreachable`);", filename: board, errors: relayState },
    { code: "const state = unreachable ? \"unreachable\" : session.state;", filename: board, errors: relayState },
    { code: "const state = live ? session.state : 'unreachable';", filename: board, errors: relayState },
    { code: "const glyph = sessionGlyph[unreachable ? `unreachable` : session.state];", filename: board, errors: relayState },
    { code: "const state = unreachable ? 'unreachable' : s.state;", filename: "/repo/web/src/fleet.test.ts", errors: relayState },
  ],
});

const upNext = [{ messageId: "upNext" }];
const strip = "/repo/web/src/flow/SlotsStrip.tsx";

tester.run("one-rule-owners: Up next and blocked", rule, {
  valid: [
    { code: "const ready = upNext(status).filter((e) => !readyBlocked(e));", filename: strip },
    { code: "const blockers = card.blocked ? (card.ready.blocked_by ?? []) : []; const n = blockers.length;", filename: strip },
    { code: "const n = status.ready.length;", filename: strip },
    { code: "const taker = list.find((t) => t.ready);", filename: strip },
    { code: "export const readyBlocked = (e) => e.blockers_read !== false && (e.blocked_by?.length ?? 0) > 0; export const upNext = (s) => s.ready.filter((e) => !taken.has(e.issue));", filename: "/repo/web/src/factory.ts" },
  ],
  invalid: [
    { code: "const free = ready.filter((entry) => (entry.blocked_by ?? []).length === 0).length;", filename: strip, errors: upNext },
    { code: "const b = entry.blockers_read !== false && (entry.blocked_by?.length ?? 0) > 0;", filename: strip, errors: [{ messageId: "upNext" }, { messageId: "upNext" }] },
    { code: "const b = entry.blocked_by!.length > 0;", filename: strip, errors: upNext },
    { code: "const b = entry['blockers_read'];", filename: strip, errors: upNext },
    { code: "return status.ready.filter((entry) => !taken.has(entry.issue));", filename: strip, errors: upNext },
    { code: "const cards = status.ready\n  .filter((entry) => !taken.has(entry.issue))\n  .map(card);", filename: strip, errors: upNext },
    { code: "const left = s?.ready?.filter(open);", filename: strip, errors: upNext },
    { code: "const b = (entry.blocked_by ?? []).length;", filename: "/repo/web/src/factory.test.ts", errors: upNext },
  ],
});

const machinesView = "/repo/web/src/Machines.tsx";

tester.run("one-rule-owners: fleet-wide machine rules", rule, {
  valid: [
    { code: "const n = offlineCount(machines); const r = rankedMachines(machines); const w = waitingReleases(machines);", filename: machinesView },
    { code: "const away = status === 'offline';", filename: machinesView },
    { code: "const off = machines.some((m) => m.status === 'offline');", filename: machinesView },
    { code: "const said = rooms.filter((r) => r.kind !== 'offline');", filename: machinesView },
    { code: "const s = list.sort((a, b) => a.name.localeCompare(b.name));", filename: machinesView },
    { code: "const ok = m.listed && m.status === 'online';", filename: machinesView },
    { code: "const some = m.listed && items.some((i) => i.update_ready);", filename: machinesView },
    { code: "const s = groups.sort((a, b) => a.items.filter((i) => i.rank).length - b.items.length);", filename: machinesView },
    { code: "const tag = machine.sample?.update_ready ?? undefined;", filename: machinesView },
    { code: "export const offlineCount = (ms) => ms.filter((m) => m.status === 'offline').length; export const rankedMachines = (ms) => ms.filter((m) => m.rank !== undefined).sort((a, b) => a.rank - b.rank); export const waitingReleases = (ms) => ms.flatMap((m) => (m.listed && m.sample?.update_ready ? [m] : []));", filename: "/repo/web/src/fleet.ts" },
  ],
  invalid: [
    { code: "const offline = machines.filter((m) => m.status === \"offline\").length;", filename: machinesView, errors: [{ messageId: "offline" }] },
    { code: "const offline = input.machines.filter(({ status }) => 'offline' == status).length;", filename: machinesView, errors: [{ messageId: "offline" }] },
    { code: "const on = machines.filter(function (m) { return m.status !== `offline`; });", filename: machinesView, errors: [{ messageId: "offline" }] },
    { code: "const ranked = machines.filter((m) => m.rank !== undefined).sort((a, b) => a.rank! - b.rank!);", filename: machinesView, errors: [{ messageId: "ranked" }] },
    { code: "const ranked = [...machines].sort((a, b) => (a['rank'] ?? 0) - (b['rank'] ?? 0));", filename: machinesView, errors: [{ messageId: "ranked" }] },
    { code: "const ranked = machines.toSorted((a, b) => a.rank - b.rank);", filename: machinesView, errors: [{ messageId: "ranked" }] },
    { code: "const waiting = machines.some((m) => m.listed && m.sample?.update_ready);", filename: machinesView, errors: [{ messageId: "releases" }] },
    { code: "const w = machines.flatMap((m) => (m.listed && m.sample?.update_ready ? [{ machine: m, tag: m.sample.update_ready }] : []));", filename: machinesView, errors: [{ messageId: "releases" }] },
    { code: "const w = ok && m.sample!.update_ready && m.listed;", filename: machinesView, errors: [{ messageId: "releases" }] },
    { code: "const offline = machines.filter((m) => m.status === 'offline').length;", filename: "/repo/web/src/fleet.test.ts", errors: [{ messageId: "offline" }] },
  ],
});

const card = "/repo/web/src/WorkspaceCard.tsx";

tester.run("one-rule-owners: checks pending and quiet rows", rule, {
  valid: [
    { code: "const poll = checksPending(query.state.data); const q = quietGlyph(row.glyph);", filename: card },
    { code: "if (pr.checks === 'pending') return 'Checks running';", filename: card },
    { code: "const open = s.pr.state === 'open' && s.pr.checks === 'failing';", filename: card },
    { code: "const quiet = glyph === 'done' || other === 'away';", filename: card },
    { code: "const end = glyph === 'done' || glyph === 'failed' ? 'clear' : 'end';", filename: card },
    { code: "export const checksPending = (s) => s?.pr?.state === 'open' && s.pr.checks === 'pending';", filename: "/repo/web/src/shippingRead.ts" },
    { code: "export const quietGlyph = (glyph) => glyph === 'done' || glyph === 'away';", filename: "/repo/web/src/labels.ts" },
  ],
  invalid: [
    { code: "const pending = (s) => s?.pr?.state === \"open\" && s.pr.checks === \"pending\";", filename: card, errors: [{ messageId: "checksPending" }] },
    { code: "const p = query.state.data?.pr?.state === 'open' && query.state.data.pr.checks === 'pending';", filename: card, errors: [{ messageId: "checksPending" }] },
    { code: "const p = 'pending' === pr.checks && 'open' === pr.state && on;", filename: card, errors: [{ messageId: "checksPending" }] },
    { code: "const quiet = row.glyph === \"done\" || row.glyph === \"away\";", filename: card, errors: [{ messageId: "quietGlyph" }] },
    { code: "const c = `${r.glyph === 'away' || r.glyph === 'done' ? 'dim' : ''}`;", filename: card, errors: [{ messageId: "quietGlyph" }] },
    { code: "const q = ['done', 'away'].includes(glyph);", filename: card, errors: [{ messageId: "quietGlyph" }] },
    { code: "const quiet = glyph === 'done' || glyph === 'away';", filename: "/repo/web/src/labels.test.ts", errors: [{ messageId: "quietGlyph" }] },
  ],
});

const attentionCall = [{ messageId: "attentionCall" }];
const attentionOwner = "/repo/web/src/attention/attention.ts";
const attentionReader = "/repo/web/src/flow/board.ts";

tester.run("one-rule-owners: the attention routes", rule, {
  valid: [
    { code: "const items = await allAttention();", filename: attentionReader },
    { code: "const a = get('/api/attentions'); const b = get('/api/attention-log'); const c = 'api/attention';", filename: attentionReader },
    { code: "const json = await get(\"/api/attention\");", filename: attentionOwner },
    { code: "const r = await post(`/api/attention/${encodeURIComponent(id)}/dismiss`);", filename: attentionOwner },
    { code: "const routes = { \"/api/attention\": () => json(200, { items: [] }) };", filename: `/repo/web/${FAKE_DAEMON}` },
  ],
  invalid: [
    { code: "const json = await get(\"/api/attention\");", filename: attentionReader, errors: attentionCall },
    { code: "const json = await get('/api/attention');", filename: attentionReader, errors: attentionCall },
    { code: "const json = await get(`/api/attention`);", filename: attentionReader, errors: attentionCall },
    { code: "const json = await get('/api/attention?all=1');", filename: attentionReader, errors: attentionCall },
    { code: "const r = await post(`/api/attention/${id}/retry`);", filename: attentionReader, errors: attentionCall },
    { code: "const r = await fetch(`${base}/api/attention/${id}/dismiss`);", filename: attentionReader, errors: attentionCall },
    { code: "const path = '/api/attention'; const json = await get(path);", filename: attentionReader, errors: attentionCall },
    { code: "const json = await get('/api/attention');", filename: "/repo/web/src/attention/AttentionList.tsx", errors: attentionCall },
    { code: "const json = await get('/api/attention');", filename: "/repo/web/src/flow/attention.ts", errors: attentionCall },
    { code: "const routes = { \"/api/attention\": () => json(200, { items: [] }) };", filename: "/repo/web/src/other/test-utils.tsx", errors: attentionCall },
  ],
});

const copyCommand = [{ messageId: "copyCommand" }];

tester.run("one-rule-owners: copying a command", rule, {
  valid: [
    { code: "const { copied, command, copy } = useCopyCommand();", filename: elsewhere },
    { code: "await navigator.clipboard.writeText(url);", filename: elsewhere },
    { code: "range.selectNodeContents(command.current);", filename: "/repo/web/src/useCopyCommand.ts" },
  ],
  invalid: [
    { code: "if (command.current) range.selectNodeContents(command.current);", filename: elsewhere, errors: copyCommand },
    { code: "document.createRange()['selectNodeContents'](node);", filename: elsewhere, errors: copyCommand },
    { code: "range?.selectNodeContents(node);", filename: "/repo/web/src/other/useCopyCommand.ts", errors: copyCommand },
  ],
});

const listeners = [{ messageId: "listeners" }];

tester.run("one-rule-owners: a store's listeners", rule, {
  valid: [
    { code: "const { subscribe, tell } = createListeners();", filename: elsewhere },
    { code: "const shown = new Set<string>();", filename: elsewhere },
    { code: "const checks = new Set<(id: string) => boolean>();", filename: elsewhere },
    { code: "const listeners = new Set<() => void>();", filename: "/repo/web/src/listeners.ts" },
  ],
  invalid: [
    { code: "const listeners = new Set<() => void>();", filename: elsewhere, errors: listeners },
    { code: "interface Clock { heard: Set<() => void> }", filename: elsewhere, errors: listeners },
    { code: "const waiting: Set<() => void> = new Set();", filename: "/repo/web/src/flow/listeners.ts", errors: listeners },
  ],
});

const timeLimit = [{ messageId: "timeLimit" }];

tester.run("one-rule-owners: giving up on a request", rule, {
  valid: [
    { code: "const answer = await within(WAIT_MS, signal, (signal) => post(path, body, { signal }));", filename: elsewhere },
    { code: "sending.current?.abort();", filename: elsewhere },
    { code: "setTimeout(() => setCopied(false), 2000);", filename: elsewhere },
    { code: "post(path, body, { signal: AbortSignal.timeout(ms) });", filename: elsewhere },
    { code: "const timer = setTimeout(() => stop.abort(), ms);", filename: "/repo/web/src/api.ts" },
  ],
  invalid: [
    { code: "const timer = setTimeout(() => { late = true; stop.abort(); }, USAGE_WAIT_MS);", filename: elsewhere, errors: timeLimit },
    { code: "window.setTimeout(() => stop['abort'](), 10);", filename: elsewhere, errors: timeLimit },
    { code: "setTimeout(stop.abort, 10);", filename: elsewhere, errors: timeLimit },
    { code: "const timer = setTimeout(() => stop.abort(), ms);", filename: "/repo/web/src/flow/api.ts", errors: timeLimit },
  ],
});

const workspaceIn = [{ messageId: "workspaceIn" }];
const outside = "/repo/web/src/Peek.tsx";

tester.run("one-rule-owners: a workspace by its id", rule, {
  valid: [
    { code: "const found = workspaceIn(machines, id);", filename: outside },
    { code: "const all = machines.flatMap((m) => m.workspaces);", filename: outside },
    { code: "machine.workspaces.find((w) => w.id === id);", filename: outside },
    { code: "machines.flatMap((m) => m.workspaces).find((w) => w.sessions.some((s) => s.id === landing));", filename: outside },
    { code: "machines.flatMap((m) => m.workspaces.flatMap((w) => w.sessions)).find((s) => s.id === started);", filename: outside },
    { code: "cards.find((c) => c.workspaces.some((w) => w.workspace.id === settled.workspaceId));", filename: outside },
    { code: "card.workspaces.find((w) => w.machine?.workspaces.some((x) => x.id === w.workspace.id) === true);", filename: outside },
    { code: "machines.find((m) => m.workspaces.some((w) => w.id === id));", filename: "/repo/web/src/fleet.ts" },
  ],
  invalid: [
    { code: "machines.flatMap((m) => m.workspaces).find((w) => w.id === changesOf.workspace);", filename: outside, errors: workspaceIn },
    { code: "machines.flatMap((m) => m.workspaces).some(({ id: _, ...w }) => id === w.id);", filename: outside, errors: workspaceIn },
    { code: "machines.find((m) => m.workspaces.some((w) => w.id === id));", filename: outside, errors: workspaceIn },
    { code: "machines.find((m) => { return m.workspaces.some((w) => id === w.id); });", filename: "/repo/web/src/flow/fleet.ts", errors: workspaceIn },
  ],
});

const sendsNow = [{ messageId: "sendsNow" }];

tester.run("one-rule-owners: the keys that send", rule, {
  valid: [
    { code: "if (sendsNow(event)) submit();", filename: elsewhere },
    { code: "if (event.key === 'Enter' && !event.shiftKey) submit();", filename: elsewhere },
    { code: "if (event.metaKey || event.ctrlKey || event.altKey) leave();", filename: elsewhere },
    { code: "const sends = e.key === 'Enter' && (e.metaKey || e.ctrlKey);", filename: "/repo/web/src/shortcut.ts" },
  ],
  invalid: [
    { code: "if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) submit();", filename: elsewhere, errors: sendsNow },
    { code: "if (event.defaultPrevented || event.key !== 'Enter' || !(event.metaKey || event.ctrlKey)) leave();", filename: elsewhere, errors: sendsNow },
    { code: "const sends = (e.ctrlKey || e.metaKey) && 'Enter' === e.key;", filename: "/repo/web/src/flow/shortcut.ts", errors: sendsNow },
  ],
});

const icon = [{ messageId: "icon" }];
const drawn = "/repo/web/src/Toasts.tsx";

tester.run("one-rule-owners: the close, more, sun and moon icons", rule, {
  valid: [
    { code: 'const x = <CloseIcon size="size-3.5" />;', filename: drawn },
    { code: 'const x = <path d="M4 4l8 8" />;', filename: drawn },
    { code: 'const x = <circle cx="4" cy="12.5" r="1.25" />;', filename: drawn },
    { code: 'const x = <circle cx={at} cy="8" {...rest} />;', filename: drawn },
    { code: 'const x = <path d="M4 4l8 8M12 4l-8 8" />;', filename: "/repo/web/src/icons.tsx" },
  ],
  invalid: [
    { code: 'const x = <path d="M4 4l8 8M12 4l-8 8" strokeLinecap="round" />;', filename: drawn, errors: icon },
    { code: 'const x = <path d={"M4 4l8 8 M12 4l-8 8"} />;', filename: drawn, errors: icon },
    { code: 'const x = <circle cx="12.5" cy="8" r="1.25" />;', filename: drawn, errors: icon },
    { code: 'const x = <path d="M8 1.5v1.5M8 13v1.5M1.5 8H3" strokeLinecap="round" />;', filename: drawn, errors: icon },
    { code: 'const x = <path d="M13.5 9.6A5.75 5.75 0 0 1 6.4 2.5a5.75 5.75 0 1 0 7.1 7.1Z" />;', filename: drawn, errors: icon },
    { code: "const x = <circle cy={8} cx={12.5} r={1.25} />;", filename: "/repo/web/src/flow/icons.tsx", errors: icon },
  ],
});

const offlineName = [{ messageId: "offlineName" }];

tester.run("one-rule-owners: the name of a machine that is offline", rule, {
  valid: [
    { code: "offlineNamed(machine.name, machine.status === 'offline');", filename: drawn },
    { code: "const said = `${name} is offline`;", filename: drawn },
    { code: "const said = `${name} (offline)`;", filename: "/repo/web/src/fleet.ts" },
  ],
  invalid: [
    { code: "const said = m.online ? m.name : `${m.name} (offline)`;", filename: drawn, errors: offlineName },
    { code: 'const said = m.name + " (offline)";', filename: "/repo/web/src/flow/fleet.ts", errors: offlineName },
    { code: "const x = <option>{m.name} (offline)</option>;", filename: drawn, errors: offlineName },
  ],
});

const repeatOptions = [{ messageId: "repeatOptions" }];

tester.run("one-rule-owners: how often a schedule repeats", rule, {
  valid: [
    { code: 'const x = <select><option value="">Don\'t repeat</option><RepeatOptions /></select>;', filename: drawn },
    { code: 'const x = <option value="weekday">Weekdays</option>;', filename: "/repo/web/src/ScheduleFields.tsx" },
  ],
  invalid: [
    { code: 'const x = <option value="weekday">Weekdays</option>;', filename: drawn, errors: repeatOptions },
    { code: 'const x = <option value={"weekday"}>Mon to Fri</option>;', filename: drawn, errors: repeatOptions },
  ],
});

const lineCounts = [{ messageId: "lineCounts" }];

tester.run("one-rule-owners: the lines a change adds and removes", rule, {
  valid: [
    { code: "const x = <LineCounts added={t.added} removed={t.removed} />;", filename: drawn },
    { code: 'const x = <span className={file.removed ? "line-through" : "text-neutral-600"}>{file.path}</span>;', filename: drawn },
    { code: 'const x = <span className="text-red-400">−{file.removed}</span>;', filename: drawn },
    { code: 'const x = <span className={t.removed ? "text-red-400" : "text-neutral-600"}>−{t.removed}</span>;', filename: "/repo/web/src/LineCounts.tsx" },
  ],
  invalid: [
    { code: 'const x = <span className={t.removed ? "text-red-400" : "text-neutral-600"}>−{t.removed}</span>;', filename: drawn, errors: lineCounts },
    { code: 'const x = <span className={file.removed! ? `font-mono text-red-400` : "text-neutral-600"} />;', filename: "/repo/web/src/flow/LineCounts.tsx", errors: lineCounts },
  ],
});

const web = join(import.meta.dirname, "..");
const sources = (dir: string): string[] =>
  readdirSync(join(web, dir), { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? sources(`${dir}${e.name}/`) : /\.tsx?$/.test(e.name) ? [`${dir}${e.name}`] : []));

const unsaved = [{ messageId: "unsaved" }];

tester.run("one-rule-owners: unsaved changes", rule, {
  valid: [
    { code: "const stale = useUnsaved(changes, (key) => draft.moved.has(key));", filename: elsewhere },
    { code: "const on = clearing && moved.has(key);", filename: elsewhere },
    { code: "const left = keys.filter((key) => removed.has(key));", filename: elsewhere },
    { code: "useBlocker({ disabled: !dirty }); const stale = keys.filter((key) => moved.has(key));", filename: "/repo/web/src/ReviewBar.tsx" },
  ],
  invalid: [
    { code: "const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));", filename: elsewhere, errors: unsaved },
    { code: "const stale = changes.map((c) => c.key).filter((key) => unseen || draft.moved.has(key));", filename: elsewhere, errors: unsaved },
    { code: "const stale = changes.filter((c) => { return moved.has(c.key); });", filename: elsewhere, errors: unsaved },
    { code: "const stale = changes.flatMap((c) => (moved.has(c.key) ? [c.key] : []));", filename: elsewhere, errors: unsaved },
    { code: "useBlocker({ disabled: !dirty });", filename: elsewhere, errors: unsaved },
  ],
});

const reorderGrip = [{ messageId: "reorderGrip" }];

tester.run("one-rule-owners: the reorder grip", rule, {
  valid: [
    { code: "const grip = <ReorderGrip id={id} reorder={reorder} />;", filename: "/repo/web/src/fleet.tsx" },
    { code: "if (row) e.dataTransfer?.setDragImage(row, 0, 0);", filename: "/repo/web/src/ReorderGrip.tsx" },
  ],
  invalid: [
    { code: "if (row) e.dataTransfer?.setDragImage(row, 0, 0);", filename: elsewhere, errors: reorderGrip },
    { code: "e.dataTransfer.setDragImage(row, 0, 0);", filename: elsewhere, errors: reorderGrip },
  ],
});

const pageKey = [{ messageId: "pageKey" }];

tester.run("one-rule-owners: page keys", rule, {
  valid: [
    { code: "useEffect(() => { window.addEventListener('keydown', listen); }, []);", filename: elsewhere },
    { code: "useLayoutEffect(() => { window.addEventListener('resize', listen); }, []);", filename: elsewhere },
    { code: "useLayoutEffect(() => { window.addEventListener('keydown', listener); }, []);", filename: "/repo/web/src/shortcut.ts" },
  ],
  invalid: [{ code: "useLayoutEffect(() => { const listener = (e) => run(e); window.addEventListener(\"keydown\", listener); return () => window.removeEventListener(\"keydown\", listener); }, []);", filename: elsewhere, errors: pageKey }],
});

describe("one-rule-owners in web/eslint.config.js", () => {
  it("names owner files that exist", () => {
    expect(Object.values(OWNERS).length).toBeGreaterThan(0);
    for (const owner of [...Object.values(OWNERS), FAKE_DAEMON]) expect(existsSync(join(web, owner)), owner).toBe(true);
  });

  it.each(["src/x.ts", "src/x.tsx", "src/placement/x.tsx"])("runs on %s", async (filePath) => {
    const [result] = await new ESLint({ cwd: web }).lintText("export const e = (s: string) => s === 'finished' || s === 'failed';\n", { filePath });
    expect(result.messages.map((m) => m.ruleId)).toContain("foundry/one-rule-owners");
  });

  it("is on for every web source file but tests and generated types", async () => {
    const eslint = new ESLint({ cwd: web });
    const files = sources("src/");
    expect(files.length).toBeGreaterThan(100);
    const on = async (file: string) => (await eslint.calculateConfigForFile(file))?.rules?.["foundry/one-rule-owners"]?.[0] === 2;
    const expected = (file: string) => !/\.test\.tsx?$/.test(file) && !file.startsWith("src/generated/");
    const wrong: string[] = [];
    for (const file of files) if ((await on(file)) !== expected(file)) wrong.push(file);
    expect(wrong).toEqual([]);
    expect(files.filter(expected)).toEqual(expect.arrayContaining(Object.values(OWNERS)));
  });
});
