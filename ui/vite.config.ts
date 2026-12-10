import { defineConfig } from "vite";

// API_HOST from the environment is exposed to the app as import.meta.env.API_HOST (dev server).
// In the Docker image it is injected at container start through /config.js instead.
export default defineConfig({
  envPrefix: ["VITE_", "API_HOST"],
});
