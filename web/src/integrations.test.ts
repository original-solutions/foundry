import { describe, expect, it } from "vitest";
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

  it("reads the owner of a GitHub repo URL, hidden password and ssh forms included", () => {
    expect(repoOwner("https://***@github.com/Trilogy-Care/foundry.git")).toBe("Trilogy-Care");
    expect(repoOwner("https://github.com/o/r")).toBe("o");
    expect(repoOwner("git@github.com:org/repo.git")).toBe("org");
    expect(repoOwner("/tmp/demo.git")).toBeUndefined();
  });
});
