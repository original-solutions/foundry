import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { clearSecret, failure, Unconfirmed } from "./machineSecrets";
import { json, mockFetch } from "./test-utils";

describe("failure", () => {
  it("says an unconfirmed save could not be confirmed", () => {
    expect(failure(new Unconfirmed(), "laptop", "save")).toEqual({ text: "Save could not be confirmed. Check laptop's page once it reports again.", tone: "unconfirmed" });
  });

  it("says an unconfirmed clear could not be confirmed", () => {
    expect(failure(new Unconfirmed(), "laptop", "clear")).toEqual({ text: "Clear could not be confirmed. Check laptop's page once it reports again.", tone: "unconfirmed" });
  });

  it("shows a refusal's own message for either verb", () => {
    expect(failure(new ApiError("not a secret this machine keeps", 400), "laptop", "save")).toEqual({ text: "not a secret this machine keeps", tone: "refused" });
    expect(failure(new ApiError("not a secret this machine keeps", 400), "laptop", "clear")).toEqual({ text: "not a secret this machine keeps", tone: "refused" });
  });

  it("says any other error left the change unsaved", () => {
    expect(failure(new Error("boom"), "laptop", "save")).toEqual({ text: "The change was not saved.", tone: "refused" });
    expect(failure(new Error("boom"), "laptop", "clear")).toEqual({ text: "The change was not saved.", tone: "refused" });
  });
});

describe("clearing a gateway key", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("posts each gateway key's name to the machine's clear route", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await clearSecret("m 1", "gateway");
    await clearSecret("m 1", "gateway-management");
    expect(calls).toEqual([
      { url: "/api/machines/m%201/secrets/clear", method: "POST", body: { name: "gateway" } },
      { url: "/api/machines/m%201/secrets/clear", method: "POST", body: { name: "gateway-management" } },
    ]);
  });

  it("throws a bare Unconfirmed on a 504 and the daemon's refusal otherwise", async () => {
    mockFetch(json(504, { error: "link dropped" }), json(400, { error: "not clearable" }));
    await expect(clearSecret("m1", "gateway")).rejects.toBeInstanceOf(Unconfirmed);
    await expect(clearSecret("m1", "gateway-management")).rejects.toMatchObject({ message: "not clearable" });
  });
});
