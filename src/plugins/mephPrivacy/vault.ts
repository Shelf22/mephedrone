/*
 * Vencord, a Discord client mod
 * Copyright (c) 2026 Vendicated and contributors
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

/** Only in the Rust app: chat keys and the PIN are kept outside of this page, which can use but not read them. */
export interface Vault {
    chats(): Promise<Record<string, { on: boolean; }>>;
    setPassphrase(chat: string, passphrase: string): Promise<void>;
    setOn(chat: string, on: boolean): Promise<void>;
    forget(chat: string): Promise<void>;
    importChats(old: unknown): Promise<void>;
    seal(chat: string, text: string): Promise<string>;
    open(chat: string, body: string): Promise<string | null>;
    setPin(pin: string): Promise<void>;
    importPin(hash: string): Promise<void>;
    checkPin(pin: string): Promise<{ ok: boolean; wait: number; early?: boolean; }>;
}
export const vault = (globalThis.VencordNative as any)?.vault as Vault | undefined;

/** What the "pin" setting holds when the real thing is in the vault. */
export const PIN_IN_VAULT = "vault";
