// Bundles the viewer harness with the real stream client, maps the subpath import #lib like package.json: #lib/* -> src/lib/*
import { build } from 'esbuild';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const lib = path.resolve(here, '../../../src/lib');
await build({
    entryPoints: [path.join(here, 'entry.ts')],
    bundle: true,
    format: 'iife',
    outfile: process.argv[2],
    nodePaths: [path.resolve(here, '../../../node_modules')],
    plugins: [{
        name: 'aliases',
        setup(b) {
            b.onResolve({ filter: /^#lib\// }, (a) => ({ path: path.join(lib, a.path.slice(5)) }));
            b.onResolve({ filter: /^@tauri-apps\/api\/core$/ }, () => ({ path: path.join(here, 'tauri-core-stub.ts') }));
        },
    }],
    logLevel: 'warning',
});
