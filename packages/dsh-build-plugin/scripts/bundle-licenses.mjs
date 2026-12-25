import { readdirSync, readFileSync, writeFileSync } from 'node:fs';

const root = new URL('../../../', import.meta.url);
const licenseDirectory = 'crates/dsh-build-tui/licenses/';
const paths = [
  'NOTICE',
  'LICENSE',
  ...readdirSync(new URL(licenseDirectory, root)).sort().map(name => licenseDirectory + name),
];
const contents = paths.map(path => {
  const source = readFileSync(new URL(path, root), 'utf8');
  return `===== ${path} =====\n\n${source.trimEnd()}\n`;
});
writeFileSync(new URL('../lib/THIRD_PARTY_LICENSES.txt', import.meta.url), contents.join('\n'));
