import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// In dev, proxy API + SSE calls to the Rust type0 server (run it on :8080).
// The production build (dist/) is served by type0-server itself.
export default defineConfig({
  plugins: [react()],
  server: {
    proxy: {
      "/api": "http://localhost:8080",
      "/v1": "http://localhost:8080",
      "/events": { target: "http://localhost:8080", changeOrigin: true },
    },
  },
});
