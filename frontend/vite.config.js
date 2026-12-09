import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// Fixed file names: the Rust Inertia adapter references /assets/app.{js,css}
// and busts the cache with ?v=MERLIN_ASSET_VERSION.
export default defineConfig({
  plugins: [react()],
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    cssCodeSplit: false,
    rollupOptions: {
      input: 'src/app.jsx',
      output: {
        entryFileNames: 'assets/app.js',
        chunkFileNames: 'assets/[name].js',
        assetFileNames: (a) => (a.names?.[0]?.endsWith('.css') ? 'assets/app.css' : 'assets/[name][extname]'),
      },
    },
  },
})
