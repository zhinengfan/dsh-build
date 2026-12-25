import { createHash } from 'node:crypto';
import { access, constants, readFile, stat } from 'node:fs/promises';
import { homedir } from 'node:os';
import { isAbsolute, join } from 'node:path';
import { FiberState, type Context } from '@deepseek-ai/cordis';
import { parseDocument } from 'yaml';

const plugin = '@deepseek-ai/dsh-hooks-claude-code';
const protocol = '@deepseek-ai/dsh-hook-protocol';
const entryId = 'orca-agent-hooks';

interface Profile {
  dir?: string;
  name?: string;
  home?: string;
  installAnchor?: string;
}

interface HookEntry {
  disabled?: boolean;
  subtree?: Loader;
  options?: { id?: string; name: string; disabled?: boolean; config?: { configPath?: string } };
  fiber?: { state: FiberState };
}

interface Loader {
  entries?(): Iterable<HookEntry>;
  store?: Record<string, HookEntry>;
}

function* entries(loader: Loader): Iterable<HookEntry> {
  if (loader.entries) {
    yield* loader.entries();
    return;
  }
  for (const entry of Object.values(loader.store ?? {})) {
    yield entry;
    if (entry.subtree) yield* entries(entry.subtree);
  }
}

function active(entry: HookEntry) {
  return entry.options?.id === entryId && entry.options.name === plugin
    && entry.disabled !== true && entry.options.disabled !== true && entry.fiber?.state === FiberState.ACTIVE;
}

export interface ProbeOptions {
  env: NodeJS.ProcessEnv;
  home: string;
  profile?: Profile;
  entry?: HookEntry;
  bootMs?: number;
  baselines?: Map<string, BootConfig>;
}

interface FileStamp {
  ino: number;
  mtimeMs: number;
  ctimeMs: number;
  size: number;
}

type BootConfig = { existed: false; valid: false } | (FileStamp & {
  existed: true;
  valid: boolean;
  sha256: string;
});

const processBaselines = new Map<string, BootConfig>();

function sameStamp(a: FileStamp, b: FileStamp) {
  return a.ino === b.ino && a.mtimeMs === b.mtimeMs && a.ctimeMs === b.ctimeMs && a.size === b.size;
}

function cachedFile<T>(parse: (source: string) => T, verifyContent = false) {
  const cache = new Map<string, FileStamp & { sha256: string; value: T }>();
  return async (path: string) => {
    try {
      const info = await stat(path);
      if (!info.isFile()) return;
      const { ino, mtimeMs, ctimeMs, size } = info;
      const previous = cache.get(path);
      const hit = previous && sameStamp(previous, info);
      if (hit && !verifyContent) return previous;
      const bytes = await readFile(path);
      const sha256 = createHash('sha256').update(bytes).digest('hex');
      if (previous && hit && previous.sha256 === sha256) return previous;
      const result = { ino, mtimeMs, ctimeMs, size, sha256, value: parse(bytes.toString('utf8')) };
      cache.set(path, result);
      return result;
    } catch {
      cache.delete(path);
      return undefined;
    }
  };
}

async function readableEndpoint(path?: string): Promise<boolean> {
  if (!path) return false;
  try {
    await access(path, constants.R_OK);
    return (await stat(path)).isFile();
  } catch {
    return false;
  }
}

const readVersion = cachedFile(source => {
  try {
    const version: unknown = JSON.parse(source)?.version;
    if (typeof version === 'string' && /^\d+\.\d+\.\d+[-+.\w]*$/.test(version)) return version;
  } catch {
    return undefined;
  }
});

export async function packageVersion(path?: string) {
  return path ? (await readVersion(path))?.value : undefined;
}

const readPatch = cachedFile(source => {
  const doc = parseDocument(source, { logLevel: 'silent' });
  if (doc.errors.length) return;
  const patches: unknown = doc.toJS();
  if (!Array.isArray(patches)) return;
  let path: unknown;
  for (const patch of patches) {
    if (patch?.id === entryId && patch.disabled === true) return;
    if (!Array.isArray(patch?.insert)) continue;
    for (const row of patch.insert) {
      if (row?.id !== entryId || row.name !== plugin || row.disabled === true) continue;
      path = row.config?.configPath;
    }
  }
  if (typeof path === 'string') return path;
});

async function configPathAt(dir: string, home: string) {
  const path = (await readPatch(join(dir, 'cordis.patch.yml')))?.value;
  if (path?.startsWith('~/')) return join(home, path.slice(2));
  if (path && isAbsolute(path)) return path;
}

const scriptWord = /'(?:[^']|'\\'')*'|"[^"$`\\]*"|\/[\w./-]+/;
const invoke = new RegExp(`^(?:exec\\s+)?(?:(?:/bin/)?sh\\s+)?(${scriptWord.source})$`);
const paneGuard = 'if [ -n "${ORCA_PANE_KEY-}${ORCA_AGENT_PANE-}" ] && ';
const fileGuards = new RegExp(`^\\[ -f (${scriptWord.source}) \\] && \\[ -r (${scriptWord.source}) \\] && `);
const executableGuard = new RegExp(`^\\[ -x (${scriptWord.source}) \\]; then (.+?); (?:else (?:cat >/dev/null|\\{ command -p cat 2>/dev/null \\|\\| cat; \\} >/dev/null 2>&1 \\|\\| :); )?fi$`);

function unquote(word: string) {
  if (word.startsWith("'")) return word.slice(1, -1).replaceAll("'\\''", "'");
  return word.startsWith('"') ? word.slice(1, -1) : word;
}

function stopScript(command: string) {
  const guards: string[] = [];
  if (command.startsWith('if ')) {
    if (command.startsWith(paneGuard)) {
      const files = fileGuards.exec(command.slice(paneGuard.length));
      if (!files?.[1] || !files[2]) return;
      guards.push(files[1], files[2]);
      command = command.slice(paneGuard.length + files[0].length);
    } else {
      command = command.slice(3);
    }
    const guarded = executableGuard.exec(command);
    if (!guarded?.[1] || !guarded[2]) return;
    guards.push(guarded[1]);
    command = guarded[2];
  }
  const match = invoke.exec(command);
  if (!match?.[1]) return;
  const path = unquote(match[1]);
  if (isAbsolute(path) && path.endsWith('/dsh-hook.sh') && guards.every(word => unquote(word) === path)) return path;
}

const readStopScripts = cachedFile(source => {
  const paths: string[] = [];
  try {
    const root = JSON.parse(source);
    const groups = (root?.hooks ?? root)?.Stop;
    if (!Array.isArray(groups)) return paths;
    for (const group of groups) {
      if (!Array.isArray(group?.hooks)) continue;
      for (const hook of group.hooks) {
        if ((hook?.type ?? 'command') !== 'command' || typeof hook?.command !== 'string') continue;
        const path = stopScript(hook.command.trim());
        if (path) paths.push(path);
      }
    }
  } catch {
    return [];
  }
  return paths;
}, true);

function configChanged(path: string, config: Awaited<ReturnType<typeof readStopScripts>>, bootMs: number,
  baselines: Map<string, BootConfig>) {
  const key = `${bootMs}:${path}`;
  let initial = baselines.get(key);
  if (!initial) {
    initial = config ? { ...config, existed: true, valid: config.value.length > 0 } : { existed: false, valid: false };
    baselines.set(key, initial);
  }
  if (!config || !initial.existed) return initial.existed !== !!config;
  return config.mtimeMs > bootMs || config.ctimeMs > bootMs || !sameStamp(initial, config)
    || initial.sha256 !== config.sha256 || (!initial.valid && config.value.length > 0);
}

async function stopStatus(paths: string[]) {
  if (!paths.length) return 'unrecognized';
  let inaccessible = false;
  for (const path of paths) {
    try {
      await access(path, constants.R_OK | constants.X_OK);
      if ((await stat(path)).isFile()) return 'ready';
    } catch (error) {
      if (error instanceof Error && 'code' in error && error.code === 'ENOENT') continue;
    }
    inaccessible = true;
  }
  return inaccessible ? 'inaccessible' : 'missing';
}

export async function probeOrcaHooks({ env, home, profile, entry, bootMs = performance.timeOrigin, baselines = processBaselines }: ProbeOptions) {
  const orca = env.TERM_PROGRAM?.toLowerCase() === 'orca';
  const pane = Boolean(env.ORCA_PANE_KEY?.trim());
  if (!orca && !pane) return;
  const versionOf = (name: string) => packageVersion(profile?.dir && join(profile.dir, 'node_modules', name, 'package.json'));
  const [version, hooks, protocolVersion, configPath, endpointFile] = await Promise.all([
    packageVersion(profile?.installAnchor), versionOf(plugin), versionOf(protocol),
    configPathAt(profile?.home ?? (env.DSH_HOME || join(home, '.dsh')), home),
    readableEndpoint(env.ORCA_AGENT_HOOK_ENDPOINT),
  ]);
  const endpoint = endpointFile || Boolean(env.ORCA_AGENT_HOOK_PORT?.trim() && env.ORCA_AGENT_HOOK_TOKEN?.trim());
  const config = configPath ? await readStopScripts(configPath) : undefined;
  const changed = configPath !== undefined && configChanged(configPath, config, bootMs, baselines);
  const script = await stopStatus(config?.value ?? []);
  const stop = script === 'ready';
  const loaded = entry !== undefined && active(entry);
  const bound = loaded && configPath !== undefined && entry.options?.config?.configPath === configPath;
  const matched = version !== undefined && hooks === version && protocolVersion === version;
  const install = version && profile?.name && /^\w[\w.-]*$/.test(profile.name)
    ? `dsh plugin --profile ${profile.name} add ${plugin}@${version} ${protocol}@${version} --save-exact` : undefined;
  return {
    version, hooks, protocolVersion, matched, install, configured: !!configPath, readable: config !== undefined,
    stop, script, changed, orca, pane, endpoint, loaded, bound,
    orcaHooksActive: orca && pane && endpoint && stop && !changed && matched && bound,
  };
}

export async function readOrcaHooks(ctx: Context, env = process.env, home = homedir(), bootMs?: number) {
  if (env.TERM_PROGRAM?.toLowerCase() !== 'orca' && !env.ORCA_PANE_KEY?.trim()) return;
  const loader = ctx.get('loader') as Loader | undefined;
  return probeOrcaHooks({
    env, home, profile: ctx.get('profileContext') as Profile | undefined,
    bootMs, entry: loader && Array.from(entries(loader)).find(active),
  });
}
