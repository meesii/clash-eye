import fs from 'node:fs';
import path from 'node:path';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';

/**
 * 提供离线 `country-flag-icons/3x2/*.svg` 国旗静态资源：开发态按 `/flags/{code}.svg` 实时响应，构建态拷贝小写文件名至 `dist/flags/` 供 `rust-embed` 单二进制内嵌。
 * @returns Vite 国旗静态资源插件。
 */
function country_flags_plugin(): Plugin {
    const flags_src_dir = path.resolve(__dirname, 'node_modules/country-flag-icons/3x2');

    return {
        name: 'clash-eye-country-flags',
        configureServer(server) {
            server.middlewares.use((req, res, next) => {
                const req_url = req.url?.split('?')[0] || '';
                const matched = /^\/flags\/([a-z]{2})\.svg$/.exec(req_url);
                if (!matched) {
                    next();
                    return;
                }
                const svg_path = path.join(flags_src_dir, `${matched[1].toUpperCase()}.svg`);
                if (!fs.existsSync(svg_path)) {
                    res.statusCode = 404;
                    res.end();
                    return;
                }
                res.setHeader('Content-Type', 'image/svg+xml');
                res.setHeader('Cache-Control', 'public, max-age=86400');
                fs.createReadStream(svg_path).pipe(res);
            });
        },
        closeBundle() {
            if (!fs.existsSync(flags_src_dir)) {
                return;
            }
            const out_dir = path.resolve(__dirname, 'dist/flags');
            fs.mkdirSync(out_dir, { recursive: true });
            for (const entry of fs.readdirSync(flags_src_dir)) {
                if (entry.endsWith('.svg')) {
                    fs.copyFileSync(
                        path.join(flags_src_dir, entry),
                        path.join(out_dir, entry.toLowerCase()),
                    );
                }
            }
        },
    };
}

export default defineConfig({
    plugins: [react(), tailwindcss(), country_flags_plugin()],
    resolve: {
        alias: {
            '@': path.resolve(__dirname, './src'),
        },
    },
    server: {
        port: 5173,
        strictPort: true,
        proxy: {
            '/api': {
                target: 'http://127.0.0.1:8090',
                changeOrigin: true,
            },
        },
    },
    build: {
        rollupOptions: {
            output: {
                manualChunks(module_id) {
                    if (
                        module_id.includes('node_modules/react/') ||
                        module_id.includes('node_modules/react-dom/') ||
                        module_id.includes('node_modules/scheduler/')
                    ) {
                        return 'vendor-react';
                    }
                    if (
                        module_id.includes('node_modules/radix-ui/') ||
                        module_id.includes('node_modules/@radix-ui/') ||
                        module_id.includes('node_modules/lucide-react/') ||
                        module_id.includes('node_modules/sonner/')
                    ) {
                        return 'vendor-ui';
                    }
                    return undefined;
                },
            },
        },
    },
});
