import { build } from 'esbuild';
import { copyFileSync, mkdirSync } from 'node:fs';
import { execFileSync } from 'node:child_process';

mkdirSync('dist', { recursive: true });
await build({ entryPoints: ['src/main.ts', 'src/session.ts', 'src/transfers.ts'], bundle: true, minify: true, charset: 'utf8', target: 'es2022', outdir: 'dist' });
execFileSync(process.execPath, ['node_modules/@tailwindcss/cli/dist/index.mjs', '-i', 'src/style.css', '-o', 'dist/style.css', '--minify'], { stdio: 'inherit' });
for (const page of ['index.html', 'session.html', 'transfers.html']) copyFileSync(`src/${page}`, `dist/${page}`);
