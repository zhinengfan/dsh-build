import { diagnosticText } from './model-diagnostics.js';
import { cleanDisplayText } from './change-safety.js';
import { packageVersion, readOrcaHooks, type ProbeOptions } from './orca-hooks.js';
import { MODEL_HISTORY_TOOLS } from '../model-history.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { Context } from '@deepseek-ai/cordis';

interface BundleInfo {
  name: string;
  version?: string;
  installed: boolean;
  enabled: boolean;
  error?: { code: string };
}

interface McpServer {
  name: string;
  status: { state: string; reason?: string };
}

interface Check {
  label: string;
  value: string;
}

export type DiagnosticTone = 'ok' | 'warn' | 'error' | 'muted';
export type DiagnosticSection = 'attention' | 'orca' | 'host';

export interface DiagnosticItem {
  section: DiagnosticSection;
  tone: DiagnosticTone;
  label: string;
  summary: string;
  badge?: string;
  detail: string;
  copyCommand?: string;
  mcpServer?: string;
}

interface DoctorReport {
  items: DiagnosticItem[];
  attention: Check[];
  host: Check[];
}

interface DoctorInput {
  ctx: Context;
  agent: Agent;
  provider?: string;
  model?: string;
  locale: string;
  orca?: Pick<ProbeOptions, 'env' | 'home' | 'bootMs'>;
}

function record(value: unknown): Record<string, unknown> | undefined {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return undefined;
  return value as Record<string, unknown>;
}

function identifier(value: unknown): string | undefined {
  if (typeof value !== 'string' || !/^[\p{L}\p{N}_.@/+:-]{1,120}$/u.test(value)) return undefined;
  return value;
}

const historyBundle = '@deepseek-ai/dsh-experimental-session-search';

function historyTools(ctx: Context, agent: Agent, text: (zh: string, en: string) => string) {
  const tools = ctx.get('tools');
  if (!tools) return text('未挂载工具服务', 'Tool service unavailable');
  try {
    // A native root can filter registrations (notably chat). Only a PTC
    // root binds scoped registrations inside its sole run_code entry.
    const entries = tools.getAll(agent);
    const entry = entries.length === 1 ? entries[0] : undefined;
    const direct = entry?.name === 'run_code' ? tools.getRegistration(entry.name, agent) : undefined;
    const ptc = entry?.name === 'run_code' && (!direct || (entry !== direct && entry.origin !== direct));
    const visible: string[] = [];
    for (const name of MODEL_HISTORY_TOOLS) {
      const tool = ptc ? tools.getRegistration(name, agent) : entries.find(entry => entry.name === name);
      if (!tool) continue;
      const global = tools.getRegistration(name);
      const replaced = !global || (tool !== global && tool.origin !== global);
      visible.push(replaced ? name + text('（作用域内另行提供）', ' (scope-specific)') : name);
    }
    const mode = ptc ? text('PTC 程序内', 'Inside PTC') : text('直接调用', 'Direct');
    return [`${mode} ${visible.length}/${MODEL_HISTORY_TOOLS.length}`, ...visible].join(' · ');
  } catch {
    return text('无法确认当前工具注册', 'Could not verify scoped tools');
  }
}

function historyIndex(ctx: Context, text: (zh: string, en: string) => string) {
  const query = ctx.get('sessionQuery') ? text('已挂载', 'Present') : text('未挂载', 'Absent');
  const scope = [text('零查询，未检查覆盖率', 'No queries. Coverage untested.'), `sessionQuery ${query}`];
  try {
    const capabilities = ctx.get('sessionSearch')?.capabilities();
    if (!capabilities?.enabled) return [text('不可用', 'Unavailable'), ...scope].join(' · ');
    return [text('已启用', 'Enabled'), ...scope, text('服务上限 ', 'Service limit ') + capabilities.maxLimit,
      text('收录字段 ', 'Indexed fields ') + capabilities.indexedFields.join(', ')].join(' · ');
  } catch {
    return [text('能力未知', 'Unknown capabilities'), ...scope].join(' · ');
  }
}

export async function readDoctorReport({
  ctx, agent, provider, model, locale, orca,
}: DoctorInput): Promise<DoctorReport> {
  const zh = locale === 'zh';
  const text = (chinese: string, english: string) => zh ? chinese : english;
  const unknown = text('未知', 'Unknown');
  const attention: Check[] = [];
  const host: Check[] = [];
  const items: DiagnosticItem[] = [];
  type Display = Partial<Omit<DiagnosticItem, 'label' | 'section'>> & { section?: 'orca' | 'host' };
  const add = (label: string, value: string, display: Display = {}) => {
    label = diagnosticText(label);
    value = diagnosticText(value);
    host.push({ label, value });
    items.push({ label, section: 'host', tone: 'muted', ...display,
      detail: display.detail === undefined ? value : diagnosticText(display.detail),
      ...(display.badge && { badge: diagnosticText(display.badge) }),
      summary: diagnosticText(display.summary ?? value).replace(/\s+/g, ' ').trim() });
  };
  const problem = (label: string, value: string, summary: string,
    options: Pick<DiagnosticItem, 'copyCommand' | 'mcpServer'> & { tone?: 'warn' | 'error'; detail?: string } = {}) => {
    label = diagnosticText(label);
    value = diagnosticText(value);
    attention.push({ label, value });
    items.push({ label, section: 'attention', tone: 'warn', ...options,
      detail: options.detail === undefined ? value : diagnosticText(options.detail),
      summary: diagnosticText(summary).replace(/\s+/g, ' ').trim() });
  };
  const profile = ctx.get('profileContext') as { name?: string; installAnchor?: string } | undefined;
  const presets = ctx.get('agentPresets');
  const pluginManager = ctx.get('pluginManager') as { listBundles(): Promise<BundleInfo[]> } | undefined;
  const mcp = ctx.get('mcpManager') as { list(): McpServer[] } | undefined;
  const web = ctx.get('web') as { listProviders(): { search: Array<{ id: string }> } } | undefined;
  const terminalEnv = orca?.env ?? process.env;
  const hooks = terminalEnv.TERM_PROGRAM?.toLowerCase() === 'orca'
    ? await readOrcaHooks(ctx, terminalEnv, orca?.home, orca?.bootMs)
    : undefined;
  const bindings = await Promise.allSettled([
    hooks ? hooks.version : packageVersion(profile?.installAnchor),
    Promise.resolve().then(() => pluginManager?.listBundles()),
    Promise.resolve().then(() => mcp?.list()),
  ] as const);
  const [version, bundles, servers] = bindings;
  add('DSH', (version.status === 'fulfilled' ? version.value : undefined) ?? unknown);
  add(text('配置档', 'Profile'), profile?.name ?? unknown);
  if (hooks) {
    const packages = text('Orca 依赖包', 'Orca packages');
    const global = text('Orca 全局配置', 'Orca global config');
    const missing = text('缺失或无法读取', 'Missing or unreadable');
    const packageStatus = hooks.matched ? text('版本一致', 'Matched') : text('版本未核实或不符', 'Unverified or mismatched');
    const packageDetail = [
      `dsh-hooks-claude-code ${hooks.hooks ?? missing}`, `dsh-hook-protocol ${hooks.protocolVersion ?? missing}`,
      packageStatus,
    ].join(' · ');
    add(packages, packageDetail, { section: 'orca', summary: packageStatus, tone: hooks.matched ? 'ok' : 'warn',
      ...(hooks.matched && hooks.version ? { badge: hooks.version } : {}) });
    if (!hooks.matched) problem(packages, hooks.install ?? text('请核对配置档名称和宿主版本', 'Check profile name and host version'),
      packageStatus, hooks.install ? { copyCommand: hooks.install, detail: packageDetail } : {});
    const configStatus = !hooks.configured ? text('未找到有效的 orca-agent-hooks', 'No valid orca-agent-hooks entry')
      : !hooks.readable ? `configPath · ${missing}`
      : hooks.script === 'missing' ? text('找不到 dsh-hook.sh', 'Missing dsh-hook.sh')
      : hooks.script === 'inaccessible' ? text('dsh-hook.sh 不可读或不可执行', 'dsh-hook.sh not readable or executable')
      : hooks.stop ? text('已读取 Stop 命令', 'Stop command found') : text('未找到 Orca Stop 命令', 'No Orca Stop command');
    const configDetail = hooks.configured && hooks.readable && hooks.stop ? configStatus : text(
      `检查 $DSH_HOME/cordis.patch.yml（默认 ~/.dsh/cordis.patch.yml）。若在 Orca 设置中自定义了 DeepSeek Harness（CLI 模式），Command 填 dsh，Arguments 填 ${profile?.name || '<profile>'}，勿把 dsh ${profile?.name || '<profile>'} 全填在 Command。然后运行 orca agent hooks on。`,
      `Check $DSH_HOME/cordis.patch.yml (default ~/.dsh/cordis.patch.yml). If you customized DeepSeek Harness in Orca Settings (CLI mode), set Command to dsh and Arguments to ${profile?.name || '<profile>'}. Avoid putting dsh ${profile?.name || '<profile>'} in Command. Then run orca agent hooks on.`,
    );
    add(global, configStatus, { section: 'orca', tone: hooks.stop ? 'ok' : 'warn', detail: configDetail });
    if (!hooks.stop) problem(global, 'orca agent hooks on', configStatus, { copyCommand: 'orca agent hooks on', detail: configDetail });
    const observed = agent.session.snapshotEvents?.().some(event => ['hook/invoked', 'hook/result'].includes(event.type));
    const gaps = [
      !hooks.pane && 'ORCA_PANE_KEY',
      !hooks.endpoint && text('端点', 'endpoint'), !hooks.loaded && text('插件未加载', 'plugin not loaded'),
      hooks.loaded && !hooks.bound && text('配置路径不符', 'config path mismatch'),
      hooks.changed && text('配置在启动后修改，请重启 DSH', 'Config changed after startup, restart DSH'),
      !hooks.matched && packages, !hooks.stop && global,
    ].filter(Boolean);
    const runtime = [
      hooks.orcaHooksActive ? text('已挂载', 'Active') : text('未生效', 'Inactive') + ' · ' + gaps.join(text('、', ', ')),
      observed ? text('本会话有 hook 事件', 'Hook events in session') : text('本会话尚未观测到 hook 事件', 'No hook events observed'),
      text('工具审批仍由终端提醒', 'Tool approvals still use terminal alerts'),
    ].join(' · ');
    const runtimeLabel = text('Orca 运行与事件', 'Orca runtime and events');
    if (!hooks.orcaHooksActive && hooks.matched && hooks.stop) {
      problem(runtimeLabel, runtime, text('未生效', 'Inactive'));
    }
    add(runtimeLabel, runtime, {
      section: 'orca', tone: hooks.orcaHooksActive ? 'ok' : 'warn',
      summary: hooks.orcaHooksActive ? text('已挂载', 'Active') : text('未生效', 'Inactive'),
      detail: runtime + ' (OSC 9/BEL)',
    });
  }
  const preset = presets?.presetForSession?.(agent.session) ?? presets?.composedPreset?.(agent.ctx);
  add(text('Agent 预设', 'Agent preset'), preset ?? text('宿主默认', 'Host default'));
  add(text('模型', 'Model'), [provider, model].filter(Boolean).join(' / ') || unknown);

  const inventory = bundles.status === 'fulfilled' ? bundles.value : undefined;
  const selected = inventory?.find(bundle => bundle.name === historyBundle);
  const selection = !inventory ? unknown : selected?.enabled
    ? text('已显式选用', 'Explicitly selected') : text('未选用（默认关闭）', 'Not selected (off by default)');
  add(text('模型历史 · 组合', 'Model history · Bundle'),
    [selection, historyBundle, selected?.error?.code, 'dsh.profile.bundles'].filter(Boolean).join(' · '),
    { summary: selection, tone: selected?.enabled && selected.error ? 'warn' : 'muted' });
  const ownOnly = agent.session.header?.cwd === undefined;
  const presetSummary = [
    preset ?? unknown,
    preset === 'chat' ? text('内置不提供', 'Excluded by default')
      : preset === 'ptc' ? text('程序内调用', 'Program bindings') : undefined,
    ownOnly ? text('仅本会话', 'Current session only') : text('跨会话需 header.cwd 相同', 'Requires identical header.cwd'),
  ].filter(Boolean).join(' · ');
  add(text('模型历史 · 预设', 'Model history · Preset'), [
    preset ?? unknown,
    text('内置 chat 不提供，standard、minimal、cordis 可提供，PTC 需看程序内绑定。',
      'Built-in chat excludes these tools. Standard, minimal and cordis can offer them. Check bindings inside PTC.'),
    ownOnly
      ? text('缺少 header.cwd，仅可查本会话。', 'No header.cwd. Current session only.')
      : text('跨会话要求 header.cwd 字符串完全相同。', 'Cross-session access requires identical header.cwd strings.'),
  ].join(' · '), { summary: presetSummary });
  add(text('模型历史 · 注册工具', 'Model history · Tools'), historyTools(ctx, agent, text));
  add(text('模型历史 · 索引', 'Model history · Index'), historyIndex(ctx, text));

  if (web === undefined) {
    add(text('网页搜索', 'Web search'), text('当前配置未启用', 'Unavailable in this profile'));
  } else {
    let webSettings;
    try {
      webSettings = ctx.get('settings')?.describe({ redactSecrets: true }).find(row => String(row.ns) === 'web');
    } catch {
      webSettings = null;
    }
    const explicit = identifier(record(webSettings?.value)?.searchProvider);
    const env = identifier(process.env.DSH_WEB_SEARCH_PROVIDER);
    const searchProviders = web.listProviders().search.map((row) => row.id);
    const configured = webSettings === null ? undefined : explicit ?? env;
    const unavailable = configured !== undefined && !searchProviders.includes(configured);
    const setting = { tone: unavailable ? 'warn' : 'ok' } as const;
    const configuredLabel = configured !== undefined && !unavailable
      ? configured
      : text('未知提供方', 'Unknown provider');
    const preferred = provider === 'deepseek-official' || provider === 'deepseek-account'
      ? 'deepseek-official'
      : provider === undefined ? undefined : 'deepseek-search-api';
    if (webSettings === null) {
      add(text('网页搜索设置', 'Web search setting'), text('无法读取设置', 'Settings unavailable'), { tone: 'warn' });
    } else if (explicit !== undefined) {
      const user = identifier(record(webSettings?.user)?.searchProvider);
      const source = user === undefined ? text('配置档', 'Profile') : text('用户设置', 'User settings');
      add(text('网页搜索设置', 'Web search setting'), `${configuredLabel} · ${source}`, setting);
    } else if (env !== undefined) {
      add(text('网页搜索设置', 'Web search setting'), `${configuredLabel} · DSH_WEB_SEARCH_PROVIDER`, setting);
    } else {
      add(text('网页搜索设置', 'Web search setting'), preferred === undefined
        ? text('自动', 'Auto')
        : `${text('自动首选', 'Auto preference')} · ${preferred}`);
    }
    if (unavailable) {
      problem(text('网页搜索', 'Web search'), text('指定的提供方未启用。请检查配置档。', 'The selected provider is missing. Check the profile.'), text('指定提供方未启用', 'Provider unavailable'));
    }
    add(text('已注册搜索后端', 'Registered search providers'), searchProviders.join(', ') || text('无', 'None'));
    const observed = agent.session.snapshotEvents().some((event) => (event.type as string) === 'web/deepseek-search-llm-request');
    add(text('会话搜索证据', 'Search evidence in session'), observed
      ? text('曾发起 DeepSeek 官方模型搜索请求', 'DeepSeek model search was attempted')
      : text('尚无可确认的后端记录', 'No confirmed provider record'));
  }

  if (servers.status === 'rejected') {
    problem('MCP', text('状态读取失败。可检查宿主 MCP 配置。', 'Status read failed. Check the host MCP configuration.'),
      text('状态读取失败', 'Status read failed'), { mcpServer: '', tone: 'error' });
  } else if (servers.value === undefined) {
    add('MCP', text('当前配置未挂管理器', 'Manager unavailable in this profile'), { mcpServer: '' });
  } else if (servers.value.length === 0) {
    add('MCP', text('未配置服务器', 'No configured servers'), { mcpServer: '' });
  } else {
    for (const { name, status } of servers.value) {
      const issue = ['failed', 'reconnecting', 'waiting-authorization', 'waiting-credentials'].includes(status.state);
      add(`MCP · ${name}`, status.state, { mcpServer: cleanDisplayText(name), tone: issue ? 'warn' : status.state === 'connected' ? 'ok' : 'muted' });
      if (issue) {
        problem(`MCP · ${name}`, text('打开 MCP 连接查看原因并复测。', 'Open MCP connections to diagnose and test.'),
          status.state, { mcpServer: cleanDisplayText(name), tone: status.state === 'failed' ? 'error' : 'warn' });
      }
    }
  }

  if (bundles.status === 'rejected') {
    problem(text('插件', 'Plugins'), text('清单读取失败。请检查配置档。', 'Inventory read failed. Check the profile.'),
      text('清单读取失败', 'Inventory read failed'), { tone: 'error' });
  } else if (bundles.value !== undefined) {
    for (const { name, version: installedVersion, enabled, installed, error } of bundles.value) {
      if (!enabled && !installed) continue;
      const selection = enabled ? text('已选用', 'Selected') : text('已安装', 'Installed');
      add(name, [installedVersion, selection, error?.code].filter(Boolean).join(' · '), {
        tone: enabled ? error ? 'warn' : 'ok' : 'muted', summary: error?.code ?? selection,
        ...(installedVersion ? { badge: installedVersion } : {}),
      });
      if (enabled && error !== undefined) {
        problem(name, `${error.code} · ${text('请检查配置或版本。', 'Check the profile or version.')}`, error.code, { tone: 'error' });
      }
    }
  }
  const order = { attention: 0, orca: 1, host: 2 };
  items.sort((a, b) => order[a.section] - order[b.section]);
  return { attention, host, items };
}
