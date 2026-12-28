// Sentry's `attachForegroundReplayGuard` and Discord's `setUpdateRules`: hermesc
// inlined a call of a closure held in a variable, and the closure's own scope is a
// different one for each place that made it. The copy can only be the call.
globalThis.lib = (function () {
  const log = [];
  const app = { on: true, subs: [] };
  function subscribe(f) {
    app.subs.push(f);
    return { remove() { app.subs = app.subs.filter((g) => g !== f); } };
  }
  function createGuard(delay, name) {
    let stopped = false;
    let first = null;
    let second = null;
    return {
      handle(event) {
        if (stopped) return;
        if (event === "stop") first = name + delay;
        else second = event;
      },
      dispose() {
        stopped = true;
        if (first !== null) { log.push("first " + first); first = null; }
        if (second !== null) { log.push("second " + second); second = null; }
      },
    };
  }
  function attach(delay, name) {
    if (!app.on) return () => {};
    const { handle, dispose } = createGuard(delay, name);
    const sub = subscribe(handle);
    return () => {
      dispose();
      sub?.remove();
    };
  }
  function setup(client, delay = 1000) {
    const stop = attach(delay, "setup");
    client.on("close", stop);
  }
  let render, plain;
  function setRules(make) {
    const parse = make("p");
    const react = make("r");
    render = (text, context) => {
      const inline = !text.includes("\n");
      return react(parse(text + (inline ? "" : "!"), { inline, context }).text, { inline, context });
    };
    const simple = make("s");
    plain = (text, context) => simple(text + "\n", { inline: false, context });
  }
  class Message {
    constructor(text) { this.text = text; }
    format(context) { return render(this.text, context); }
    plainFormat(context) { return plain(this.text, context); }
  }
  function getMessage(text) {
    if (render == null) setRules((k) => (t, o) => ({ text: k + ":" + t, inline: o.inline, c: o.context }));
    return new Message(text);
  }
  return { attach, setup, setRules, getMessage, Message, app, log };
})();
const send = (e) => lib.app.subs.forEach((f) => f(e));
const stop = lib.attach(5, "a");
let close;
lib.setup({ on(n, f) { close = f; } });
send("stop"); send("x");
stop(); send("y"); close(); send("z");
print(lib.log.join(), lib.app.subs.length);
print(JSON.stringify(lib.getMessage("hi\nyou").format(1)), JSON.stringify(lib.getMessage("a").plainFormat(2)));
lib.setRules((k) => (t) => ({ text: k + "/" + t }));
print(JSON.stringify(lib.getMessage("hi").format(1)), JSON.stringify(lib.getMessage("a").plainFormat(2)));
