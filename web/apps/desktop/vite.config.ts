import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import path from "node:path";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  resolve: {
    alias: {
      "@tcer/ui": path.resolve(__dirname, "../../packages/ui/src"),
    },
  },
  server: {
    port: 1420,
    strictPort: true,
    proxy: {
      "/__tcer_ipc": {
        target: "http://127.0.0.1:1421",
        changeOrigin: false,
      },
    },
  },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
  },
});
