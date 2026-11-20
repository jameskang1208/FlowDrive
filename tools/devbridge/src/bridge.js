// Tauri IPC shim for the dev bridge: invoke → POST /invoke/<cmd>,
// events → polling /events. Loaded before the UI bundle.
(function () {
  const listeners = {};
  let n = 1;
  let seq = 0;
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    transformCallback: (fn) => {
      const id = n++;
      window["_" + id] = fn;
      return id;
    },
    unregisterCallback: () => {},
    convertFileSrc: (p) => p,
    invoke: async (cmd, args) => {
      if (cmd === "plugin:event|listen") {
        (listeners[args.event] = listeners[args.event] || []).push(window["_" + args.handler]);
        return args.handler;
      }
      if (cmd === "plugin:event|unlisten") return null;
      const r = await fetch("/invoke/" + cmd, { method: "POST", body: JSON.stringify(args || {}) });
      const v = await r.json();
      if (!r.ok) throw v.error;
      return v;
    },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
  window.confirm = () => true;

  async function poll() {
    try {
      const r = await fetch("/events?since=" + seq);
      const v = await r.json();
      seq = v.seq;
      // Console events carry data: deliver each one, in order.
      for (const e of v.events) if (e.event.startsWith("ssh-")) for (const fn of listeners[e.event] || []) fn({ event: e.event, payload: e.payload });
      const fired = new Set();
      for (const e of v.events) if (!e.event.startsWith("ssh-")) fired.add(e.event);
      for (const ev of fired) for (const fn of listeners[ev] || []) fn({ event: ev, payload: null });
    } catch (_) {}
    setTimeout(poll, 150);
  }
  poll();
})();
