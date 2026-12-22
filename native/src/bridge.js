// Runs in Discord's page before any of its own scripts. `native` is the only way into the Rust side.
(native => {
    "use strict";
    const pending = new Map, listeners = new Map;
    let seq = 0;
    const { parse, stringify } = JSON;
    const call = (channel, ...args) => new Promise((resolve, reject) => {
        while (args.length && args.at(-1) === undefined) args.pop(); // "not given" is not the same as null
        pending.set(++seq, [resolve, reject]);
        native("call", channel, seq, stringify(args));
    });
    const on = (channel, f) => listeners.get(channel)?.add(f) ?? listeners.set(channel, new Set([f]));
    const receive = (kind, id, ok, json) => {
        const value = json ? parse(json) : undefined;
        if (kind) return void listeners.get(kind)?.forEach(f => { try { f(value); } catch (e) { console.error(e); } });
        const p = pending.get(id);
        pending.delete(id);
        p?.[ok ? 0 : 1](ok ? value : new Error(value));
    };
    // the only moment where the page waits: everything it wants to know without asking twice
    const load = what => {
        const r = new XMLHttpRequest;
        r.open("GET", `${location.origin}/__mephedrone/${what}`, false);
        r.send();
        if (r.status !== 200) throw new Error(`[MEPHEDRONE] ${what}: ${r.status}`);
        return r.responseText;
    };
    const boot = parse(load("boot.json"));
    const copy = v => parse(stringify(v));
    let { autostart } = boot;
    const nothing = async () => {};
    const no = why => async () => ({ ok: false, error: { message: why } });

    const helpers = new Proxy({}, {
        get: (_, plugin) => typeof plugin !== "string" || plugin === "then" ? undefined : new Proxy({}, {
            get: (_, method) => typeof method !== "string" || method === "then" ? undefined
                : async () => { throw new Error(`${plugin} needs a helper (${method}) that the Rust app doesn't have yet`); }
        })
    });

    const VencordNative = {
        themes: {
            uploadTheme: async () => { throw new Error("uploadTheme is WEB only"); },
            deleteTheme: async () => { throw new Error("deleteTheme is WEB only"); },
            getThemesList: () => call("themes.list"),
            getThemeData: name => call("themes.data", name),
            getSystemValues: async () => ({ "os-accent-color": "" }),
            openFolder: () => call("open.themes"),
        },
        updater: {
            getRepo: async () => ({ ok: true, value: boot.repo }),
            getUpdates: async () => ({ ok: true, value: [] }),
            fetchUpdate: no("Updates come from the releases page"),
            applyUpdate: no("Updates come from the releases page"),
        },
        settings: {
            get: () => copy(boot.client),
            set: settings => call("client.set", boot.client = copy(settings)),
            getSettingsDir: async () => boot.settingsDir,
            openFolder: () => call("open.settings"),
        },
        quickCss: {
            get: () => call("css.get"),
            set: css => call("css.set", css),
            addChangeListener: f => void on("css", f),
            addThemeChangeListener: f => void on("themes", () => f()),
            openFile: () => call("open.css"),
            openEditor: () => call("css.editor"),
            getEditorTheme: () => "vs-dark",
        },
        native: {
            getVersions: () => ({ chrome: boot.chrome }),
            supportsWindowsMaterial: () => false,
            openExternal: url => call("open.link", url),
            getRendererCss: async () => load("client.css"),
            onRendererCssUpdate() {},
        },
        csp: {
            isDomainAllowed: (url, directives) => call("csp.allowed", url, directives),
            removeOverride: url => call("csp.remove", url),
            requestAddOverride: (url, directives, caller) => call("csp.request", [url].flat(), directives, caller),
        },
        pluginHelpers: helpers,
        // chat keys and the lock PIN: can be used from here, not read
        vault: {
            chats: () => call("vault.chats"),
            setPassphrase: (chat, passphrase) => call("vault.passphrase", chat, passphrase),
            setOn: (chat, on) => call("vault.on", chat, on),
            forget: chat => call("vault.forget", chat),
            importChats: old => call("vault.import", old),
            seal: (chat, text) => call("vault.seal", chat, text),
            open: (chat, body) => call("vault.open", chat, body),
            setPin: pin => call("pin.set", pin),
            importPin: hash => call("pin.import", hash),
            checkPin: pin => call("pin.check", pin),
        },
    };

    const VesktopNative = {
        app: {
            relaunch: () => call("app.relaunch"),
            getVersion: () => boot.version,
            getGitHash: () => boot.hash,
            isDevBuild: () => false,
            setBadgeCount: n => call("app.badge", n),
            supportsWindowsTransparency: () => false,
            getEnableHardwareAcceleration: () => boot.gpu,
            isOutdated: async () => false,
            openUpdater: nothing,
            getPlatformSpoofInfo: () => ({ spoofed: false, originalPlatform: "linux", spoofedPlatform: null }),
            getRendererCss: async () => load("app.css"),
            onRendererCssUpdate() {},
        },
        autostart: {
            isEnabled: () => autostart,
            enable: () => call("autostart", true).then(() => { autostart = true; }),
            disable: () => call("autostart", false).then(() => { autostart = false; }),
        },
        fileManager: {
            isUsingCustomVencordDir: () => false,
            showCustomVencordDir: nothing,
            selectEquicordDir: async () => "cancelled",
            chooseUserAsset: (asset, value) => call("asset.choose", asset, value),
        },
        settings: {
            get: () => copy(boot.app),
            set: settings => call("app.set", boot.app = copy(settings)),
        },
        spellcheck: {
            getAvailableLanguages: () => [...boot.languages],
            onSpellcheckResult: f => void on("spell", f.meph ??= ([word, ideas]) => f(word, ideas)),
            offSpellcheckResult: f => void listeners.get("spell")?.delete(f.meph),
            replaceMisspelling: word => call("spell.replace", word),
            addToDictionary: word => call("spell.add", word),
        },
        win: {
            focus: () => call("win.focus"),
            close: key => call("win.close", key),
            minimize: key => call("win.minimize", key),
            maximize: key => call("win.maximize", key),
            flashFrame: flag => call("win.flash", flag),
            setDevtoolsCallbacks() {},
        },
        capturer: { getLargeThumbnail: id => call("share.large", id) },
        virtmic: {
            list: () => call("mic.list"),
            start: include => call("mic.start", include),
            startSystem: exclude => call("mic.system", exclude),
            unmute: () => call("mic.unmute"),
            stop: () => call("mic.stop"),
        },
        clipboard: {
            copyImage: data => navigator.clipboard.write([new ClipboardItem({ "image/png": new Blob([data], { type: "image/png" }) })]),
        },
        tray: {
            setVoiceState: state => call("tray.look", state),
            setVoiceCallState: inCall => call("tray.call", inCall),
        },
        voice: {
            onToggleSelfMute: f => void on("voice.mute", f),
            onToggleSelfDeaf: f => void on("voice.deaf", f),
            onToggleVAD: f => void on("voice.vad", f),
        },
        debug: { launchGpu: () => call("debug", "gpu"), launchWebrtcInternals: () => call("debug", "webrtc-internals") },
        rpc: {
            ready: () => call("rpc.ready"),
            send: (id, json) => call("rpc.send", id, json),
            close: (id, code, message) => call("rpc.close", id, code, message),
        },
        commands: {
            onCommand: f => void on("command", f),
            respond: ({ nonce, ok, data }) => void call("command.reply", nonce, ok, data ?? null),
        },
    };

    // the engine has no picker of its own: ask ours, then open exactly the window or screen that was chosen
    const media = navigator.mediaDevices;
    if (media) {
        const getUserMedia = media.getUserMedia.bind(media);
        media.getDisplayMedia = async () => {
            const id = await call("share.pick");
            if (!id) throw new DOMException("Permission denied", "NotAllowedError");
            return getUserMedia({
                audio: false,
                video: { mandatory: { chromeMediaSource: "desktop", chromeMediaSourceId: id, maxWidth: 7680, maxHeight: 4320, maxFrameRate: 144 } }
            });
        };
    }

    const freeze = o => (Object.values(o).forEach(v => v && typeof v === "object" && v !== helpers && freeze(v)), Object.freeze(o));
    for (const [name, value] of Object.entries({ VencordNative, VesktopNative }))
        Object.defineProperty(window, name, { value: freeze(value), enumerable: true });

    if (!boot.vanilla) {
        native("run", load("client.js"), "vencord://renderer.js");
        native("run", load("app.js"), "equibop://app/renderer.js");
    }
    return receive;
})
