import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { fileURLToPath } from "node:url";

// The dashboard is embedded in crabployd (ADR 0035): plain static files, hashed assets, no
// inline scripts (the CSP is script-src 'self'), sent with long caching from /assets/.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  build: {
    outDir: "dist",
    assetsDir: "assets",
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    sourcemap: false,
    target: "es2022",
  },
  server: {
    // `bun run dev` against a local daemon: the API stays same-origin through the proxy.
    proxy: { "/v1": { target: process.env.CRABPLOY_API ?? "http://127.0.0.1:8787", changeOrigin: false } },
  },
});
