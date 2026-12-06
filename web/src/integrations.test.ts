import { describe, expect, it } from "vitest";
import type { MachineHeld } from "./api";
import shared from "./github_repo_cases.json?raw";
import { githubRepo, integrationOf, integrations, repoOwner, vimsSettings } from "./integrations";

describe("integrations", () => {
  it("lists Vims first, with its token's name and the capability its link needs", () => {
    expect(integrations[0]).toMatchObject({ id: "vims", label: "Vims", token: "vims", capability: "hosts" });
    expect(integrationOf("vims")).toBe(integrations[0]);
    expect(integrationOf("nope")).toBeUndefined();
  });

  it("summarises Vims as its owners, login and vCPU limit", () => {
    const vims = integrationOf("vims")!;
    expect(vims.summary({ vims: { kind: "vims", owners: ["Trilogy-Care"], login: "tomkaczocha", vcpu_limit: 8 } })).toBe("Trilogy-Care · tomkaczocha · 8 vCPU");
    expect(vims.summary({ vims: { kind: "vims", owners: ["A", "B"], login: "bot", vcpu_limit: 16 } })).toBe("A, B · bot · 16 vCPU");
  });

  it("names relay in the Vims summary while it is on", () => {
    const vims = integrationOf("vims")!;
    expect(vims.summary({ vims: { kind: "vims", owners: ["A"], login: "bot", vcpu_limit: 4, relay: true } })).toBe("A · bot · 4 vCPU · relay");
    expect(vims.summary({ vims: { kind: "vims", owners: ["A"], login: "bot", vcpu_limit: 4, relay: false } })).toBe("A · bot · 4 vCPU");
  });

  it("takes the defaults while host:vims is unset", () => {
    expect(vimsSettings(undefined)).toEqual({ kind: "vims", owners: [], login: "", vcpu_limit: 8 });
    expect(vimsSettings({})).toEqual(vimsSettings(undefined));
    expect(integrationOf("vims")!.summary(undefined)).toBe("no owners · 8 vCPU");
  });

  it("leaves blank parts out of the Vims summary", () => {
    const vims = integrationOf("vims")!;
    expect(vims.summary({ vims: { kind: "vims", owners: [], login: "", vcpu_limit: 2 } })).toBe("no owners · 2 vCPU");
    expect(vims.summary({ vims: { kind: "vims", owners: ["A"], login: " ", vcpu_limit: 8 } })).toBe("A · 8 vCPU");
    expect(vims.summary({ vims: { kind: "vims", owners: [], login: "bot", vcpu_limit: 8, relay: true } })).toBe("no owners · bot · 8 vCPU · relay");
  });

  const { cases } = JSON.parse(shared) as { cases: { url: string; repo: string | null }[] };

  it("has the daemon's repo URL cases to run", () => {
    expect(cases.length).toBeGreaterThan(0);
  });

  it.each(cases.map((c) => [c.url, c.repo ?? undefined]))("reads the repo of %j as %j, and its owner", (url, repo) => {
    const read = githubRepo(url);
    expect(read && `${read.owner}/${read.repo}`).toBe(repo);
    expect(repoOwner(url)).toBe(repo?.split("/")[0]);
  });

  it("holds the host-specific parts of Vims: the open command, the held token flag", () => {
    const vims = integrationOf("vims")!;
    expect(vims.open("ws-1")).toBe("vims shell ws-1");
    const held: MachineHeld = { logins: [], skill: false, default: null, gateway: null, vims: null };
    expect(vims.held({ ...held, vims: true })).toBe(true);
    expect(vims.held({ ...held, vims: false })).toBe(false);
    expect(vims.held({ ...held, vims: null })).toBeNull();
  });
});
