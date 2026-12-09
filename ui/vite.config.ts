import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

// One bundle for Tauri and browser (§5.1): relative base so it works from
// the runtime's /ui mount and from file:// previews alike.
export default defineConfig({
  base: './',
  plugins: [react(), tailwindcss()],
  server: {
    port: 5173,
    strictPort: true,
    // Dev-only: browser mode is same-origin when served from the runtime at
    // /ui; the proxy exists solely for `vite dev` on :5173.
    // The runtime only accepts its own Host/Origin, so the dev proxy presents
    // itself as http://127.0.0.1:20141.
    proxy: Object.fromEntries(
      [
        '/health',
        '/sessions',
        '/events',
        '/permission',
        '/models',
        '/settings',
        '/checkpoints',
        '/diagnostics',
        '/doctor',
        '/cost',
      ].map((p) => [
        p,
        {
          target: 'http://127.0.0.1:20141',
          changeOrigin: true,
          headers: { origin: 'http://127.0.0.1:20141' },
        },
      ]),
    ),
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    sourcemap: false,
    // §5.1 lean ledger: lazy-only heavy editors — manual chunks keep the
    // initial route small.
    rollupOptions: {
      output: {
        manualChunks: {
          vendor: ['react', 'react-dom'],
        },
      },
    },
  },
});
