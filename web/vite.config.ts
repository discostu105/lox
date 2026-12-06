import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// The build is committed and compiled into lox (src/web/mod.rs), so the file
// names are fixed.
export default defineConfig({
  plugins: [react()],
  build: {
    outDir: '../src/web/dist',
    emptyOutDir: true,
    modulePreload: false,
    cssCodeSplit: false,
    assetsInlineLimit: 0,
    chunkSizeWarningLimit: 800,
    rollupOptions: {
      output: {
        entryFileNames: 'app.js',
        codeSplitting: false,
        assetFileNames: (a) => {
          const name = a.names[0] ?? ''
          if (name.endsWith('.css')) return 'app.css'
          if (name.startsWith('ibm-plex-sans')) return 'sans.woff2'
          if (name.startsWith('jetbrains-mono')) return 'mono.woff2'
          return '[name][extname]'
        },
      },
    },
  },
  // `npm run dev` next to a running `lox web serve`
  server: { proxy: { '/api': { target: 'http://127.0.0.1:8480', changeOrigin: true } } },
})
