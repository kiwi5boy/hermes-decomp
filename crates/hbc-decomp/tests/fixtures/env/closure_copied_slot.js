// React Native's `useScrollEventEmitter`, `usePhotoUpgrade`: hermesc inlined a call of
// a callback whose variable is a copy of the module's own. The inlined body reads the
// module's variables through that closure's environment.
globalThis.lib = (function () {
  const log = [];
  const timers = [];
  const settings = { name: "scroll" };
  let emitter;
  emitter = { emit(n, v) { log.push(n + ":" + v); } };
  function onEnd() {
    emitter.emit(settings.name, false);
  }
  function start(callback, flag) {
    if (!flag.current) {
      emitter.emit(settings.name, true);
      flag.current = true;
    }
    timers.push(() => {
      callback();
      flag.current = false;
    });
  }
  function useEmitter() {
    const flag = { current: false };
    return () => {
      start(onEnd, flag);
    };
  }
  return { useEmitter, log, timers };
})();
const a = lib.useEmitter();
a(); a();
lib.timers.forEach((f) => f());
a();
print(lib.log.join(), lib.timers.length);
