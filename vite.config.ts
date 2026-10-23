import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const host = process.env.TAURI_DEV_HOST;

function stableVendorChunk(moduleId: string) {
  const id = moduleId.replaceAll("\\", "/");
  if (!id.includes("/node_modules/")) return undefined;

  // PDF.js is only needed in the lazily loaded editor. Keep its large, stable
  // implementation out of feature code so editor changes do not invalidate it.
  if (id.includes("/pdfjs-dist/build/")) return "pdfjs-core";
  if (id.includes("/pdfjs-dist/web/")) return "pdfjs-viewer";
  if (id.includes("/react/") || id.includes("/react-dom/") || id.includes("/react-router/")) {
    return "react-vendor";
  }
  return undefined;
}

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    target: process.env.TAURI_ENV_PLATFORM === "windows" ? "chrome105" : "safari13",
    minify: process.env.TAURI_ENV_DEBUG ? false : "esbuild",
    sourcemap: Boolean(process.env.TAURI_ENV_DEBUG),
    rollupOptions: {
      output: {
        manualChunks: stableVendorChunk,
      },
    },
  },
});
