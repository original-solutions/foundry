import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";
import { resetComposerDrafts } from "./composerDraft";

afterEach(() => {
  cleanup();
  resetComposerDrafts();
});

if (typeof window !== "undefined") window.scrollTo = () => {};
