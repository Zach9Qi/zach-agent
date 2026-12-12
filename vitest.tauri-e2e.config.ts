import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    name: "tauri-e2e",
    environment: "node",
    include: ["e2e-tauri/**/*.tauri.test.ts"],
    fileParallelism: false,
    sequence: { concurrent: false },
    testTimeout: 90_000,
    hookTimeout: 60_000,
  },
});
