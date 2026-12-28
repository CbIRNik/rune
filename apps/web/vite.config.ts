import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

export default defineConfig({
  plugins: [react()],
  server: {
    host: '127.0.0.1',
    port: 5173,
  },
  build: {
    rollupOptions: {
      output: {
        manualChunks: {
          'vendor-react': ['react', 'react-dom'],
          'vendor-icons': ['lucide-react'],
          'rune-webgl': [
            './src/components/RuneCrystal3D.tsx',
            './src/runeGen/crystalSnapshots.ts',
            './src/runeGen/index.ts',
          ],
        },
      },
    },
  },
});
