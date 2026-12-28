import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [react()],

  // Keep Vite from obscuring Rust errors during `cr24 dev`.
  clearScreen: false,
  // The port is fixed in src-tauri/cr24.toml, so fail if it is not available.
  server: {
    port: 1430,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
}));
