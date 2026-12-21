import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import fs from 'fs';
import path from 'path';
import {defineConfig, type Plugin} from 'vite';

function safeHtmlProxyFallback(): Plugin {
  return {
    name: 'safe-html-proxy-fallback',
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const url = req.url ?? '';
        if (url.includes('html-proxy') && url.endsWith('.js')) {
          try {
            const indexPath = path.resolve(__dirname, 'index.html');
            if (fs.existsSync(indexPath)) {
              const rawHtml = fs.readFileSync(indexPath, 'utf-8');
              const transformed = await server.transformIndexHtml('/', rawHtml, url);
              if (transformed.includes(url)) {
                const result = await server.transformRequest(url);
                if (result?.code !== undefined) {
                  res.statusCode = 200;
                  res.setHeader('Content-Type', 'application/javascript; charset=utf-8');
                  res.end(result.code);
                  return;
                }
              }
            }
          } catch {
            // Stale or non-existent HTML proxy module; return harmless empty module
          }
          res.statusCode = 200;
          res.setHeader('Content-Type', 'application/javascript; charset=utf-8');
          res.end('export {};\n');
          return;
        }
        next();
      });
    },
  };
}

export default defineConfig(() => {
  return {
    plugins: [safeHtmlProxyFallback(), react(), tailwindcss()],
    resolve: {
      alias: {
        '@': path.resolve(__dirname, '.'),
      },
    },
    server: {
      // HMR is disabled in AI Studio via DISABLE_HMR env var.
      // Do not modifyâfile watching is disabled to prevent flickering during agent edits.
      hmr: process.env.DISABLE_HMR !== 'true',
      // Disable file watching when DISABLE_HMR is true to save CPU during agent edits.
      watch: process.env.DISABLE_HMR === 'true' ? null : {},
    },
  };
});
