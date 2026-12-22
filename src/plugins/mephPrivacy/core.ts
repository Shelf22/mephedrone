/*
 * Vencord, a Discord client mod
 * Copyright (c) 2026 Vendicated and contributors
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

// The Rust side of link checks and photo cleaning: native/core, built by tools/build-core-wasm.sh.

import wasm from "file://core.wasm?base64";

interface Core { memory: WebAssembly.Memory; room(size: number): number; run(op: number): number; out(): number; }
let core: Core | null = null;

function run(op: number, data: Uint8Array) {
    core ??= new WebAssembly.Instance(new WebAssembly.Module(Uint8Array.from(atob(wasm), c => c.charCodeAt(0)))).exports as unknown as Core;
    try {
        const at = core.room(data.length) >>> 0;
        new Uint8Array(core.memory.buffer, at, data.length).set(data);
        const size = core.run(op);
        return size < 0 ? null : new Uint8Array(core.memory.buffer, core.out() >>> 0, size).slice();
    } catch (e) {
        core = null; // start fresh next time
        throw e;
    }
}
const ask = (op: number, text: string) => {
    const answer = run(op, new TextEncoder().encode(text));
    return answer && new TextDecoder().decode(answer);
};

export interface LinkVerdict { kind: "iplogger" | "phishing" | "qrlogin"; host: string; why: string; }
const verdicts = (lines: string | null) => {
    const l = lines ? lines.split("\n") : [];
    return Array.from({ length: l.length / 3 }, (_, i) => ({ kind: l[i * 3], host: l[i * 3 + 1], why: l[i * 3 + 2] } as LinkVerdict));
};

/** IP loggers, Discord and Steam lookalikes, login QR links; null: nothing known against it */
export const checkUrl = (url: string): LinkVerdict | null => verdicts(ask(0, url))[0] ?? null;
/** The same link without tracking parameters */
export const cleanUrl = (url: string) => ask(1, url)!;
/** Every bad site a text links to, once each */
export const findFlagged = (text: string) => /https?:\/\//i.test(text) ? verdicts(ask(2, text)) : [];

/** Takes location, camera and other hidden info out of a JPEG, PNG or WebP; null: not one of those, or damaged */
export function cleanPhoto(photo: Uint8Array) {
    const answer = run(3, photo);
    core = null; // gives the memory for the photo back
    return answer && { removed: new DataView(answer.buffer).getUint32(0, true), bytes: answer.subarray(4) };
}
