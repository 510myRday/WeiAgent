import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { gzipSync } from 'node:zlib';
import { JSDOM } from 'jsdom';

// Only count the entry, its static module preloads and its stylesheets.
// Lazy views, markdown, fonts and images depend on the selected content.
const dist = resolve(import.meta.dirname, '../dist');
const { document } = new JSDOM(readFileSync(resolve(dist, 'index.html'), 'utf8')).window;
const resources = document.querySelectorAll('script[type="module"][src], link[rel="modulepreload"], link[rel="stylesheet"]');
const totals = { js: 0, css: 0 };
for (const element of resources) {
  const path = element.getAttribute('src') ?? element.getAttribute('href');
  const type = element.rel === 'stylesheet' ? 'css' : 'js';
  totals[type] += gzipSync(readFileSync(resolve(dist, '.' + path))).length;
}

for (const [type, maxKiB] of Object.entries({ js: 210, css: 78 })) {
  const size = totals[type] / 1024;
  console.log(`Initial ${type.toUpperCase()} gzip ${size.toFixed(1)} / ${maxKiB} KiB`);
  assert(size > 0 && size <= maxKiB, `Review initial ${type} imports and code splitting`);
}
