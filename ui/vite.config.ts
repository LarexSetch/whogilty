import { defineConfig } from "vite";

// The dev server passes API calls to a running whogilty: API_HOST=http://localhost:2033 npm run dev
export default defineConfig({
  server: { proxy: { "/api": process.env.API_HOST || "http://localhost:2033" } },
});
