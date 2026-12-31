import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import type { Plugin } from "vite";
import { defineConfig } from "vitest/config";

const api = { "/api": { target: process.env.FOUNDRY_API ?? "http://127.0.0.1:7433", ws: true, changeOrigin: false } };

function gzipCopies(): Plugin {
  return {
    name: "gzip-copies",
    apply: "build",
    writeBundle: {
      order: "post",
      sequential: true,
      handler({ dir }) {
        if (dir === undefined) throw new Error("the build has no output folder");
        const assets = join(dir, "assets");
        for (const name of readdirSync(assets)) {
          if (!/\.(js|css)$/.test(name)) continue;
          const file = join(assets, name);
          writeFileSync(`${file}.gz`, gzipSync(readFileSync(file), { level: 9 }));
        }
      },
    },
  };
}

export default defineConfig({
  plugins: [react(), tailwindcss(), gzipCopies()],
  build: {
    outDir: "dist",
    emptyOutDir: true,
  },
  server: { proxy: api },
  preview: { proxy: api },
  test: {
    include: ["src/**/*.test.{ts,tsx}", "eslint/**/*.test.ts", "guide.test.ts"],
    environment: "jsdom",
    setupFiles: ["./src/test-setup.ts"],
    css: { include: [/src\/index\.css/, /tailwindcss\/theme\.css/] },
  },
});
