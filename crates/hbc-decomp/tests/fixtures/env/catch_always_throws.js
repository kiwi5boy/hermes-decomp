// React's `commitHostMount` in a renderer without it: the call in the `try` always
// throws, so what follows it is the `catch`.
globalThis.lib = (function () {
  const log = [];
  let depth = 0;
  function shim() {
    throw Error("The current renderer does not support this. " + depth);
  }
  function capture(fiber, parent, error) {
    log.push(fiber.name + ">" + parent + ":" + error.message);
  }
  function hydrate(fiber) { log.push("hydrate " + fiber.name); }
  function attach(fiber) { log.push("ref " + fiber.name); }
  function commit(fiber, flags, parent) {
    switch (fiber.tag) {
      case 1:
        if (!(flags & 1024)) return;
        hydrate.bind(null, fiber);
        shim();
      case 26:
      case 5:
        log.push("host " + fiber.name);
        if (parent === null) {
          if (flags & 4) attach(fiber);
          else if (flags & 64) {
            const type = fiber.type;
            const props = fiber.props;
            try {
              shim(type, props, fiber);
            } catch (error) {
              capture(fiber, fiber.parent, error);
            }
          }
        }
        if (flags & 512) attach(fiber);
        break;
      case 13:
        log.push("suspense " + fiber.name);
        if (flags & 64) {
          if (fiber.state !== null && fiber.state.dehydrated !== null) {
            hydrate(fiber);
            break;
          }
        }
        break;
      default:
        log.push("none");
    }
  }
  return { commit, shim, log };
})();
for (const flags of [4, 64, 580, 576, 512])
  lib.commit({ tag: 5, name: "a" + flags, parent: "p", type: 1 }, flags, null);
lib.commit({ tag: 26, name: "b", parent: "p" }, 64, null);
lib.commit({ tag: 1, name: "c", parent: "p" }, 64, null);
try { lib.commit({ tag: 1, name: "d", parent: "p" }, 1088, null); } catch (e) { print(e.message); }
lib.commit({ tag: 13, name: "e", state: { dehydrated: 1 } }, 64, null);
lib.commit({ tag: 3 }, 4);
print(lib.log.join(" | "));
