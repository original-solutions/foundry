// @vitest-environment node
/// <reference types="node" />
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, posix } from "node:path";
import { describe, expect, it } from "vitest";

const src = import.meta.dirname;

const files = (dir: string): string[] =>
  readdirSync(join(src, dir), { withFileTypes: true }).flatMap((entry) => {
    const path = dir === "" ? entry.name : `${dir}/${entry.name}`;
    if (entry.isDirectory()) return files(path);
    return /\.tsx?$/.test(entry.name) && !/\.test\.|\.d\.ts$/.test(entry.name) ? [path] : [];
  });

const code = files("");

const needsAnImporter = (path: string): boolean =>
  !path.startsWith("generated/") && path !== "main.tsx" && !/(^|\/)test-/.test(path);

const awaitingTheirPage = ["DirectorProposals.tsx", "SettingsAway.tsx"];

const specifiers = (text: string): string[] =>
  [...text.matchAll(/(?:\bfrom\s*|\bimport\s*\(\s*|^\s*import\s+)"(\.{1,2}\/[^"]*)"/gm)].map((match) => match[1]);

const isFile = (path: string): boolean => existsSync(join(src, path)) && statSync(join(src, path)).isFile();

const resolve = (importer: string, specifier: string): string | undefined => {
  const base = posix.normalize(posix.join(dirname(importer), specifier));
  return [base, `${base}.ts`, `${base}.tsx`, `${base}/index.ts`, `${base}/index.tsx`].find(
    (candidate) => !candidate.startsWith("..") && isFile(candidate),
  );
};

const edges = code.flatMap((importer) =>
  specifiers(readFileSync(join(src, importer), "utf8")).map((specifier) => ({
    importer,
    specifier,
    target: resolve(importer, specifier),
  })),
);

describe("the web/src module graph", () => {
  it("reads the imports it checks", () => {
    expect(edges.some((edge) => edge.importer === "main.tsx" && edge.target === "App.tsx")).toBe(true);
    expect(code).toContain("slots.ts");
  });

  it("has no relative import that names a module that is not there", () => {
    expect(
      edges.filter((edge) => edge.target === undefined).map((edge) => `${edge.importer}: ${edge.specifier}`),
    ).toEqual([]);
  });

  it("leaves no module without an importer outside tests", () => {
    const imported = new Set(
      edges.filter((edge) => edge.target !== edge.importer).map((edge) => edge.target),
    );
    expect(
      code.filter((path) => needsAnImporter(path) && !imported.has(path)),
      "the modules nothing outside tests imports are exactly awaitingTheirPage: import or delete any other module, and remove an entry from awaitingTheirPage once something imports it",
    ).toEqual(awaitingTheirPage);
  });
});
