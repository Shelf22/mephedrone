/*
 * Vencord, a Discord client mod
 * Copyright (c) 2026 Vendicated and contributors
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

// Runs inside each store plugin's Web Worker before the plugin's own code.
// A worker has no DOM, no Discord page, no localStorage and therefore no access to your token.
// Here we also take away every way to reach the network on its own; the only way out is the
// `meph` API, and the client checks each call against the permissions you approved.

export const PRELUDE = String.raw`"use strict";
(() => {
    const post = self.postMessage.bind(self);
    for (const k of ["fetch", "XMLHttpRequest", "WebSocket", "EventSource", "importScripts", "Worker", "SharedWorker",
        "WebTransport", "WebSocketStream", "indexedDB", "caches", "cookieStore", "BroadcastChannel", "RTCPeerConnection", "Request", "Response",
        "Function", "eval", "postMessage", "navigator", "webkitRequestFileSystem", "webkitRequestFileSystemSync",
        "webkitResolveLocalFileSystemURL", "webkitResolveLocalFileSystemSyncURL"]) {
        // the originals sit on the prototypes, so take them off the whole chain, not only off self
        for (let o = self; o && o !== Object.prototype; o = Object.getPrototypeOf(o)) {
            if (o !== self && !Object.prototype.hasOwnProperty.call(o, k)) continue;
            try { delete o[k]; } catch {}
            try { Object.defineProperty(o, k, { value: undefined, writable: false, configurable: false }); } catch {}
        }
    }
    // code made from text (new Function, also through .constructor) could hide an import() from the check before start
    for (const f of [function () {}, async function () {}, function* () {}, async function* () {}]) {
        try { Object.defineProperty(Object.getPrototypeOf(f), "constructor", { value: undefined, writable: false, configurable: false }); } catch {}
    }
    for (const k of ["setTimeout", "setInterval"]) {
        const real = self[k].bind(self);
        const safe = (fn, ...a) => { if (typeof fn !== "function") throw new TypeError(k + " needs a function"); return real(fn, ...a); };
        for (let o = self; o && o !== Object.prototype; o = Object.getPrototypeOf(o)) {
            if (o !== self && !Object.prototype.hasOwnProperty.call(o, k)) continue;
            try { Object.defineProperty(o, k, { value: safe, writable: false, configurable: false }); } catch {}
        }
    }

    let seq = 0;
    const pending = new Map();
    const handlers = {};
    const call = (op, args) => new Promise((resolve, reject) => {
        const id = ++seq;
        pending.set(id, { resolve, reject });
        post({ t: "call", id, op, args });
    });

    self.onmessage = async e => {
        const m = e.data;
        if (m.t === "ret") {
            const p = pending.get(m.id);
            if (!p) return;
            pending.delete(m.id);
            m.error ? p.reject(new Error(m.error)) : p.resolve(m.value);
        } else if (m.t === "event") {
            let value;
            for (const h of handlers[m.name] ?? []) {
                try { value = await h(m.payload); } catch (err) { post({ t: "log", level: "error", text: String(err && err.stack || err) }); }
            }
            if (m.id) post({ t: "evret", id: m.id, value });
        }
    };
    self.onerror = e => post({ t: "log", level: "error", text: String(e.message || e) });
    self.onunhandledrejection = e => post({ t: "log", level: "error", text: String(e.reason && e.reason.stack || e.reason) });

    const meph = Object.freeze({
        on: (name, fn) => { (handlers[name] ??= []).push(fn); },
        commands: Object.freeze({
            register: (def, fn) => { handlers["command:" + def.name] = [fn]; return call("commands.register", def); },
        }),
        messages: Object.freeze({
            send: (channelId, content) => call("messages.send", { channelId, content }),
        }),
        ui: Object.freeze({
            toast: (text, variant) => call("ui.toast", { text, variant }),
            css: css => call("ui.css", { css }),
        }),
        net: Object.freeze({
            json: (url, init) => call("net.fetch", { url, init, as: "json" }),
            text: (url, init) => call("net.fetch", { url, init, as: "text" }),
        }),
        storage: Object.freeze({
            get: key => call("storage.get", { key }),
            set: (key, value) => call("storage.set", { key, value }),
        }),
        settings: Object.freeze({ get: () => call("settings.get") }),
        log: (...a) => post({ t: "log", level: "info", text: a.map(String).join(" ") }),
    });
    Object.defineProperty(self, "meph", { value: meph, writable: false, configurable: false });
})();
`;
