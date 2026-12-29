// valibot's `variant`: the key a loop reaches is stored in an outer variable that held
// another before, and compared with it. The two are not one variable.
function variant(self, options) {
  return function run(value, depth) {
    let priority = 0;
    let discriminator = self.key;
    let expected = [];
    const visit = (list, seen) => {
      for (const option of list) {
        if (option.nested) {
          visit(option.nested, new Set(seen).add(option.key));
        } else {
          let valid = true;
          let current = 0;
          for (const key of seen) {
            if (option.missing.includes(key)) {
              valid = false;
              if (discriminator !== key && (priority < current ||
                  (priority === current && key in value && !(discriminator in value)))) {
                priority = current;
                discriminator = key;
                expected = [];
              }
              if (discriminator === key) expected.push(option.name);
              break;
            }
            current++;
          }
          if (valid) expected.push("ok:" + option.name + depth);
        }
      }
    };
    visit(options, new Set([self.key]));
    return [discriminator, priority, expected.join("|")].join(" ");
  };
}
const options = [
  { name: "a", missing: ["type"] },
  { key: "kind", nested: [
    { name: "b", missing: ["kind"] }, { name: "c", missing: ["kind"] }, { name: "d", missing: [] },
    { key: "size", nested: [{ name: "e", missing: ["size"] }, { name: "f", missing: ["kind"] }] },
  ] },
  { name: "g", missing: ["type"] },
];
const run = variant({ key: "type" }, options);
print(run({ type: 1, kind: 2 }, 0));
print(run({ kind: 2 }, 1));
print(variant({ key: "type" }, options.slice(0, 1))({}, 2));
globalThis.keep = variant;
