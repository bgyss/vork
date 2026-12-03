import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { generateSchemaTypes } from './generate-schema.mjs';

execFileSync(process.platform === 'win32' ? 'python' : 'python3', ['scripts/sync-version', ...(process.argv.includes('--check') ? ['--check'] : [])], {cwd: new URL('../..', import.meta.url), stdio:'inherit'});

// Regenerate the shared std implementation and helper signatures from SDK owners.
execFileSync(process.execPath, ['packages/ts/generate-std.mjs', ...(process.argv.includes('--check') ? ['--check'] : [])], {
  cwd: new URL('../..', import.meta.url), stdio:'inherit',
});

execFileSync(process.execPath, ['packages/ts/generate-geo.mjs', ...process.argv.slice(2)], {
  cwd: new URL('../..', import.meta.url), stdio: 'inherit',
});

// Rust is the single writer of the schema and scene documentation.
execFileSync('cargo', ['run', '--quiet', '-p', 'vork-scene', '--example', 'generate-docs', ...(process.argv.includes('--check') ? ['--', '--check'] : [])], {
  cwd: new URL('../..', import.meta.url), stdio: 'inherit',
});
const schemaText = readFileSync(new URL('scene.schema.json', import.meta.url), 'utf8');
const types = await generateSchemaTypes(JSON.parse(schemaText));
for (const [file, value] of [['src/schema.ts', types]]) {
  if (process.argv.includes('--check')) {
    if (readFileSync(new URL(file, import.meta.url), 'utf8') !== value) {
      throw new Error(`${file} is stale; run npm run generate`);
    }
  } else writeFileSync(new URL(file, import.meta.url), value);
}

execFileSync(process.execPath, ['packages/ts/generate-resource-slots.mjs', ...(process.argv.includes('--check') ? ['--check'] : [])], {cwd: new URL('../..', import.meta.url), stdio: 'inherit'});

execFileSync(process.platform === 'win32' ? 'python' : 'python3', ['packages/python/generate.py', ...(process.argv.includes('--check') ? ['--check'] : [])], {cwd: new URL('../..', import.meta.url), stdio:'inherit'});
