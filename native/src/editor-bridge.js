// QuickCSS window
(native => {
    const pending = new Map;
    let seq = 0;
    const call = (channel, ...args) => new Promise(done => { pending.set(++seq, done); native("call", channel, seq, JSON.stringify(args)); });
    Object.defineProperty(window, "css", { value: Object.freeze({ get: () => call("css.get"), set: text => call("css.set", text) }) });
    return (_kind, id, _ok, json) => { pending.get(id)?.(json && JSON.parse(json)); pending.delete(id); };
})
