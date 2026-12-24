// Fails when the interface grows past its budget (JS + CSS, gzip).
import { readdirSync, readFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';

const LIMIT_KB = 100;
const dir = new URL('../dist/assets/', import.meta.url);
let total = 0;
for (const name of readdirSync(dir).filter((n) => /\.(js|css)$/.test(n))) {
  const size = gzipSync(readFileSync(new URL(name, dir))).length;
  total += size;
  console.log(`${(size / 1024).toFixed(1).padStart(7)} KB  ${name}`);
}
console.log(`${(total / 1024).toFixed(1).padStart(7)} KB  total, limit ${LIMIT_KB} KB`);
if (total > LIMIT_KB * 1024) process.exit(1);
