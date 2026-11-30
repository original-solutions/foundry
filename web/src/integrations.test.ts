import { describe, expect, it } from "vitest";
import type { MachineHeld } from "./api";
import { HOSTS_SINCE, integrationOf, integrations, repoOwner, vimsSettings } from "./integrations";

describe("integrations", () => {
  it("lists Vims first, with its token's name and protocol", () => {
    expect(integrations[0]).toMatchObject({ id: "vims", label: "Vims", token: "vims", since: HOSTS_SINCE });
    expect(HOSTS_SINCE).toBe(8);
    expect(integrationOf("vims")).toBe(integrations[0]);
    expect(integrationOf("nope")).toBeUndefined();
  });

  it("summarises Vims as its owners, login and vCPU limit", () => {
    const vims = integrationOf("vims")!;
    expect(vims.summary({ vims: { kind: "vims", owners: ["Trilogy-Care"], login: "tomkaczocha", vcpu_limit: 8 } })).toBe("Trilogy-Care · tomkaczocha · 8 vCPU");
    expect(vims.summary({ vims: { kind: "vims", owners: ["A", "B"], login: "bot", vcpu_limit: 16 } })).toBe("A, B · bot · 16 vCPU");
  });

  it("takes the defaults while host:vims is unset", () => {
    expect(vimsSettings(undefined)).toEqual({ kind: "vims", owners: ["Trilogy-Care"], login: "tomkaczocha", vcpu_limit: 8 });
    expect(vimsSettings({})).toEqual(vimsSettings(undefined));
    expect(integrationOf("vims")!.summary(undefined)).toBe("Trilogy-Care · tomkaczocha · 8 vCPU");
  });

  it("reads the owner of a GitHub repo URL in the three forms the daemon reads", () => {
    expect(repoOwner("https://github.com/o/r")).toBe("o");
    expect(repoOwner("https://github.com/Trilogy-Care/foundry.git")).toBe("Trilogy-Care");
    expect(repoOwner("git@github.com:org/repo.git")).toBe("org");
    expect(repoOwner("ssh://git@github.com/org/repo")).toBe("org");
    expect(repoOwner("/tmp/demo.git")).toBeUndefined();
  });

  it("accepts a trailing slash and a .git, in that order, as the daemon does", () => {
    expect(repoOwner("https://github.com/o/r/")).toBe("o");
    expect(repoOwner("https://github.com/o/r.git")).toBe("o");
    expect(repoOwner("https://github.com/o/r.git/")).toBe("o");
    expect(repoOwner("https://github.com/o/r/.git")).toBeUndefined();
  });

  it("refuses user info, a changed prefix and untrimmed text, as the daemon does", () => {
    expect(repoOwner("https://***@github.com/Trilogy-Care/foundry.git")).toBeUndefined();
    expect(repoOwner("https://user@github.com/o/r")).toBeUndefined();
    expect(repoOwner(" https://github.com/o/r")).toBeUndefined();
    expect(repoOwner("https://github.com/o/r ")).toBeUndefined();
    expect(repoOwner("git@github.com/o/r")).toBeUndefined();
    expect(repoOwner("ssh://git@github.com:o/r")).toBeUndefined();
    expect(repoOwner("http://github.com/o/r")).toBeUndefined();
    expect(repoOwner("ssh://github.com/o/r")).toBeUndefined();
  });

  it("refuses an owner or a name the daemon's character rule refuses", () => {
    expect(repoOwner("https://github.com/o/r/x")).toBeUndefined();
    expect(repoOwner("https://github.com//r")).toBeUndefined();
    expect(repoOwner("https://github.com/o/")).toBeUndefined();
    expect(repoOwner("https://github.com/-o/r")).toBeUndefined();
    expect(repoOwner("https://github.com/.o/r")).toBeUndefined();
    expect(repoOwner("https://github.com/o/-r")).toBeUndefined();
    expect(repoOwner("https://github.com/o/.r")).toBeUndefined();
    expect(repoOwner("https://github.com/o/r q")).toBeUndefined();
    expect(repoOwner("https://github.com/o/r%20")).toBeUndefined();
    expect(repoOwner("https://github.com/o/r?x")).toBeUndefined();
    expect(repoOwner("https://github.com/o:p/r")).toBeUndefined();
    expect(repoOwner("https://github.com/é/r")).toBeUndefined();
    expect(repoOwner("https://github.com/o_1.x-y/r_1.x-y")).toBe("o_1.x-y");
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
