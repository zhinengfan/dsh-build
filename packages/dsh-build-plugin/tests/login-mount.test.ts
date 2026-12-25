/**
 * 挂载形状。
 *
 * - `src/index.ts` 的 `inject` 声明 `'authorization'` —— 插件在 seam 就绪后
 *   可见 `ctx.authorization`（宿主 `dsh-base` 自 0.1.7-rc.2 起自带该行，
 *   在 0.2.0-rc.2 上实测 `list` = 42 条）。
 * - `cordis.patch.yml` **不含** authorization 行 —— 契约要求 patch 行缺席
 *   （待定子项四的实测收缩：重复行反而破坏组合）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

import { inject } from '../src/index.js';

test('inject 含 authorization（ctx.authorization 在 seam 就绪后可见）', () => {
  assert.ok(
    inject.includes('authorization'),
    `inject 必须声明 'authorization'：${JSON.stringify(inject)}`,
  );
});

test('cordis.patch.yml 不含 authorization 行（宿主 dsh-base 已自带，契约要求缺席）', () => {
  // 测试从包根运行（pnpm test 的 cwd）；路径按 composition-boundary.test.ts
  // 的先例用 cwd 相对定位。
  const text = readFileSync(resolve('cordis.patch.yml'), 'utf8');
  assert.ok(
    !text.includes('authorization'),
    'cordis.patch.yml 不得出现 authorization（补丁行由宿主 dsh-base 自带）',
  );
});
