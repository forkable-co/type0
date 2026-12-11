import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// In dev, proxy API + auth + SSE calls to the Rust type0 server (run it on
// :4000). The production build (dist/) is served by type0-server itself.
const target = "http://localhost:4000";
export default defineConfig({
  // type0-server serves the built app under /app, so assets are referenced there.
  base: "/app/",
  plugins: [react()],
  server: {
    proxy: {
      "/api": target,
      "/auth": target,
      "/v1": target,
    },
  },
});
