// The native package and its exact-version engine dependency may be hoisted
// independently. Place the signed executable beside its runtime libraries.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const meta = require('./package.json');
const file = process.platform === 'win32' ? 'vork.exe' : 'vork';
const target = path.join(__dirname, 'runtime', file);
function install() {
  if (fs.existsSync(target)) return target;
  const source = require.resolve(meta.name + '-engine/' + file);
  try {
    fs.linkSync(source, target);
  } catch (error) {
    if (error.code === 'EEXIST') return target;
    if (!['EXDEV', 'EPERM', 'ENOTSUP'].includes(error.code)) throw error;
    const temp = fs.mkdtempSync(path.join(path.dirname(target), '.engine-'));
    try {
      const copy = path.join(temp, file);
      fs.copyFileSync(source, copy);
      fs.chmodSync(copy, fs.statSync(source).mode);
      try { fs.renameSync(copy, target); }
      catch (error) { if (!fs.existsSync(target)) throw error; }
    } finally { fs.rmSync(temp, {recursive: true, force: true}); }
  }
  return target;
}
module.exports = install;
if (require.main === module) install();
