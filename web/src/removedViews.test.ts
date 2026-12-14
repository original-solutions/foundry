// @vitest-environment node
/// <reference types="node" />
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const src = import.meta.dirname;

const sources = (dir: string): string[] =>
  readdirSync(join(src, dir), { withFileTypes: true }).flatMap((e) => {
    const path = dir === "" ? e.name : `${dir}/${e.name}`;
    if (e.isDirectory()) return path === "generated" ? [] : sources(path);
    return /\.tsx?$/.test(e.name) && !/\.test\.|\.d\.ts$/.test(e.name) ? [path] : [];
  });

const VIEWS = [
  "Board.tsx",
  "Board.test.tsx",
  "BoardList.tsx",
  "BoardPeek.tsx",
  "FactoryView.tsx",
  "FactoryView.test.tsx",
  "FactoryLine.tsx",
  "FactoryLine.test.tsx",
  "FactorySlots.tsx",
  "Shipping.tsx",
  "Shipping.test.tsx",
  "Timeline.tsx",
  "Timeline.test.tsx",
  "SessionList.tsx",
  "SessionList.test.tsx",
  "TopBar.tsx",
  "TopBar.test.tsx",
  "WorkspaceCard.tsx",
];

const ORPHANS = [
  "cardChanges.ts",
  "cardChanges.test.tsx",
  "same.ts",
  "same.test.ts",
  "staged.ts",
  "stage.ts",
  "stage.test.ts",
  "TerminalLink.tsx",
  "TerminalLink.test.tsx",
];

const REMOVED_MODULES = [
  "Board",
  "BoardList",
  "BoardPeek",
  "FactoryView",
  "FactoryLine",
  "FactorySlots",
  "Shipping",
  "Timeline",
  "SessionList",
  "TopBar",
  "WorkspaceCard",
  "cardChanges",
  "same",
  "staged",
  "stage",
  "TerminalLink",
];

describe("the removed Board, Factory and Sessions views", () => {
  it("leave none of their files in web/src", () => {
    expect(VIEWS.filter((file) => existsSync(join(src, file)))).toEqual([]);
  });

  it("leave none of the modules only they imported, nor the exports only they used", () => {
    expect(ORPHANS.filter((file) => existsSync(join(src, file)))).toEqual([]);
    const exporting = sources("").filter((file) =>
      /export\s+(?:function|const|type|interface)\s+(?:slotRows|SlotRow|lensOf)\b/.test(
        readFileSync(join(src, file), "utf8"),
      ),
    );
    expect(exporting).toEqual([]);
  });

  it("leave no import of a removed module", () => {
    const removed = new RegExp(`from "(?:\\./|\\.\\./)+(?:${REMOVED_MODULES.join("|")})"`);
    const importing = sources("").filter((file) => removed.test(readFileSync(join(src, file), "utf8")));
    expect(importing).toEqual([]);
  });
});
