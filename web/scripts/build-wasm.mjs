// Compiles the Rust solver to WebAssembly and copies it into the app.
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const installed = join(homedir(), '.cargo', 'bin', process.platform === 'win32' ? 'cargo.exe' : 'cargo');
const cargo = existsSync(installed) ? installed : 'cargo';

execFileSync(cargo, ['build', '--profile', 'wasm', '--lib', '--target', 'wasm32-unknown-unknown'], {
  cwd: root,
  stdio: 'inherit',
});
copyFileSync(
  join(root, 'target', 'wasm32-unknown-unknown', 'wasm', 'gto.wasm'),
  join(root, 'web', 'src', 'lib', 'solver.wasm'),
);
console.log('Solver copied to web/src/lib/solver.wasm');
