// Functions that a callback of their own makes again, each on variables of its own: a
// list's item callback, whose nested lists go through an inlined copy of the same `map`;
// and an upload's error handler, whose retry makes the next handler.
(function () {
  const out = [];
  const indent = (text, by) => text.split("\n").map((l) => l && " ".repeat(by) + l).join("\n");
  function serializeList(list, options) {
    return list.value.map((item, index) => {
      const marker = list.type === "ORDERED" ? `${index + 1}. ` : `${options.bullet} `;
      const nested = item.nested || [];
      return [marker + item.text, ...nested.map((n) => indent(serializeList(n, options), marker.length))].join("\n");
    }).join("\n");
  }
  const messages = [
    { type: "UNORDERED", value: [
      { text: "a", nested: [{ type: "ORDERED", value: [{ text: "a1" }, { text: "a2", nested: [{ type: "UNORDERED", value: [{ text: "deep" }] }] }] }] },
      { text: "b" }
    ] },
    { type: "ORDERED", value: [{ text: "c", nested: [{ type: "UNORDERED", value: [{ text: "c1" }] }] }, { text: "d" }] }
  ];
  print(messages.flatMap((m) => serializeList(m, { bullet: "-" })).join("\n"));

  let nextTimer = 0;
  const cleared = [];
  const queue = [];
  const later = (f) => { queue.push(f); return ++nextTimer; };
  const upload = (make, report, fail) => {
    const start = (attempt, earlier) => {
      const task = make(attempt);
      let stalled = false;
      let timer = null;
      const watch = () => { cleared.push(timer); timer = later(() => { stalled = true; }); };
      watch();
      task.on((n) => { report(attempt, n); if (n > 1) stalled = true; watch(); }, (error) => {
        cleared.push(timer);
        const details = { attempt, stalled, timer, earlier: earlier && earlier.attempt };
        if (error === "retry" && attempt < 3) {
          later(() => start(attempt + 1, details));
          return;
        }
        fail(error, details);
      });
    };
    start(1);
  };
  upload((attempt) => ({ on(next, error) {
    for (let i = 0; i < attempt; i++) next(i + 1);
    later(() => error("retry"));
  } }), (attempt, n) => print("progress", attempt, n), (error, d) => print("failed", error, JSON.stringify(d)));
  while (queue.length) queue.shift()();
  print("cleared", JSON.stringify(cleared));
})();
