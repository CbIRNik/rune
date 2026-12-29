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
        manualChunks(id) {
          const norm = id.replace(/\\/g, '/');
          if (
            norm.includes('/node_modules/react/') ||
            norm.includes('/node_modules/react-dom/') ||
            norm.includes('/node_modules/scheduler/')
          ) {
            return 'vendor-react';
          }
          if (norm.includes('/node_modules/lucide-react/')) {
            return 'vendor-icons';
          }
          if (
            norm.includes('/src/components/RuneCrystal3D.tsx') ||
            norm.includes('/src/runeGen/')
          ) {
            return 'rune-webgl';
          }
          if (norm.includes('/src/media/')) {
            return 'rune-media';
          }
          if (norm.includes('/src/api/')) {
            return 'rune-daemon-api';
          }
          if (norm.includes('/src/i18n/')) {
            return 'rune-i18n';
          }
          if (
            norm.includes('/src/components/ChatHall.tsx') ||
            norm.includes('/src/components/ChannelSidebar.tsx')
          ) {
            return 'rune-chat-workspace';
          }
          if (norm.includes('/src/state/') || norm.includes('/src/hooks/')) {
            return 'rune-state';
          }
          return undefined;
        },
      },
    },
  },
});
