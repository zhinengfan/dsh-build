import { accountClientMetadata } from '../login-account.js';

type AccountPresence = 'signed-out' | 'credential-stored';
type Wallet = { currency: 'CNY' | 'USD'; balance: string };
type BalanceResult =
  | { status: 'ready'; value: readonly Wallet[]; bonusWallets: readonly Wallet[] }
  | { status: 'failed' };

export interface BalanceAccount {
  watch(signal: AbortSignal): AsyncIterable<{
    type: 'snapshot' | 'credentials-changed';
    state: { status: AccountPresence };
  }>;
  getBalance(client: ReturnType<typeof accountClientMetadata>): Promise<BalanceResult | null>;
}

export type BalanceDisplay = {
  deepseekBalanceState: 'signed-out' | 'checking' | 'unknown' | 'failed' | 'stale' | 'available';
  deepseekBalance?: string;
  deepseekBalanceDetail: string[];
};

export class AccountBalance {
  private readonly lifetime = new AbortController();
  private presence: AccountPresence | undefined;
  private result: Extract<BalanceResult, { status: 'ready' }> | undefined;
  private read: Promise<void> | undefined;
  private generation = 0;
  private interested = false;
  private lastRequestAt = 0;
  private failed = false;

  constructor(
    private readonly account: BalanceAccount,
    private readonly changed: () => void,
  ) {
    void this.observe().catch(() => {
      if (this.lifetime.signal.aborted) return;
      ++this.generation;
      this.read = undefined;
      this.result = undefined;
      this.failed = true;
      this.changed();
    });
  }

  refresh(force = false): void {
    this.interested = true;
    if (this.lifetime.signal.aborted || this.presence !== 'credential-stored' || this.read !== undefined) return;
    const now = Date.now();
    if (!force && now - this.lastRequestAt < 30_000) return;
    this.lastRequestAt = now;
    const generation = this.generation;
    this.read = Promise.resolve().then(() => this.load(generation));
    this.changed();
  }

  display(locale: 'zh' | 'en'): BalanceDisplay {
    const text = (zh: string, en: string) => locale === 'zh' ? zh : en;
    if (this.presence === 'signed-out') return {
      deepseekBalanceState: 'signed-out',
      deepseekBalanceDetail: [text('尚未登录 · /login', 'Sign in with /login')],
    };
    const saved = this.result;
    if (saved === undefined) {
      const state = this.failed ? 'failed' : this.read !== undefined ? 'checking' : 'unknown';
      return {
        deepseekBalanceState: state,
        deepseekBalanceDetail: [
          state === 'failed' ? text('查询失败 · r 重试', 'Could not check · r to retry')
            : state === 'checking' ? text('查询中…', 'Checking…')
            : text('等待账号状态', 'Waiting for account status'),
        ],
      };
    }
    const format = (wallet: Wallet) => `${wallet.currency} ${wallet.balance}`;
    const balance = saved.value.map(format);
    const bonus = saved.bonusWallets.map(format);
    const detail: string[] = [];
    if (this.failed) detail.push(text('更新失败，以下为上次查询结果', 'Refresh failed. Showing the previous result.'));
    if (balance.length > 0) detail.push(`${text('普通钱包', 'Wallet')}: ${balance.join(' · ')}`);
    if (bonus.length > 0) detail.push(`${text('赠金钱包', 'Bonus wallet')}: ${bonus.join(' · ')}`);
    if (detail.length === 0) detail.push(text('账号未返回钱包数据', 'No wallet data was returned'));
    const heading = text('余额', 'Balance');
    const amounts = balance.length > 0 ? balance.join(' · ') : bonus.join(' · ');
    return {
      deepseekBalanceState: this.failed
        ? (amounts.length > 0 ? 'stale' : 'failed')
        : (amounts.length > 0 ? 'available' : 'unknown'),
      ...(amounts.length === 0 ? {} : {
        deepseekBalance: `${heading} ${amounts}${this.failed ? text('（上次）', ' (last)') : ''}`,
      }),
      deepseekBalanceDetail: detail,
    };
  }

  dispose(): void {
    this.lifetime.abort();
    ++this.generation;
    this.result = undefined;
    this.read = undefined;
  }

  private async observe(): Promise<void> {
    for await (const update of this.account.watch(this.lifetime.signal)) {
      if (this.lifetime.signal.aborted) return;
      const next = update.state.status;
      if (update.type !== 'credentials-changed' && this.presence === next) continue;
      ++this.generation;
      this.presence = next;
      this.result = undefined;
      this.read = undefined;
      this.failed = false;
      this.lastRequestAt = 0;
      if (this.interested && next === 'credential-stored') this.refresh();
      this.changed();
    }
  }

  private async load(generation: number): Promise<void> {
    try {
      const result = await this.account.getBalance(accountClientMetadata());
      if (generation !== this.generation) return;
      if (result?.status === 'ready') this.result = result;
      if (result === null) this.result = undefined;
      this.failed = result?.status !== 'ready';
    } catch {
      if (generation === this.generation) this.failed = true;
    } finally {
      if (generation === this.generation) {
        this.read = undefined;
        this.changed();
      }
    }
  }
}
