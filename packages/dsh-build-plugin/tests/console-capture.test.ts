/**
 * console guard: while the TUI owns the terminal, JS console writes must
 * not reach the terminal streams. Flush only after release.
 * Regression for the reported "host log line
 * sits in the composer and survives repaints" defect (upstream
 * `dsh-llm-deepseek-api-key` reports its model listing with `console.error`).
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { captureConsoleWrites } from '../src/runtime/console-capture.js';

type Write = (...args: unknown[]) => unknown;

function withProcessStreams(
  run: (calls: Array<{ stream: 'stdout' | 'stderr'; args: unknown[] }>) => void,
): void {
  const stdout = process.stdout as unknown as { write: Write };
  const stderr = process.stderr as unknown as { write: Write };
  const originalStdout = stdout.write;
  const originalStderr = stderr.write;
  const calls: Array<{ stream: 'stdout' | 'stderr'; args: unknown[] }> = [];
  stdout.write = (...args: unknown[]) => {
    calls.push({ stream: 'stdout', args });
    return true;
  };
  stderr.write = (...args: unknown[]) => {
    calls.push({ stream: 'stderr', args });
    return true;
  };
  try {
    run(calls);
  } finally {
    stdout.write = originalStdout;
    stderr.write = originalStderr;
  }
}

function captureLines() {
  const stored: string[] = [];
  const capture = captureConsoleWrites({
    label: 'test',
    flush: (text) => stored.push(...text.trimEnd().split('\n').slice(1).map(line => line.slice(2))),
  });
  return { capture, stored };
}

test('持屏期间 stdout/stderr 不外泄，释放后恢复且不重复 flush', () => {
  withProcessStreams((terminalCalls) => {
    const stdoutBefore = process.stdout.write;
    const stderrBefore = process.stderr.write;
    const flushed: string[] = [];
    const capture = captureConsoleWrites({ label: 'test', flush: (text) => flushed.push(text) });
    console.error('[llm-deepseek-api-key] model listing from https://api.deepseek.com/models loaded 2 model(s), skipped 0 row(s)');
    process.stdout.write('stdout line\n');
    assert.deepEqual(terminalCalls, [], '终端流上没有任何字节');
    assert.equal(capture.buffered(), 2);
    assert.deepEqual(flushed, []);
    capture.release();
    assert.match(flushed[0]!, /console.stderr: .*model listing/);
    assert.match(flushed[0]!, /console.stdout: stdout line/);
    assert.equal(process.stdout.write, stdoutBefore, 'stdout 写出口已恢复');
    assert.equal(process.stderr.write, stderrBefore, 'stderr 写出口已恢复');
    process.stdout.write('after release\n');
    assert.deepEqual(
      (terminalCalls as Array<{ args: unknown[] }>).at(-1)?.args[0],
      'after release\n',
      '释放后回到原流',
    );
    capture.release();
    assert.equal(flushed.length, 1, 'release 幂等');
  });
});

test('行进有界缓冲，终端归还后一次性写 stderr', () => {
  withProcessStreams((terminalCalls) => {
    const flushed: string[] = [];
    const capture = captureConsoleWrites({
      label: 'test',
      flush: (text) => flushed.push(text),
    });
    console.error('[llm-deepseek-api-key] model listing from https://api.deepseek.com/models loaded 2 model(s), skipped 0 row(s)');
    assert.equal(capture.buffered(), 1);
    assert.deepEqual(terminalCalls, [], '持屏期间终端干净');
    assert.deepEqual(flushed, [], '释放前不打印');
    capture.release();
    assert.equal(capture.buffered(), 0, 'flush 后清空');
    assert.equal(flushed.length, 1);
    assert.match(flushed[0]!, /^\[test\] host console output captured while the TUI owned the terminal \(1 line\(s\)\):\n/);
    assert.match(flushed[0]!, /  \[test\] console\.stderr: \[llm-deepseek-api-key\] model listing from/);
    assert.deepEqual(terminalCalls, [], 'flush 只走注入的 sink');
  });
});

test('跨 write 的半行合并，释放时补出残余半行', () => {
  withProcessStreams(() => {
    const { capture, stored } = captureLines();
    process.stdout.write('part');
    process.stdout.write('-ial\n');
    assert.equal(capture.buffered(), 1);
    process.stdout.write('tail without newline');
    assert.equal(capture.buffered(), 1, '半行不提前入队');
    capture.release();
    assert.deepEqual(stored, ['[test] console.stdout: part-ial', '[test] console.stdout: tail without newline']);
  });
});

test('缓冲有界：只保留最新行并报告省略数量', () => {
  withProcessStreams(() => {
    const flushed: string[] = [];
    const capture = captureConsoleWrites({
      label: 'test',
      maxLines: 2,
      flush: (text) => flushed.push(text),
    });
    for (let i = 0; i < 4; i += 1) process.stderr.write(`line ${i}\n`);
    assert.equal(capture.buffered(), 2);
    capture.release();
    assert.match(flushed[0]!, /\(2 line\(s\), 2 older line\(s\) omitted\):/);
    assert.match(flushed[0]!, /line 3/);
    assert.doesNotMatch(flushed[0]!, /line 0/);
  });
});

test('无换行的连续写入有界：只留截断前缀，换行后才落一行并恢复后续行', () => {
  withProcessStreams(() => {
    const { capture, stored } = captureLines();
    for (let i = 0; i < 50; i += 1) process.stderr.write('x'.repeat(1024));
    assert.equal(capture.buffered(), 0);
    assert.ok(capture.pendingChars() <= 4097, `未完成行有界（实际 ${capture.pendingChars()}）`);
    process.stderr.write('\n');
    assert.equal(capture.buffered(), 1);
    process.stderr.write('next line\n');
    assert.equal(capture.buffered(), 2);
    capture.release();
    assert.equal(stored[0], `[test] console.stderr: ${'x'.repeat(4096)}…`);
    assert.equal(stored[1], '[test] console.stderr: next line');
    assert.equal(capture.pendingChars(), 0);
  });
});

test('溢出后续写丢弃到换行前，不无限增长；释放时补出截断行', () => {
  withProcessStreams(() => {
    const { capture, stored } = captureLines();
    process.stdout.write('y'.repeat(10000));
    assert.equal(stored.length, 0);
    assert.ok(capture.pendingChars() <= 4097);
    assert.equal(capture.buffered(), 0);
    capture.release();
    assert.equal(stored.length, 1, '释放时把残余超长行作为一行输出');
    assert.equal(stored[0], `[test] console.stdout: ${'y'.repeat(4096)}…`);
    assert.equal(capture.pendingChars(), 0);
  });
});

test('flush 自身抛错不破坏释放路径', () => {
  withProcessStreams(() => {
    const capture = captureConsoleWrites({
      label: 'test',
      flush: () => {
        throw new Error('stderr closed');
      },
    });
    process.stderr.write('boom\n');
    assert.doesNotThrow(() => capture.release());
    assert.equal(capture.buffered(), 0);
  });
});

test('回调参数兼容 write(chunk, callback) 且返回 true', () => {
  withProcessStreams(() => {
    const { capture, stored } = captureLines();
    let called = false;
    const accepted = (process.stderr.write as unknown as Write)('chunk\n', () => {
      called = true;
    });
    assert.equal(accepted, true);
    assert.equal(called, true);
    capture.release();
    assert.deepEqual(stored, ['[test] console.stderr: chunk']);
  });
});

test('Uint8Array chunk 按 UTF-8 解码', () => {
  withProcessStreams(() => {
    const { capture, stored } = captureLines();
    (process.stdout.write as unknown as Write)(Buffer.from('日志\n', 'utf8'));
    capture.release();
    assert.deepEqual(stored, ['[test] console.stdout: 日志']);
  });
});
