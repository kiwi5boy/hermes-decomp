// A host's global read as a property is undefined where there is none; read bare, it throws.
(function () {
  globalThis.read = function (which) {
    if (which === 0) return globalThis.__DEV__ !== false;
    if (which === 1) return typeof globalThis.window;
    if (which === 2) return typeof document;
    if (which === 3) return globalThis.XMLHttpRequest == null ? "none" : "some";
    if (which === 4) return globalThis.Object.keys({ a: 1 }).join();
    return ErrorUtils;
  };
})();
globalThis.ErrorHandler = globalThis.ErrorUtils || "fallback";
for (let i = 0; i < 6; i++) {
  try {
    print(i, globalThis.read(i));
  } catch (e) {
    print(i, e.name);
  }
}
print(ErrorHandler);
