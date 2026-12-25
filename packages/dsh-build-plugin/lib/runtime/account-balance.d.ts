import { accountClientMetadata } from '../login-account.js';
type AccountPresence = 'signed-out' | 'credential-stored';
type Wallet = {
    currency: 'CNY' | 'USD';
    balance: string;
};
type BalanceResult = {
    status: 'ready';
    value: readonly Wallet[];
    bonusWallets: readonly Wallet[];
} | {
    status: 'failed';
};
export interface BalanceAccount {
    watch(signal: AbortSignal): AsyncIterable<{
        type: 'snapshot' | 'credentials-changed';
        state: {
            status: AccountPresence;
        };
    }>;
    getBalance(client: ReturnType<typeof accountClientMetadata>): Promise<BalanceResult | null>;
}
export type BalanceDisplay = {
    deepseekBalanceState: 'signed-out' | 'checking' | 'unknown' | 'failed' | 'stale' | 'available';
    deepseekBalance?: string;
    deepseekBalanceDetail: string[];
};
export declare class AccountBalance {
    private readonly account;
    private readonly changed;
    private readonly lifetime;
    private presence;
    private result;
    private read;
    private generation;
    private interested;
    private lastRequestAt;
    private failed;
    constructor(account: BalanceAccount, changed: () => void);
    refresh(force?: boolean): void;
    display(locale: 'zh' | 'en'): BalanceDisplay;
    dispose(): void;
    private observe;
    private load;
}
export {};
