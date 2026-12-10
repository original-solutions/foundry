import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "..");
const distDir = path.join(root, "web", "dist");
const requireFromWeb = createRequire(path.join(root, "web", "package.json"));
const { chromium } = requireFromWeb("@playwright/test");

function parseArgs() {
  const args = process.argv.slice(2);
  let json = false;
  let only = null;
  let scale = 1;
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === "--json") json = true;
    else if (args[i] === "--only" && args[i + 1]) {
      only = args[i + 1];
      i += 1;
    } else if (args[i] === "--scale" && args[i + 1]) {
      scale = Math.max(1, Number.parseInt(args[i + 1], 10) || 1);
      i += 1;
    }
  }
  return { json, only, scale };
}

function round3(v) {
  return Math.round(v * 1000) / 1000;
}

function percentile(sorted, p) {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.round((sorted.length - 1) * p));
  return sorted[idx];
}

function summarize(id, surface, samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  const mean = sorted.reduce((acc, v) => acc + v, 0) / sorted.length;
  return {
    id,
    surface,
    unit: "ms",
    iterations: sorted.length,
    p50_ms: round3(percentile(sorted, 0.5)),
    p95_ms: round3(percentile(sorted, 0.95)),
    mean_ms: round3(mean),
    min_ms: round3(sorted[0]),
    max_ms: round3(sorted[sorted.length - 1]),
    samples_ms: sorted.map(round3),
  };
}

function makeUuid(n) {
  const hex = n.toString(16).padStart(12, "0");
  return `00000000-0000-4000-8000-${hex}`;
}

function currentProtocol() {
  const src = fs.readFileSync(
    path.join(here, "..", "crates", "foundry-proto", "src", "messages.rs"),
    "utf8",
  );
  const constant = (name) => src.match(new RegExp(`pub const ${name}: u16 = (\\w+);`))?.[1];
  const alias = constant("PROTOCOL");
  const value = /^\d+$/.test(alias ?? "") ? alias : constant(alias);
  if (!/^\d+$/.test(value ?? "")) throw new Error("cannot read PROTOCOL from foundry-proto");
  return Number(value);
}

const PROTOCOL = currentProtocol();

function buildFleetFixture() {
  const machineCount = 4;
  const projectCount = 6;
  const workspaceCount = 100;
  const machines = [];
  const online = [];
  const status = {};
  const held = {};
  const capabilities = {};
  const protocols = {};
  for (let i = 0; i < machineCount; i += 1) {
    const id = makeUuid(100 + i);
    machines.push({
      id,
      name: `machine-${i}`,
      address: `100.64.0.${i + 1}`,
      key: "00".repeat(32),
    });
    online.push(id);
    status[id] = "online";
    held[id] = {
      logins: ["bot0"],
      skill: true,
      default: "bot0",
      gateway: { key: true, management: false },
      vims: false,
      review: true,
    };
    capabilities[id] = { machine_settings: true, hosts: false };
    protocols[id] = PROTOCOL;
  }

  const projects = [];
  for (let i = 0; i < projectCount; i += 1) {
    projects.push({
      id: makeUuid(200 + i),
      name: `project-${i}`,
      repo: `https://github.com/acme/project-${i}.git`,
    });
  }

  const settings = {
    seq: 1,
    machines,
    priority: machines.map((m) => m.id),
    projects,
    limits: {},
    stamps: {},
    seen: {},
    overwritten: {},
    numbered: {},
  };

  const versions = new Map(machines.map((m) => [m.id, 0]));
  const nextVer = (owner) => {
    const v = (versions.get(owner) ?? 0) + 1;
    versions.set(owner, v);
    return v;
  };

  const records = [];
  for (let i = 0; i < machineCount; i += 1) {
    const owner = machines[i].id;
    records.push({
      kind: "machine_sample",
      owner,
      version: nextVer(owner),
      deleted: false,
      body: {
        load_per_core: 0.4 + i * 0.1,
        free_memory: 16 * 1024 * 1024 * 1024,
        free_disk: 200 * 1024 * 1024 * 1024,
        sessions: 50,
        update_refused: null,
        version: "0.36.0",
        update_ready: null,
      },
    });
  }

  const targetSessions = [];
  for (let w = 0; w < workspaceCount; w += 1) {
    const owner = machines[w % machineCount].id;
    const project = projects[w % projectCount].id;
    const wid = makeUuid(1000 + w);
    records.push({
      kind: "workspace",
      owner,
      version: nextVer(owner),
      deleted: false,
      body: {
        id: wid,
        project,
        name: `ws-${w}`,
        branch: `feat/ws-${w}`,
        base: "main",
        setup: null,
      },
    });
    for (let s = 0; s < 2; s += 1) {
      const tid = makeUuid(20000 + w * 2 + s);
      const sid = makeUuid(40000 + w * 2 + s);
      records.push({
        kind: "terminal",
        owner,
        version: nextVer(owner),
        deleted: false,
        body: {
          id: tid,
          workspace: wid,
          state: "running",
          exit_code: null,
        },
      });
      const state = (w + s) % 5 === 0 ? "waiting_for_you" : "working";
      const rec = {
        kind: "session",
        owner,
        version: nextVer(owner),
        deleted: false,
        body: {
          id: sid,
          workspace: wid,
          terminal: tid,
          model: "sonnet",
          state,
          name: `session-${w}-${s}`,
          since: 1730000000000,
        },
      };
      records.push(rec);
      if (w < 10 && s === 0) {
        targetSessions.push(rec);
      }
    }
  }

  const nowSec = Math.floor(Date.now() / 1000);
  const usagePoints = [];
  const bucketSeconds = 3600;
  const from = Math.floor((nowSec - 180 * bucketSeconds) / bucketSeconds) * bucketSeconds;
  for (let i = 0; i < 180; i += 1) {
    usagePoints.push({
      at: from + i * bucketSeconds,
      minutes: 60,
      cpu_mean: 0.25 + ((i * 7) % 45) / 100,
      cpu_max: 0.55 + ((i * 11) % 40) / 100,
      memory_mean: 0.45 + ((i * 5) % 30) / 100,
      memory_max: 0.65 + ((i * 3) % 25) / 100,
    });
  }

  return {
    machines,
    projects,
    settings,
    records,
    online,
    status,
    held,
    capabilities,
    protocols,
    nextVer,
    targetSessions,
    usageResponse: {
      bucket_seconds: bucketSeconds,
      from,
      to: nowSec,
      points: usagePoints,
    },
  };
}

function wsTextFrame(text) {
  const payload = Buffer.from(text, "utf8");
  let header;
  if (payload.length < 126) {
    header = Buffer.from([0x81, payload.length]);
  } else if (payload.length < 65536) {
    header = Buffer.alloc(4);
    header[0] = 0x81;
    header[1] = 126;
    header.writeUInt16BE(payload.length, 2);
  } else {
    header = Buffer.alloc(10);
    header[0] = 0x81;
    header[1] = 127;
    header.writeBigUInt64BE(BigInt(payload.length), 2);
  }
  return Buffer.concat([header, payload]);
}

function mimeType(filePath) {
  if (filePath.endsWith(".html")) return "text/html; charset=utf-8";
  if (filePath.endsWith(".js")) return "application/javascript; charset=utf-8";
  if (filePath.endsWith(".css")) return "text/css; charset=utf-8";
  if (filePath.endsWith(".svg")) return "image/svg+xml";
  if (filePath.endsWith(".json")) return "application/json";
  return "application/octet-stream";
}

function startServer(fixture) {
  const sockets = new Set();
  const stateMessage = () => ({
    type: "state",
    protocol: PROTOCOL,
    records: fixture.records,
    settings: fixture.settings,
    online: fixture.online,
    held: fixture.held,
    protocols: fixture.protocols,
    status: fixture.status,
    acting: fixture.machines[0].id,
    capabilities: fixture.capabilities,
  });

  const server = http.createServer((req, res) => {
    const urlPath = (req.url ?? "/").split("?")[0];
    const sendJson = (obj, code = 200) => {
      const body = JSON.stringify(obj);
      res.writeHead(code, { "content-type": "application/json" });
      res.end(body);
    };

    if (urlPath === "/api/state") return sendJson(stateMessage());
    if (urlPath === "/api/machine") return sendJson({ id: fixture.machines[0].id });
    if (urlPath === "/api/machines") {
      return sendJson({
        me: fixture.machines[0].id,
        machines: fixture.machines.map((m) => ({ id: m.id, name: m.name, online: true })),
      });
    }
    if (urlPath === "/api/attention") return sendJson({ items: [] });
    if (urlPath === "/api/briefs") return sendJson({});
    if (urlPath === "/api/placements") return sendJson({ requests: [] });
    if (urlPath === "/api/placements/preview") {
      const room = {};
      for (const m of fixture.machines) room[m.id] = { kind: "room" };
      room[fixture.machines[0].id] = { kind: "pick" };
      return sendJson({ pick: fixture.machines[0].id, room, reasons: [] });
    }
    if (urlPath === "/api/factory") {
      return sendJson({
        settings: {
          paused: false,
          poll_seconds: 30,
          feedback_seconds: 30,
          max_runs: 4,
          max_gates: 2,
          model: "sonnet",
          effort: "medium",
        },
        projects: [],
      });
    }
    if (urlPath.endsWith("/usage")) return sendJson(fixture.usageResponse);
    if (urlPath.endsWith("/changes")) return sendJson({ base: "main", commits: [], files: [] });
    if (urlPath.endsWith("/pr")) {
      return sendJson({
        branch: "feat/ws",
        pushed: true,
        unpushed: 0,
        pr: null,
        unreachable: false,
      });
    }
    if (urlPath.startsWith("/api/")) return sendJson({});

    const rel = urlPath === "/" ? "index.html" : urlPath.replace(/^\/+/, "");
    let filePath = path.resolve(distDir, rel);
    const inDist = filePath.startsWith(distDir + path.sep);
    if (!inDist || !fs.existsSync(filePath) || fs.statSync(filePath).isDirectory()) {
      filePath = path.join(distDir, "index.html");
    }
    const content = fs.readFileSync(filePath);
    res.writeHead(200, { "content-type": mimeType(filePath) });
    res.end(content);
  });

  server.on("upgrade", (req, socket) => {
    const key = req.headers["sec-websocket-key"];
    if (!key) {
      socket.destroy();
      return;
    }
    const accept = crypto
      .createHash("sha1")
      .update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest("base64");
    socket.write(
      [
        "HTTP/1.1 101 Switching Protocols",
        "Upgrade: websocket",
        "Connection: Upgrade",
        `Sec-WebSocket-Accept: ${accept}`,
        "",
        "",
      ].join("\r\n"),
    );
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    socket.on("error", () => sockets.delete(socket));
    socket.write(wsTextFrame(JSON.stringify(stateMessage())));
  });

  const broadcast = (msg) => {
    const frame = wsTextFrame(JSON.stringify(msg));
    for (const sock of sockets) {
      if (!sock.destroyed) sock.write(frame);
    }
  };

  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolve({
        port: addr.port,
        broadcast,
        close: () =>
          new Promise((done) => {
            for (const s of sockets) s.destroy();
            server.close(() => done());
          }),
      });
    });
  });
}

async function main() {
  const opts = parseArgs();
  if (!fs.existsSync(path.join(distDir, "index.html"))) {
    throw new Error("web/dist/index.html missing; run npm --prefix web run build first");
  }
  const wants = (id) => !opts.only || id.includes(opts.only);
  const results = [];
  if (!wants("s1_web_ws_burst") && !wants("s1_web_view_switch")) {
    if (opts.json) console.log("[]");
    return;
  }

  const fixture = buildFleetFixture();
  const srv = await startServer(fixture);
  const browser = await chromium.launch({
    channel: "chrome",
    headless: true,
    args: ["--disable-webgl"],
  });

  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const page = await context.newPage();
    await page.addInitScript(() => {
      const Native = window.WebSocket;
      window.__burstStart = undefined;
      window.WebSocket = class extends Native {
        constructor(...args) {
          super(...args);
          this.addEventListener("message", () => {
            if (window.__burstStart === null) window.__burstStart = performance.now();
          });
        }
      };
    });
    await page.goto(`http://127.0.0.1:${srv.port}/`, { waitUntil: "domcontentloaded" });
    await page.getByText("ws-0", { exact: true }).first().waitFor({ timeout: 30000 });
    await page.getByText("ws-99", { exact: true }).first().waitFor({ timeout: 30000 });
    await page.evaluate(
      () =>
        new Promise((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))),
        ),
    );

    if (wants("s1_web_ws_burst")) {
      const total = 2 + 7 * opts.scale;
      const samples = [];
      for (let iter = 0; iter < total; iter += 1) {
        const sentinel = `burst-mark-${iter}`;
        await page.evaluate(() => {
          window.__burstStart = null;
        });
        const waited = page.evaluate(
          (mark) =>
            new Promise((resolve, reject) => {
              const timeout = setTimeout(() => {
                observer.disconnect();
                reject(new Error(`timed out waiting for ${mark}`));
              }, 30000);
              const finish = () => {
                if (!document.body.textContent?.includes(mark)) return;
                observer.disconnect();
                clearTimeout(timeout);
                void document.body.offsetHeight;
                resolve(performance.now() - window.__burstStart);
              };
              const observer = new MutationObserver(finish);
              observer.observe(document.body, {
                childList: true,
                subtree: true,
                characterData: true,
              });
              finish();
            }),
          sentinel,
        );
        for (let k = 0; k < 40; k += 1) {
          const m = fixture.machines[k % fixture.machines.length];
          srv.broadcast({
            type: "record",
            protocol: PROTOCOL,
            record: {
              kind: "machine_sample",
              owner: m.id,
              version: fixture.nextVer(m.id),
              deleted: false,
              body: {
                load_per_core: 0.3 + ((iter + k) % 20) * 0.03,
                free_memory: 16 * 1024 * 1024 * 1024,
                free_disk: 200 * 1024 * 1024 * 1024,
                sessions: 50 + (k % 3),
                update_refused: null,
                version: "0.36.0",
                update_ready: null,
              },
            },
          });
        }
        for (let round = 0; round < 2; round += 1) {
          for (let s = 0; s < fixture.targetSessions.length; s += 1) {
            const base = fixture.targetSessions[s];
            const isLast = round === 1 && s === fixture.targetSessions.length - 1;
            srv.broadcast({
              type: "record",
              protocol: PROTOCOL,
              record: {
                kind: "session",
                owner: base.owner,
                version: fixture.nextVer(base.owner),
                deleted: false,
                body: {
                  ...base.body,
                  state: (iter + s + round) % 2 === 0 ? "working" : "waiting_for_you",
                  name: isLast ? sentinel : `session-${s}-iter-${iter}-${round}`,
                },
              },
            });
          }
        }

        const elapsed = await waited;
        if (iter >= 2) samples.push(elapsed);
      }
      results.push(summarize("s1_web_ws_burst", "surface1_web_ui", samples));
    }

    if (wants("s1_web_view_switch")) {
      const total = 2 + 7 * opts.scale;
      const samples = [];
      for (let iter = 0; iter < total; iter += 1) {
        await page.locator('a[href="/machines"]').first().click();
        await page.getByText("machine-0").first().waitFor({ timeout: 30000 });
        await page.evaluate(
          () =>
            new Promise((resolve) =>
              requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))),
            ),
        );

        const elapsed = await page.evaluate(
          () =>
            new Promise((resolve, reject) => {
              const link = document.querySelector('a[href="/"]');
              if (!(link instanceof HTMLElement)) {
                reject(new Error("board link not found"));
                return;
              }
              const timeout = setTimeout(() => {
                observer.disconnect();
                reject(new Error("timed out waiting for board"));
              }, 30000);
              let t0 = 0;
              const check = () => {
                if (!document.body.textContent?.includes("ws-99")) return;
                observer.disconnect();
                clearTimeout(timeout);
                void document.body.offsetHeight;
                resolve(performance.now() - t0);
              };
              const observer = new MutationObserver(check);
              observer.observe(document.body, {
                childList: true,
                subtree: true,
                characterData: true,
              });
              t0 = performance.now();
              link.click();
              check();
            }),
        );
        if (iter >= 2) samples.push(elapsed);
      }
      results.push(summarize("s1_web_view_switch", "surface1_web_ui", samples));
    }

    await context.close();
  } finally {
    await browser.close();
    await srv.close();
  }

  if (opts.json) {
    console.log(JSON.stringify(results, null, 2));
  } else {
    for (const r of results) {
      console.log(
        `${r.id.padEnd(32)} ${r.surface.padEnd(24)} p50=${r.p50_ms.toFixed(2).padStart(8)}ms  p95=${r.p95_ms.toFixed(2).padStart(8)}ms  mean=${r.mean_ms.toFixed(2).padStart(8)}ms  (n=${r.iterations})`,
      );
    }
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
