// versions: 98 99
// Discord's ImageLoaderUtils `loadImage` (PARENT_CYCLES_PLAN.md §8): hermesc inlines `load`
// into `loadImage` and into the retry closure the error generator queues, so the generator and
// the retry create each other and `loadImage` creates the generator from outside once. The
// retry, printed at its site, must read the cache entry it captured and name its own image
// apart from it; its copy of `onload` must read its own `size`.
(function () {
  var log = [];
  var queue = [];
  var cache = new Map();
  var failsLeft = 2;
  function Backoff() { this.fails = 0; }
  Backoff.prototype.fail = function (fn) { this.fails++; queue.push(fn); };
  Backoff.prototype.succeed = function () { log.push("ok" + this.fails); };
  function Img() { this.width = 3; this.height = 4; }
  Img.prototype.go = function () { if (failsLeft-- > 0) this.onerror(); else this.onload(); };
  var made = [];
  function online() { return 1; }
  function handle(a, e, i) { log.push("h" + a + e.url + i.width); }
  function wrap(g) { return function () { var it = g(); it.next(); it.next(); }; }
  function load(entry) {
    var image = new Img();
    if (entry.backoff == null) entry.backoff = new Backoff();
    var backoff = entry.backoff;
    image.onerror = wrap(function* () {
      yield online();
      if (backoff.fails < 5) backoff.fail(function () { load(entry); });
      else handle(true, entry, image);
    });
    image.onload = function () {
      var b = entry.backoff;
      if (b != null) b.succeed();
      var url = entry.url, callbacks = entry.callbacks;
      var size = { url: url, loaded: true, width: image.width, height: image.height };
      cache.set(url, size);
      if (callbacks != null) callbacks.forEach(function (fn) { fn(false, size); });
    };
    made.push(image);
  }
  function loadImage(url, cb) {
    var value = cache.get(url);
    if (value == null || !value.loaded) {
      if (value == null) {
        value = { url: url, loaded: false };
        cache.set(url, value);
        load(value);
      }
      if (cb != null) {
        if (value.callbacks == null) value.callbacks = new Set();
        value.callbacks.add(cb);
      }
    }
    return value;
  }
  loadImage("a", function (err, s) { log.push("cb" + err + s.width + s.height + s.url); });
  while (made.length || queue.length) {
    if (made.length) made.shift().go(); else queue.shift()();
  }
  print(log.join(","));
})();
