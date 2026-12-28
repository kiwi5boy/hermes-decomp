// d3-time's `timeInterval`: `filter` makes a new interval with no `count` and no `field`, the
// recursive call inlined, so the function makes itself on a scope with two slots unset.
globalThis.lib = (function () {
  const t0 = new Date, t1 = new Date;
  function timeInterval(floori, offseti, count, field) {
    function interval(date) { return floori(date = arguments.length === 0 ? new Date : new Date(+date)), date; }
    interval.floor = (date) => { return floori(date = new Date(+date)), date; };
    interval.ceil = (date) => { return floori(date = new Date(date - 1)), offseti(date, 1), floori(date), date; };
    interval.round = (date) => { const d0 = interval(date), d1 = interval.ceil(date); return date - d0 < d1 - date ? d0 : d1; };
    interval.offset = (date, step) => { return offseti(date = new Date(+date), step == null ? 1 : Math.floor(step)), date; };
    interval.range = (start, stop, step) => {
      const range = []; start = interval.ceil(start); step = step == null ? 1 : Math.floor(step);
      if (!(start < stop) || !(step > 0)) return range;
      let previous; do range.push(previous = new Date(+start)), offseti(start, step), floori(start); while (previous < start && start < stop);
      return range;
    };
    interval.filter = (test) => timeInterval((date) => { if (date >= date) while (floori(date), !test(date)) date.setTime(date - 1); },
      (date, step) => { if (date >= date) { if (step < 0) while (++step <= 0) { while (offseti(date, -1), !test(date)) {} } else while (--step >= 0) { while (offseti(date, +1), !test(date)) {} } } });
    if (count) {
      interval.count = (start, end) => { t0.setTime(+start), t1.setTime(+end); floori(t0), floori(t1); return Math.floor(count(t0, t1)); };
      interval.every = (step) => { step = Math.floor(step); return !isFinite(step) || !(step > 0) ? null : !(step > 1) ? interval : interval.filter(field ? (d) => field(d) % step === 0 : (d) => interval.count(0, d) % step === 0); };
    }
    return interval;
  }
  return { timeInterval };
})();
const H = 3600000;
const hour = lib.timeInterval((d) => { d.setTime(d - d % H); }, (d, s) => { d.setTime(+d + s * H); }, (a, b) => (b - a) / H, (d) => (+d / H) % 24);
const show = (r) => print(r.map((d) => +d / H).join(","));
show(hour.range(new Date(0), new Date(5 * H)));
const three = hour.every(3); show(three.range(new Date(1), new Date(20 * H)));
const six = three.filter((d) => (+d / H) % 6 === 0); show(six.range(new Date(1), new Date(30 * H)));
const tw = six.filter((d) => (+d / H) % 4 === 0); show(tw.range(new Date(1), new Date(60 * H)));
print(typeof three.count, typeof six.every, +six.floor(new Date(13 * H)) / H, +six.offset(new Date(6 * H), 2) / H, +hour(new Date(H + 5)) / H, +three.round(new Date(4 * H)) / H);
