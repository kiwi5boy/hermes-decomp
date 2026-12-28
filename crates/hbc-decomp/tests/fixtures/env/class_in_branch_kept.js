// A class made in a branch and kept in a captured variable of the function around it: the
// variable is named after the class (web-streams-polyfill's `DOMException`).
globalThis.lib = (function () {
  function usable(X) { if (typeof X !== "function") return false; try { new X(); return true; } catch (_) { return false; } }
  function polyfill() {
    const e = function e(message, name) { this.message = message || ""; this.name = name || "Error"; };
    e.prototype = Object.create(Error.prototype);
    Object.defineProperty(e.prototype, "constructor", { value: e, writable: true, configurable: true });
    return e;
  }
  function fail(f) { return () => f(() => new Ex('early').message); }
  const names = ['DOMException'];
  const Ex = (usable(globalThis[names[0]]) ? globalThis[names[0]] : undefined) || polyfill();
  return {
    abort(why) { return why !== undefined ? why : new Ex("Aborted", "AbortError"); },
    early: fail((g) => g()),
    late: () => () => new Ex("late").message,
  };
})();
const a = lib.abort(); print(a.name, a.message, a instanceof Error, lib.abort(3), lib.late()(), lib.early());
