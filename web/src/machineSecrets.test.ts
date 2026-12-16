import { describe, expect, it } from "vitest";
import { ApiError } from "./api";
import { failure, Unconfirmed } from "./machineSecrets";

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
