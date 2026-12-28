import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, relative, resolve, sep } from 'node:path';
import postcss from 'postcss';

// A bare rule outranks every named layer, even when imported by an unrelated lazy route.
const src = resolve(import.meta.dirname, '../src');
const styles = resolve(src, 'styles');
const files = readdirSync(src, { recursive: true });
const sheets = new Map();
const entries = new Set();
const name = (file) => relative(styles, file).split(sep).join('/');

for (const path of files) {
  const file = resolve(src, path);
  if (path.endsWith('.css')) {
    sheets.set(name(file), postcss.parse(readFileSync(file, 'utf8'), { from: file }));
  } else if (/\.tsx?$/.test(path)) {
    const imports = readFileSync(file, 'utf8').matchAll(/\bimport\s*['"](\.[^'"]+\.css)['"]/g);
    for (const [, specifier] of imports) entries.add(name(resolve(dirname(file), specifier)));
  }
}

const order = ['tokens', 'base', 'layout', 'components', 'patterns', 'features', 'visibility', 'accessibility'];
const declarations = sheets.get('layers.css').nodes.filter((node) => node.type !== 'comment');
assert.equal(declarations.length, 1, 'Keep layers.css limited to the layer order');
const [layers] = declarations;
assert(!layers.nodes, 'Declare layer order without a block');
assert.equal(layers.name, 'layer');
assert.deepEqual(postcss.list.comma(layers.params), order);
const owners = new Map();
const selectors = new Map();
const defined = new Set();
const referenced = new Map();

for (const entry of entries) {
  assert(sheets.has(entry), `Missing CSS entry ${entry}`);
  for (const node of sheets.get(entry).nodes) {
    if (node.type === 'comment') continue;
    assert.equal(node.name, 'import', `Only @import is allowed in ${entry}`);
    if (/^['"]@fontsource/.test(node.params)) continue;
    const match = node.params.match(/^['"]\.\/(.+\.css)['"](?:\s+layer\((\w+)\))?$/);
    assert(match, `Unexpected import in ${entry}: ${node.params}`);
    const [, file, layer] = match;
    assert(sheets.has(file), `Missing ${file} in ${entry}`);
    assert(!owners.has(file), `${file} already belongs to ${owners.get(file)}`);
    owners.set(file, entry);
    if (file === 'layers.css') {
      assert.equal(entry, 'index.css');
      assert.equal(layer, undefined);
      continue;
    }
    assert(owners.has('layers.css') || entry !== 'index.css', 'Declare layers before the first application style');
    const owner = file.split('/')[0].replace(/\.css$/, '');
    assert(order.includes(layer), `Missing or unknown layer for ${file}`);
    assert.equal(layer, owner === 'foundation' ? 'tokens' : owner, `Wrong layer for ${file}`);
    const sheet = sheets.get(file);
    for (const rule of sheet.nodes) {
      if (rule.type !== 'rule' || rule.selector === ':root') continue;
      const key = layer + ' ' + rule.selector;
      assert(!selectors.has(key), `${key} belongs to both ${file} and ${selectors.get(key)}`);
      selectors.set(key, file);
    }
    sheet.walkDecls(({ prop, value }) => {
      if (prop.startsWith('--')) defined.add(prop);
      // Runtime properties supplied by React need a CSS fallback.
      for (const [, token] of value.matchAll(/var\(\s*(--[\w-]+)\s*\)/g)) referenced.set(token, file);
    });
  }
}

for (const file of sheets.keys()) assert(owners.has(file) || entries.has(file), `Unused stylesheet ${file}`);
for (const [token, file] of referenced) assert(defined.has(token), `Undefined ${token} in ${file}`);
console.log(`Checked ${sheets.size} stylesheets across ${entries.size} entries`);
