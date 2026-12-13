// Copies the tube curves out of the extension's tube.js into src/curves.bin
// (six curves x 4097 little-endian f32, in TUBES order). Run after tube.js changes:
//   node tools/gen-curves.mjs ../bae-github/tube.js
import fs from 'node:fs';
import vm from 'node:vm';
const TUBES = ['300b', '845', '6sn7', '12au7', 'tape', 'vinyl'];
const ctx = {};
vm.runInNewContext(fs.readFileSync(process.argv[2], 'utf8'), ctx);
if (ctx.TUBE_SPAN !== 2) throw new Error('src/dsp.rs assumes TUBE_SPAN 2, got ' + ctx.TUBE_SPAN);
const out = new Float32Array(TUBES.length * 4097);
TUBES.forEach((name, i) => {
  const c = ctx.TUBE_CURVES[name];
  if (!c || c.length !== 4097) throw new Error('missing or short curve ' + name);
  out.set(c, i * 4097);
});
fs.writeFileSync(new URL('../src/curves.bin', import.meta.url), Buffer.from(out.buffer));
console.log('wrote', TUBES.join(', '));
