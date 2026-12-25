/**
 * acceptance tests (note: `[test: tests/config-layering.test.ts]`).
 *
 * Covers the layering contract: schema defaults < composition base < global
 * settings (official ctx.settings) < workspace overlay < session overlay, with
 * LATER LAYERS OVERRIDING ONLY THE FIELDS THEY DECLARE. Also covers the
 * workspace overlay carrier (`<cwd>/.dsh-build/settings.yaml`, namespaced or
 * flat, YAML via the official `yaml` package) and the Rust control DTO shape.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import {
  VISIBILITY_DEFAULTS,
  normalizeVisibilityPatch,
  resolveVisibilitySettings,
  visibilityToControlPayload,
} from '../src/config/schema.js';
import { loadWorkspaceOverlay } from '../src/config/workspace.js';

test('defaults < base < global < workspace < session，后层只覆盖声明字段', () => {
  // Composition base declares one field; everything else falls to defaults.
  const base = normalizeVisibilityPatch({ showTurn: true });
  assert.deepEqual(base, { showTurn: true });
  assert.equal(resolveVisibilitySettings(base, {}, {}, {}).showTurn, true);
  assert.equal(resolveVisibilitySettings(base, {}, {}, {}).showTool, true, 'default kept');
  assert.equal(
    resolveVisibilitySettings(base, {}, {}, {}).thinkingCollapsed,
    true,
    'default kept',
  );

  // Global layer declares showTool:false — base's showTurn stays true.
  const global = normalizeVisibilityPatch({ showTool: false });
  const two = resolveVisibilitySettings(base, global, {}, {});
  assert.equal(two.showTool, false);
  assert.equal(two.showTurn, true, 'base field untouched by global');
  assert.equal(two.showStep, false, 'default kept');

  // Workspace declares showStep:true — global's showTool stays false.
  const workspace = normalizeVisibilityPatch({ showStep: true });
  const three = resolveVisibilitySettings(base, global, workspace, {});
  assert.equal(three.showStep, true);
  assert.equal(three.showTool, false, 'global untouched by workspace');
  assert.equal(three.showTurn, true, 'base untouched');

  // Session (v1 memory) overrides only what it declares.
  const session = normalizeVisibilityPatch({ showTurn: false, thinkingCollapsed: false });
  const four = resolveVisibilitySettings(base, global, workspace, session);
  assert.equal(four.showTurn, false, 'session wins over base');
  assert.equal(four.thinkingCollapsed, false, 'session declares it');
  assert.equal(four.showTool, false, 'global untouched by session');
  assert.equal(four.showStep, true, 'workspace untouched by session');
});

test('normalize 只接受已知布尔键，忽略噪声与非法值', () => {
  assert.deepEqual(
    normalizeVisibilityPatch({ showTurn: true, showStep: 'yes', other: 1, showTool: false }),
    { showTurn: true, showTool: false },
  );
  assert.deepEqual(normalizeVisibilityPatch(null), {});
  assert.deepEqual(normalizeVisibilityPatch(42), {});
  assert.deepEqual(normalizeVisibilityPatch(undefined), {});
});

test('workspace overlay：namespaced 与 flat 两种形状均可读', () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-build-overlay-'));
  try {
    mkdirSync(join(dir, '.dsh-build'), { recursive: true });
    writeFileSync(
      join(dir, '.dsh-build', 'settings.yaml'),
      [
        'dsh-build-workspace:',
        '  showTurn: true',
        '  showTool: false',
        '',
        '# 其他 future section 共享此文件，dsh-build 只读自己的键',
        'other-section:',
        '  anything: 1',
        '',
      ].join('\n'),
      'utf8',
    );
    const patch = loadWorkspaceOverlay(dir);
    assert.deepEqual(patch, { showTurn: true, showTool: false });

    // Flat shape fallback.
    writeFileSync(join(dir, '.dsh-build', 'settings.yaml'), 'showStep: true\n', 'utf8');
    assert.deepEqual(loadWorkspaceOverlay(dir), { showStep: true });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('workspace overlay：缺失/坏文件/无 cwd 时返回 null（层为空）', () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-build-overlay-'));
  try {
    assert.equal(loadWorkspaceOverlay(undefined), null);
    assert.equal(loadWorkspaceOverlay(''), null);
    assert.equal(loadWorkspaceOverlay(join(dir, 'no-such-dir')), null, 'ENOENT');
    mkdirSync(join(dir, '.dsh-build'), { recursive: true });
    // Malformed YAML: contained — either null or an empty patch, never a
    // crash and never garbage keys.
    writeFileSync(join(dir, '.dsh-build', 'settings.yaml'), ':: not yaml [\n', 'utf8');
    const bad = loadWorkspaceOverlay(dir);
    assert.ok(bad === null || Object.keys(bad!).length === 0, 'malformed YAML contained');
    writeFileSync(join(dir, '.dsh-build', 'settings.yaml'), '- just\n- a list\n', 'utf8');
    assert.equal(loadWorkspaceOverlay(dir), null, 'non-object doc');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('Rust control DTO 形状：只含 visibility 键', () => {
  const resolved = resolveVisibilitySettings(
    { showTurn: true },
    { showTool: false },
    {},
    {},
  );
  const payload = visibilityToControlPayload(resolved);
  assert.deepEqual(payload, {
    showTool: false,
    showThinking: true,
    thinkingCollapsed: true,
    showTurn: true,
    showStep: false,
    showTimeline: false,
  });
  assert.deepEqual(
    Object.keys(visibilityToControlPayload(VISIBILITY_DEFAULTS)).sort(),
    ['showStep', 'showThinking', 'showTimeline', 'showTool', 'showTurn', 'thinkingCollapsed'],
  );
});
