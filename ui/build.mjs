import { build } from 'esbuild';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';

mkdirSync('dist', { recursive: true });
await build({ entryPoints: ['src/main.ts', 'src/session.ts', 'src/transfers.ts', 'src/tools.ts', 'src/machine.ts'], bundle: true, minify: true, charset: 'utf8', target: 'es2022', outdir: 'dist' });
execFileSync(process.execPath, ['node_modules/@tailwindcss/cli/dist/index.mjs', '-i', 'src/style.css', '-o', 'dist/style.css', '--minify'], { stdio: 'inherit' });
for (const page of ['index.html', 'session.html', 'transfers.html', 'tools.html', 'machine.html']) copyFileSync(`src/${page}`, `dist/${page}`);
// 終端機元件的樣式和遠端工具的版面
writeFileSync('dist/tools.css', readFileSync('node_modules/@xterm/xterm/css/xterm.css', 'utf8') + readFileSync('src/tools.css', 'utf8'));
