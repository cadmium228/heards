import { resolve } from "node:path";
import { defineConfig } from "vite";

// Tauri expects a fixed dev port and relative asset paths in the production bundle.
export default defineConfig({
  clearScreen: false,
  envPrefix: ["VITE_", "TAURI_ENV_*"],
  server: {
    host: "127.0.0.1",
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: ["chrome110", "safari15", "firefox110"],
    emptyOutDir: true,
    rollupOptions: {
      input: {
        main: resolve(import.meta.dirname, "index.html"),
        mascot: resolve(import.meta.dirname, "mascot.html"),
      },
    },
  },
});
