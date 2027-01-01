import { resolve } from 'node:path'

import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: { '@shared': resolve(__dirname, 'src/shared') }
  },
  test: {
    environment: 'node',
    include: ['tests/**/*.test.ts', 'tests/**/*.test.tsx'],
    globals: false,
    restoreMocks: true,
    setupFiles: ['tests/setup.ts'],
    environmentOptions: {
      // jsdom ≥ 26 exposes localStorage only for non-opaque origins; without
      // an URL the default about:blank origin is opaque and every test that
      // touches window.localStorage fails with an undefined storage.
      jsdom: { url: 'http://localhost/' }
    },
    // Windows CI runners flush every atomic credential write with fsync, and a
    // single store test can perform a dozen of them while Defender scans the
    // temp file. That is I/O latency, not a hang, so the default 5 s budget is
    // too tight for the file-backed suites.
    testTimeout: 20_000,
    hookTimeout: 20_000,
    // On CI report all failures in one expensive validation batch.
    // Keep the fail-fast behavior for interactive runs.
    bail: process.env.CI ? 0 : 1,
    fileParallelism: false
  }
})
