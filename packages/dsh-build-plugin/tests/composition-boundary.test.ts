import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { parse } from 'yaml';
import ts from 'typescript';

/** Local relative import/export targets of one source file, with the literal specifier. */
function localImports(path: string): Array<{ target: string; specifier: string }> {
  const source = ts.createSourceFile(path, readFileSync(path, 'utf8'), ts.ScriptTarget.Latest, true);
  const imports: Array<{ target: string; specifier: string }> = [];
  for (const statement of source.statements) {
    if (!ts.isImportDeclaration(statement) && !ts.isExportDeclaration(statement)) continue;
    const specifier = statement.moduleSpecifier;
    if (!specifier || !ts.isStringLiteralLike(specifier) || !specifier.text.startsWith('.')) continue;
    imports.push({
      target: resolve(dirname(path), specifier.text.replace(/\.(?:js|ts)$/, '') + '.ts'),
      specifier: specifier.text,
    });
  }
  return imports;
}

// The root may import its workers; workers must never import the root to dispatch.
test('E1 source modules have no composition-root back edge or lifecycle-to-actions import', () => {
  const root = resolve('src');
  const violations: string[] = [];
  const inspect = (directory: string): void => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name);
      if (entry.isDirectory()) { inspect(path); continue; }
      if (!path.endsWith('.ts')) continue;
      for (const { target, specifier } of localImports(path)) {
        if (target === join(root, 'index.ts') || (path === join(root, 'lifecycle.ts') && target === join(root, 'actions.ts'))) {
          violations.push(`${path} -> ${specifier}`);
        }
      }
    }
  };
  inspect(root);
  assert.deepEqual(violations, []);
});

test('leaf lifecycle modules keep their narrow dependency direction', () => {
  const root = resolve('src');
  const forbidden = new Set([
    join(root, 'index.ts'),
    join(root, 'lifecycle.ts'),
    join(root, 'actions.ts'),
  ]);
  const violations: string[] = [];
  for (const moduleName of ['live-entry', 'diagnostics', 'teardown']) {
    const path = join(root, 'runtime', `${moduleName}.ts`);
    for (const { target, specifier } of localImports(path)) {
      if (forbidden.has(target)) violations.push(`${path} -> ${specifier}`);
    }
  }
  assert.deepEqual(violations, []);
});

const WEB_STACK_SPECIFIER = /dsh-(?:client|web)[-/]|dsh-cordis-client|(?:^|\/)dsh-(?:headless|web)(?:\/|$)|^(?:(?:node:)?(?:http|https|http2)|undici|node-fetch|axios|(?:vscode-)?jsonrpc|json-rpc-2\.0)(?:\/|$)/;

function collectWebStackImports(fileName: string, source: string): string[] {
  const found: string[] = [];
  const sourceFile = ts.createSourceFile(fileName, source, ts.ScriptTarget.Latest, true);
  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression)
        && ts.isIdentifier(node.expression.expression)
        && node.expression.expression.text === 'globalThis' && node.expression.name.text === 'fetch') {
      found.push('globalThis.fetch');
    } else if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) {
      const specifier = node.moduleSpecifier;
      if (specifier !== undefined && ts.isStringLiteralLike(specifier) && WEB_STACK_SPECIFIER.test(specifier.text)) {
        found.push(specifier.text);
      }
    } else if (ts.isExternalModuleReference(node) || ts.isImportTypeNode(node)) {
      const value = ts.isExternalModuleReference(node) ? node.expression :
        ts.isLiteralTypeNode(node.argument) ? node.argument.literal : undefined;
      if (value && ts.isStringLiteralLike(value) && WEB_STACK_SPECIFIER.test(value.text)) found.push(value.text);
    } else if (ts.isCallExpression(node) && node.arguments.length > 0 && ts.isStringLiteralLike(node.arguments[0]!)) {
      const callee = node.expression;
      const name = ts.isIdentifier(callee) ? callee.text : callee.kind === ts.SyntaxKind.ImportKeyword ? 'import' : undefined;
      if (name === 'require' || name === 'import') {
        const specifier = node.arguments[0]!.text;
        if (WEB_STACK_SPECIFIER.test(specifier)) found.push(specifier);
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return found;
}

test('red line: main-side src/ imports no DSH web/client stack module (baseline: zero)', () => {
  const root = resolve('src');
  const violations: string[] = [];
  const inspect = (directory: string): void => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name);
      if (entry.isDirectory()) { inspect(path); continue; }
      if (!path.endsWith('.ts')) continue;
      for (const specifier of collectWebStackImports(path, readFileSync(path, 'utf8'))) {
        violations.push(`${path} -> ${specifier}`);
      }
    }
  };
  inspect(root);
  assert.deepEqual(violations, []);
});

test('runtime boundary rejects direct transports and headless entry points', () => {
  const source = [
    "import http = require('node:http');",
    "type T = import('vscode-jsonrpc/node').T;",
    "export * from 'https';",
    "await import(`@deepseek-ai/dsh-headless`);",
    "import { request } from 'undici';",
    "await globalThis.fetch(url);",
    "git.fetch(cwd);",
    "// require('node:http2')",
  ].join('\n');
  assert.deepEqual(collectWebStackImports('sample.ts', source),
    ['node:http', 'vscode-jsonrpc/node', 'https', '@deepseek-ai/dsh-headless', 'undici', 'globalThis.fetch']);
});

test('red-line scanner self-check: web-stack imports are caught, sanctioned host seam imports are not', () => {
  assert.deepEqual(
    collectWebStackImports('a.ts', `import { slots } from '@deepseek-ai/dsh-client-ui-slots';`),
    ['@deepseek-ai/dsh-client-ui-slots'],
  );
  assert.deepEqual(
    collectWebStackImports('b.ts', `import type { BootGraph } from '@deepseek-ai/dsh-web-app';`),
    ['@deepseek-ai/dsh-web-app'],
    'type-only import 同样违规（红线管整张 import 面）',
  );
  assert.deepEqual(
    collectWebStackImports('c.ts', `const modules = require('@deepseek-ai/dsh-client-modules');`),
    ['@deepseek-ai/dsh-client-modules'],
  );
  assert.deepEqual(
    collectWebStackImports('d.ts', `const runner = await import('@deepseek-ai/dsh-cordis-client-runner');`),
    ['@deepseek-ai/dsh-cordis-client-runner'],
  );
  assert.deepEqual(
    collectWebStackImports('e.ts', `const m = require('dsh-web-fetch-http');`),
    ['dsh-web-fetch-http'],
    '裸包名形态同样拒绝',
  );
  assert.deepEqual(
    collectWebStackImports(
      'f.ts',
      `import type {} from '@deepseek-ai/dsh-settings';\n` +
        `import { webServer } from '@deepseek-ai/dsh-host-webserver';\n` +
        `import { resolveConfig } from '@deepseek-ai/cordis';`,
    ),
    [],
    '宿主半侧合法 seam 不在拒绝面内',
  );
});

/** Flatten a patch document into every row (insert lists and group configs included). */
function flattenRows(rows: unknown): Array<Record<string, unknown>> {
  if (!Array.isArray(rows)) return [];
  return rows.flatMap((row) => {
    if (row === null || typeof row !== 'object') return [];
    const record = row as Record<string, unknown>;
    const config = record.config;
    const plugins = config !== null && typeof config === 'object' && 'plugins' in config
      ? config.plugins : undefined;
    return [record, ...flattenRows(record.insert), ...flattenRows(config), ...flattenRows(plugins)];
  });
}

/** Scan a flattened patch row list for web-stack rows. */
function collectPatchWebViolations(rows: Array<Record<string, unknown>>): string[] {
  // 宿主 `dsh-web-app` 对外暴露的行集合：web-startup / web-runtime / client-hmr /
  // modules / settings-controller + 浏览器 roster（connection / api-remotes /
  // cordis-client-runner / ui-*——ui-* 的包名已被 WEB_STACK_SPECIFIER 覆盖）。
  const WEB_ROW_IDS = new Set([
    'web-startup',
    'web-runtime',
    'client-hmr',
    'modules',
    'settings-controller',
    'connection',
    'api-remotes',
    'cordis-client-runner',
  ]);
  const violations: string[] = [];
  for (const row of rows) {
    const id = row['id'];
    const name = typeof row['name'] === 'string' ? row['name'] : '';
    if (typeof id === 'string' && WEB_ROW_IDS.has(id)) violations.push(`row id "${id}" is a dsh-web-app line-collection row`);
    if (
      WEB_STACK_SPECIFIER.test(name) ||
      /@deepseek-ai\/dsh-api-(?:settings|remotes)/.test(name)
    ) {
      violations.push(`row name "${name}" is a web-stack module`);
    }
  }
  return violations;
}

const bundlePatches = ['./cordis.patch.yml', './agent-presets.patch.yml'];

test('red line: bundle patches carry only the loopback OAuth server in the web stack', () => {
  const rows = bundlePatches.flatMap(path => flattenRows(parse(readFileSync(resolve(path), 'utf8'))));
  assert.deepEqual(collectPatchWebViolations(rows), []);

  // 被豁免的那条既有回环行：恰一条，且三道栅栏的栅面前两条（唯一 web 行、
  // 回环字面量 + port 0）钉死在这里（第三道栅栏在 login-account.ts 代码内）。
  const servers = rows.filter((row) => row['id'] === 'webserver');
  assert.equal(servers.length, 1, 'exactly one webserver row (批 2 OAuth 回环行)');
  assert.equal(servers[0]!['name'], '@deepseek-ai/dsh-host-webserver');
  assert.deepEqual(servers[0]!['config'], { host: '127.0.0.1', port: 0 }, 'loopback literal + OS-assigned port 0');
});

// bundle 声明是「哪份组合 patch 被加载」的唯一来源：上面那条红线门扫的正是它
// 指向的文件，所以这行声明必须钉住（原先挂在已删除的 Web 卡声明测试里）。
test('bundle declaration names the composition patches this gate scans', () => {
  const manifest = JSON.parse(readFileSync(resolve('package.json'), 'utf8')) as {
    dsh?: { bundle?: unknown };
  };
  assert.deepEqual(manifest.dsh?.bundle, { platforms: ['darwin', 'linux'], patch: bundlePatches });
});

test('red-line patch scanner self-check: dsh-web-app line-collection rows are caught, the webserver carrier is not', () => {
  assert.deepEqual(
    collectPatchWebViolations([
      { id: 'dsh-build', name: '@dsh-build/tui' },
      { id: 'web-runtime', name: '@deepseek-ai/dsh-web-app' },
      { id: 'modules', name: '@deepseek-ai/dsh-client-modules' },
      { id: 'settings-controller', name: '@deepseek-ai/dsh-api-settings-controller' },
      { id: 'some-ui', name: '@deepseek-ai/dsh-client-ui-slots' },
      { id: 'runner', name: '@deepseek-ai/dsh-cordis-client-runner' },
    ]),
    [
      'row id "web-runtime" is a dsh-web-app line-collection row',
      'row name "@deepseek-ai/dsh-web-app" is a web-stack module',
      'row id "modules" is a dsh-web-app line-collection row',
      'row name "@deepseek-ai/dsh-client-modules" is a web-stack module',
      'row id "settings-controller" is a dsh-web-app line-collection row',
      'row name "@deepseek-ai/dsh-api-settings-controller" is a web-stack module',
      'row name "@deepseek-ai/dsh-client-ui-slots" is a web-stack module',
      'row name "@deepseek-ai/dsh-cordis-client-runner" is a web-stack module',
    ],
  );
  assert.deepEqual(
    collectPatchWebViolations([
      { id: 'webserver', name: '@deepseek-ai/dsh-host-webserver', config: { host: '127.0.0.1', port: 0 } },
    ]),
    [],
    '回环 webserver 行（dsh-host-webserver）不是 web 栈行',
  );
});
