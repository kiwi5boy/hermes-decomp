// Several variables printed under one declaration share one place. That reads
// the same as the bytecode as long as no read of one finds another's value
// there: a register's value read for the last time before the next variable is
// written (`x = require(1); x = interop(x)`, two registers of one name). It is
// wrong when their lives overlap, or when a read means a variable that lives
// somewhere else.
//
// `judge` follows one declaration through a function in statement order: who
// wrote the place last, over branches, loops (to a fixpoint), `switch`, `try`
// and jumps. A function created here can run at any time after, so what it
// writes counts from its creation on, and what it reads must survive to the end.
//
// The branches of a conditional expression are taken as if both ran, in order.

// One thing a function does to one of its declarations, or the control flow
// between them. Variables are indices into the declaration's `ids`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ev {
    Read(usize, u32),
    Write(usize, u32),
    // `let x;`: no value yet, in each round of a loop.
    Unset(usize),
    // A function created here uses the variable; the id is one that does.
    Closure(usize, u32, u32, super::Uses),
    If,
    Else,
    EndIf,
    Loop,
    // `once`: the body runs before the first test.
    EndLoop { once: bool },
    // A labelled block, which runs once.
    Block(u32),
    EndBlock,
    Switch,
    EndCase,
    EndSwitch { default: bool },
    Try,
    Catch,
    Finally,
    // To a label (its number), or to the innermost loop (or `switch`).
    Break(Option<u32>),
    Continue(bool),
    // `return`, `throw`.
    Leave,
}

// Who may have written the place last: bit 0 nobody, bit i+1 variable i. No
// bit: not reached.
type Held = u64;
const NOBODY: Held = 1;

fn bit(class: usize) -> Held {
    // More variables under one name than bits share the last one, which can
    // only hide a wrong read between two of those.
    1 << (class + 1).min(63)
}

enum Frame {
    If {
        entry: Held,
        then: Held,
    },
    Loop {
        start: usize,
        head: Held,
        broke: Held,
        again: Held,
    },
    Block {
        label: u32,
        broke: Held,
    },
    Switch {
        entry: Held,
        out: Held,
    },
    Try {
        any: Held,
        end: Held,
    },
}

// What a declaration holds before the function's statements run.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Start {
    Empty,
    // A parameter, a loop or catch variable: variable 0's value.
    Given,
    // A module-level name, which a line codegen wrote as text (an import) may
    // give variable 0's value.
    Text,
}

// Which dropped stores `target = value` a read of the target can stand on
// while the place holds the value: the store copied it, and nothing printed
// shows where. It is sure when the value is written once (a parameter's own
// value being one write) and the target not before that, or in a loop with
// it: the target can then hold nothing but that value until it is written.
struct Copies<'a> {
    copied: &'a dyn Fn(usize, usize) -> bool,
    // Writes of each variable: where on the tape, in which loops.
    writes: std::collections::HashMap<usize, Vec<(usize, Vec<usize>)>>,
}

impl<'a> Copies<'a> {
    fn new(
        tape: &[Ev],
        at: usize,
        class: &[usize],
        given: bool,
        copied: &'a dyn Fn(usize, usize) -> bool,
    ) -> Self {
        let mut c = Copies {
            copied,
            writes: Default::default(),
        };
        if given {
            c.writes.entry(class[0]).or_default().push((0, Vec::new()));
        }
        let mut loops = Vec::new();
        for (pc, ev) in tape.iter().enumerate() {
            let mut write = |v: u32, times: usize| {
                let w = c.writes.entry(class[v as usize]).or_default();
                w.extend(std::iter::repeat_n((pc, loops.clone()), times));
            };
            match *ev {
                Ev::Write(d, v) if d == at => write(v, 1),
                // Whenever it runs, as often as it runs.
                Ev::Closure(d, v, _, u) if d == at && u.writes > 0 => write(v, 2),
                Ev::Loop => loops.push(pc),
                Ev::EndLoop { .. } => {
                    loops.pop();
                }
                _ => {}
            }
        }
        c
    }

    fn holds(&self, target: usize, value: usize) -> bool {
        let none = Vec::new();
        let [(at, loops)] = self.writes.get(&value).unwrap_or(&none).as_slice() else {
            return false;
        };
        (self.copied)(target, value)
            && self
                .writes
                .get(&target)
                .unwrap_or(&none)
                .iter()
                .all(|(w, l)| w > at && !l.iter().any(|l| loops.contains(l)))
    }

    // The variables of `held` whose value a read of `v` must not find.
    fn wrong(&self, held: Held, v: usize) -> Held {
        let mut wrong = held & !NOBODY & !bit(v);
        for &w in self.writes.keys() {
            if wrong & bit(w) != 0 && self.holds(v, w) {
                wrong &= !bit(w);
            }
        }
        wrong
    }
}

// Whether the variables under the declaration can each have a name of their own:
// every read of one finds a value the same one was given here. Where the store
// of one into another was dropped as `x = x`, a read stands on the other's.
pub(super) fn stand_alone(tape: &[Ev], at: usize, class: &[usize]) -> bool {
    let mut classes = class.to_vec();
    classes.sort_unstable();
    classes.dedup();
    classes.iter().all(|&c| {
        // Variable 0 is no value, 1 this one; the others are out of the way.
        let own: Vec<Ev> = (tape.iter())
            .filter_map(|ev| match *ev {
                Ev::Read(d, v) if d == at => (class[v as usize] == c).then_some(Ev::Read(d, 1)),
                Ev::Write(d, v) if d == at => (class[v as usize] == c).then_some(Ev::Write(d, 1)),
                Ev::Closure(d, v, f, u) if d == at => {
                    (class[v as usize] == c).then_some(Ev::Closure(d, 1, f, u))
                }
                Ev::Unset(d) if d == at => Some(Ev::Write(d, 0)),
                ev => Some(ev),
            })
            .collect();
        judge(&own, at, &[0, 1], Start::Given, &|_, _| false).is_empty()
    })
}

// The references (indices into `tape`) that find another variable's value, each
// with that variable. `class[i]` is the variable that variable `i` counts as.
pub(super) fn judge(
    tape: &[Ev],
    at: usize,
    class: &[usize],
    start: Start,
    copied: &dyn Fn(usize, usize) -> bool,
) -> Vec<(usize, usize)> {
    let given = start == Start::Given;
    let copies = Copies::new(tape, at, class, given, copied);
    let of = |v: u32| class[v as usize];
    let mut written: Held = if given { bit(class[0]) } else { 0 };
    for ev in tape {
        match *ev {
            Ev::Write(d, v) if d == at => written |= bit(of(v)),
            Ev::Closure(d, v, _, u) if d == at && u.writes > 0 => written |= bit(of(v)),
            _ => {}
        }
    }
    let mut bad: std::collections::BTreeMap<usize, usize> = Default::default();
    let writer = |held: Held| (held & !NOBODY).trailing_zeros() as usize - 1;
    // A value nothing here ever writes lives elsewhere: the declaration hides
    // it, whoever wrote the place.
    let elsewhere = |v: usize| {
        written & bit(v) == 0
            && !(start == Start::Text && v == class[0])
            && !copies.writes.keys().any(|&w| copies.holds(v, w))
    };
    let mut held = if given { bit(class[0]) } else { NOBODY };
    // Functions created so far that read, and that write, the place.
    let mut readers: Vec<(usize, usize)> = Vec::new();
    // Those of them made while it may have held something else. One made with its
    // own value there has it until a write, which is looked at where it happens:
    // what else is held at the end is from a path that did not make it.
    let mut early: std::collections::BTreeSet<usize> = Default::default();
    let mut writers: Held = 0;
    let mut frames: Vec<Frame> = Vec::new();
    let mut pc = 0;
    while pc < tape.len() {
        let write = |held: &mut Held, to: Held, frames: &mut Vec<Frame>| {
            *held = to;
            for f in frames.iter_mut() {
                if let Frame::Try { any, .. } = f {
                    *any |= to;
                }
            }
        };
        match tape[pc] {
            Ev::Read(d, v) if d == at && held != 0 => {
                let v = of(v);
                let others = copies.wrong(held | writers, v);
                if others != 0 {
                    bad.entry(pc).or_insert(writer(others));
                } else if elsewhere(v) {
                    bad.entry(pc).or_insert(class[0]);
                }
            }
            Ev::Write(d, v) if d == at && held != 0 => {
                let v = of(v);
                for &(ev, r) in &readers {
                    if held & bit(r) != 0 && copies.wrong(bit(v), r) != 0 {
                        bad.entry(ev).or_insert(v);
                    }
                }
                write(&mut held, bit(v), &mut frames);
            }
            Ev::Unset(d) if d == at && held != 0 => write(&mut held, NOBODY, &mut frames),
            Ev::Closure(d, v, _, u) if d == at && held != 0 => {
                let v = of(v);
                if elsewhere(v) {
                    bad.entry(pc).or_insert(if held & !NOBODY != 0 {
                        writer(held)
                    } else {
                        class[0]
                    });
                } else {
                    if u.reads > 0 {
                        if held != bit(v) {
                            early.insert(pc);
                        }
                        if !readers.contains(&(pc, v)) {
                            readers.push((pc, v));
                        }
                    }
                    if u.writes > 0 {
                        writers |= bit(v);
                    }
                }
            }
            Ev::If => frames.push(Frame::If {
                entry: held,
                then: 0,
            }),
            Ev::Else => {
                if let Some(Frame::If { entry, then }) = frames.last_mut() {
                    *then = held;
                    held = *entry;
                }
            }
            Ev::EndIf => {
                if let Some(Frame::If { then, .. }) = frames.pop() {
                    held |= then;
                }
            }
            Ev::Loop => frames.push(Frame::Loop {
                start: pc,
                head: held,
                broke: 0,
                again: 0,
            }),
            Ev::EndLoop { once } => {
                if let Some(Frame::Loop {
                    start,
                    head,
                    broke,
                    again,
                }) = frames.last_mut()
                {
                    let end = held | *again;
                    let next = *head | end;
                    if next != *head {
                        *head = next;
                        held = next;
                        pc = *start + 1;
                        continue;
                    }
                    held = if once { end | *broke } else { *head | *broke };
                    frames.pop();
                }
            }
            Ev::Block(label) => frames.push(Frame::Block { label, broke: 0 }),
            Ev::EndBlock => {
                if let Some(Frame::Block { broke, .. }) = frames.pop() {
                    held |= broke;
                }
            }
            Ev::Switch => frames.push(Frame::Switch {
                entry: held,
                out: 0,
            }),
            Ev::EndCase => {
                if let Some(Frame::Switch { entry, out }) = frames.last_mut() {
                    *out |= held;
                    held = *entry;
                }
            }
            Ev::EndSwitch { default } => {
                if let Some(Frame::Switch { entry, out }) = frames.pop() {
                    held = if default { out } else { out | entry };
                }
            }
            Ev::Try => frames.push(Frame::Try { any: held, end: 0 }),
            Ev::Catch => {
                if let Some(Frame::Try { any, end }) = frames.last_mut() {
                    *end = held;
                    held = *any;
                }
            }
            Ev::Finally => {
                if let Some(Frame::Try { end, .. }) = frames.pop() {
                    held |= end;
                }
            }
            Ev::Break(label) => {
                let block = frames.iter_mut().rev().find_map(|f| match f {
                    Frame::Block { label: l, broke } if Some(*l) == label => Some(broke),
                    _ => None,
                });
                if let Some(broke) = block {
                    *broke |= held;
                } else {
                    // A loop's label is not on the tape: any loop around.
                    for f in frames.iter_mut().rev() {
                        match f {
                            Frame::Loop { broke, .. } => *broke |= held,
                            Frame::Switch { out, .. } if label.is_none() => *out |= held,
                            _ => continue,
                        }
                        if label.is_none() {
                            break;
                        }
                    }
                }
                held = 0;
            }
            Ev::Continue(label) => {
                for f in frames.iter_mut().rev() {
                    if let Frame::Loop { again, .. } = f {
                        *again |= held;
                        if !label {
                            break;
                        }
                    }
                }
                held = 0;
            }
            Ev::Leave => {
                leave(held, &readers, &early, &copies, &mut bad);
                held = 0;
            }
            _ => {}
        }
        pc += 1;
    }
    leave(held, &readers, &early, &copies, &mut bad);
    for &(ev, r) in &readers {
        let others = copies.wrong(writers, r);
        if others != 0 {
            bad.entry(ev).or_insert(writer(others));
        }
    }
    bad.into_iter().collect()
}

// The function is done: what the closures it leaves read is what is held now.
fn leave(
    held: Held,
    readers: &[(usize, usize)],
    early: &std::collections::BTreeSet<usize>,
    copies: &Copies,
    bad: &mut std::collections::BTreeMap<usize, usize>,
) {
    for &(ev, r) in readers.iter().filter(|(ev, _)| early.contains(ev)) {
        let others = copies.wrong(held, r);
        if others != 0 {
            bad.entry(ev)
                .or_insert(others.trailing_zeros() as usize - 1);
        }
    }
}
