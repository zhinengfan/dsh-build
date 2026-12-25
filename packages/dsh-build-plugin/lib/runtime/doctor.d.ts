import { type ProbeOptions } from './orca-hooks.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { Context } from '@deepseek-ai/cordis';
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
export declare function readDoctorReport({ ctx, agent, provider, model, locale, orca, }: DoctorInput): Promise<DoctorReport>;
export {};
