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
    // Browser mode talks to the runtime on 127.0.0.1:20141 — same origin,
    // no proxy needed when served from the runtime itself.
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
