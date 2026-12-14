import fs from 'node:fs';
import path from 'node:path';

const frontendRoot = path.resolve(import.meta.dirname, '..');
const sourceRoot = path.join(frontendRoot, 'src');
const localeFiles = {
  zh: path.join(frontendRoot, 'locales', 'zh.json'),
  en: path.join(frontendRoot, 'locales', 'en.json'),
};

function flatten(value, prefix = '', output = new Map()) {
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    for (const [key, child] of Object.entries(value)) {
      flatten(child, prefix ? `${prefix}.${key}` : key, output);
    }
  } else {
    output.set(prefix, value);
  }
  return output;
}

function collectSourceFiles(directory) {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const fullPath = path.join(directory, entry.name);
    if (entry.isDirectory()) return collectSourceFiles(fullPath);
    return /\.(ts|tsx)$/.test(entry.name) ? [fullPath] : [];
  });
}

const localeData = Object.fromEntries(Object.entries(localeFiles).map(([locale, file]) => [
  locale,
  JSON.parse(fs.readFileSync(file, 'utf8')),
]));

function findDuplicateJsonKeys(source) {
  let index = 0;
  let line = 1;
  const path = [];
  const duplicates = [];

  const advance = () => {
    if (source[index] === '\n') line += 1;
    index += 1;
  };
  const skipWhitespace = () => {
    while (index < source.length && /\s/.test(source[index])) advance();
  };
  const readString = () => {
    if (source[index] !== '"') throw new Error(`Expected JSON string at line ${line}`);
    advance();
    let value = '';
    while (index < source.length) {
      const character = source[index];
      if (character === '"') {
        advance();
        return value;
      }
      if (character === '\\') {
        advance();
        value += source[index];
        advance();
      } else {
        value += character;
        advance();
      }
    }
    throw new Error(`Unterminated JSON string at line ${line}`);
  };

  let readValue;
  const readObject = () => {
    advance();
    const seen = new Map();
    skipWhitespace();
    if (source[index] === '}') {
      advance();
      return;
    }
    while (index < source.length) {
      skipWhitespace();
      const keyLine = line;
      const key = readString();
      if (seen.has(key)) {
        duplicates.push({ path: [...path, key].join('.'), firstLine: seen.get(key), duplicateLine: keyLine });
      } else {
        seen.set(key, keyLine);
      }
      skipWhitespace();
      if (source[index] !== ':') throw new Error(`Expected ':' after ${key} at line ${line}`);
      advance();
      path.push(key);
      readValue();
      path.pop();
      skipWhitespace();
      if (source[index] === ',') {
        advance();
        continue;
      }
      if (source[index] === '}') {
        advance();
        return;
      }
      throw new Error(`Expected ',' or '}' at line ${line}`);
    }
    throw new Error(`Unterminated JSON object at line ${line}`);
  };
  const readArray = () => {
    advance();
    let item = 0;
    skipWhitespace();
    if (source[index] === ']') {
      advance();
      return;
    }
    while (index < source.length) {
      path.push(String(item));
      readValue();
      path.pop();
      item += 1;
      skipWhitespace();
      if (source[index] === ',') {
        advance();
        continue;
      }
      if (source[index] === ']') {
        advance();
        return;
      }
      throw new Error(`Expected ',' or ']' at line ${line}`);
    }
    throw new Error(`Unterminated JSON array at line ${line}`);
  };
  readValue = () => {
    skipWhitespace();
    if (source[index] === '{') return readObject();
    if (source[index] === '[') return readArray();
    if (source[index] === '"') {
      readString();
      return;
    }
    while (index < source.length && !/[\s,\]}]/.test(source[index])) advance();
  };

  readValue();
  return duplicates;
}

function collectEmptyGroups(value, prefix = '', output = []) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return output;
  const entries = Object.entries(value);
  if (prefix && entries.length === 0) output.push(prefix);
  for (const [key, child] of entries) {
    collectEmptyGroups(child, prefix ? `${prefix}.${key}` : key, output);
  }
  return output;
}
const flattened = Object.fromEntries(Object.entries(localeData).map(([locale, data]) => [locale, flatten(data)]));
const duplicateJsonKeys = Object.entries(localeFiles).flatMap(([locale, file]) => (
  findDuplicateJsonKeys(fs.readFileSync(file, 'utf8')).map((duplicate) => ({ locale, ...duplicate }))
));
const emptyGroups = Object.entries(localeData).flatMap(([locale, data]) => (
  collectEmptyGroups(data).map((group) => ({ locale, group }))
));
const zhKeys = new Set(flattened.zh.keys());
const enKeys = new Set(flattened.en.keys());
const onlyZh = [...zhKeys].filter((key) => !enKeys.has(key)).sort();
const onlyEn = [...enKeys].filter((key) => !zhKeys.has(key)).sort();

const sourceFiles = collectSourceFiles(sourceRoot);
const sourceText = sourceFiles.map((file) => fs.readFileSync(file, 'utf8')).join('\n');
const exactReferences = new Set();
for (const key of zhKeys) {
  if (sourceText.includes(`'${key}'`) || sourceText.includes(`"${key}"`) || sourceText.includes(`\`${key}\``)) {
    exactReferences.add(key);
  }
}

// Literal t('...') / t("...") / t(`...`) calls must resolve in both locales.
// Dynamic template calls are checked separately through their prefixes below.
const literalReferences = new Set();
for (const match of sourceText.matchAll(/\bt\(\s*(['"\u0060])([^'"\u0060$]+)\1/g)) {
  literalReferences.add(match[2]);
}
const missingReferences = [...literalReferences]
  .filter((key) => !zhKeys.has(key) || !enKeys.has(key))
  .sort();

const placeholders = (value) => [...String(value).matchAll(/\{([^{}]+)\}/g)]
  .map((match) => match[1])
  .sort()
  .join('|');
const placeholderMismatches = [];
for (const [key, value] of flattened.zh) {
  const english = flattened.en.get(key);
  if (typeof value === 'string' && typeof english === 'string' && placeholders(value) !== placeholders(english)) {
    placeholderMismatches.push({ key, zh: placeholders(value), en: placeholders(english) });
  }
}

const dynamicPrefixes = new Set();
for (const match of sourceText.matchAll(/\bt\(\s*`([^$`]+)\$\{/g)) {
  dynamicPrefixes.add(match[1]);
}
const dynamicReferences = new Set([...zhKeys].filter((key) => (
  [...dynamicPrefixes].some((prefix) => key.startsWith(prefix))
)));
const usedKeys = new Set([...exactReferences, ...dynamicReferences]);
const unusedKeys = [...zhKeys].filter((key) => !usedKeys.has(key)).sort();

const duplicateValues = new Map();
for (const [key, value] of flattened.zh) {
  if (typeof value !== 'string' || !value.trim()) continue;
  const keys = duplicateValues.get(value) ?? [];
  keys.push(key);
  duplicateValues.set(value, keys);
}
const duplicateGroups = [...duplicateValues.entries()]
  .filter(([, keys]) => keys.length > 1)
  .sort(([left], [right]) => left.localeCompare(right));

globalThis.console.log(`i18n keys: zh=${zhKeys.size}, en=${enKeys.size}`);
globalThis.console.log(`source coverage: exact=${exactReferences.size}, dynamic=${dynamicReferences.size}`);
globalThis.console.log(`duplicate value groups: ${duplicateGroups.length}`);

if (onlyZh.length || onlyEn.length || unusedKeys.length || missingReferences.length || placeholderMismatches.length || duplicateJsonKeys.length || emptyGroups.length) {
  if (onlyZh.length) globalThis.console.error(`Only in zh.json:\n${onlyZh.join('\n')}`);
  if (onlyEn.length) globalThis.console.error(`Only in en.json:\n${onlyEn.join('\n')}`);
  if (unusedKeys.length) globalThis.console.error(`Unused translation keys:\n${unusedKeys.join('\n')}`);
  if (missingReferences.length) globalThis.console.error(`Missing translation keys referenced by t():\n${missingReferences.join('\n')}`);
  if (placeholderMismatches.length) {
    globalThis.console.error('Placeholder mismatches between zh.json and en.json:');
    for (const item of placeholderMismatches) {
      globalThis.console.error(`  ${item.key}: zh={${item.zh}} en={${item.en}}`);
    }
  }
  if (duplicateJsonKeys.length) {
    globalThis.console.error('Duplicate JSON keys:');
    for (const item of duplicateJsonKeys) {
      globalThis.console.error(`  ${item.locale}: ${item.path} (lines ${item.firstLine} and ${item.duplicateLine})`);
    }
  }
  if (emptyGroups.length) {
    globalThis.console.error('Empty translation groups:');
    for (const item of emptyGroups) {
      globalThis.console.error(`  ${item.locale}: ${item.group}`);
    }
  }
  globalThis.process.exitCode = 1;
}

if (duplicateGroups.length) {
  globalThis.console.log('Duplicate values are reported only; keys are kept separate when their page semantics differ.');
}
