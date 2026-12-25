// Where a parameter's name came from, and how much that is worth.
//
// The one place that orders the evidence for a parameter's name, as
// `NameSource` does for a slot's. The strongest source wins the vote
// (`vote_on_names`), a name that came over a link fills only an empty place,
// and `spreads` says which names go over links at all. BINDING_MODEL.md §9 has
// the counts behind the order.
//
// Not sources, because they name another value than the parameter's:
// - `p.userId`: what `p` holds, not `p`;
// - `{ id: p.id }`, `{ off: !p }`: what is made of `p`;
// - `f(match[1])`, `f(user.getName())`: `match` and `user` are not the argument.
//
// Placeholders (`item10010`, `closure_3`, `r5`) are no names at all: see
// `is_generic_name`. A parameter with no source left prints as `argN`.
// Module factories take their names from Metro's layout, over all of these.

/// Weakest first, so the derived order is the ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ParamSource {
    /// The method that takes the callback: `item`, `acc`, `result`.
    CallbackRole,
    /// What a builtin it is passed to calls its parameter: `delay`
    /// (`builtin_signatures`).
    Builtin,
    /// The text of a constant argument: `f("click")`. A value, not a name.
    CallConstant,
    /// What the value is used as: `arr`, `fn`, `flag`, whether the body says so
    /// or a caller's local was named so.
    BodyType,
    /// A key that says nothing of its value (`{ current: p }`), or one of
    /// several the parameter is stored under.
    VagueKey,
    /// A word of an error message about it.
    ErrorText,
    /// The properties read on it are all of a known shape: `location`.
    Shape,
    /// The noun of a call argument: `f(getEmail())`.
    CallResult,
    /// The variable or property passed: `f(email)`, `f(user.email)`.
    CallArg,
    /// The one key it is stored under: `{ login: p }` or `x.login = p`. Above
    /// the call sites: it is the function's own word for the value, where a
    /// call site gives one caller's.
    Key,
}

impl ParamSource {
    /// Whether a call site gave the name, not the function's own body.
    pub fn is_callers(self) -> bool {
        matches!(self, Self::CallConstant | Self::CallResult | Self::CallArg)
    }

    /// Whether the name goes on to a parameter that holds the same value.
    pub fn spreads(self) -> bool {
        !matches!(
            self,
            Self::CallbackRole | Self::Builtin | Self::CallConstant | Self::VagueKey
        )
    }

    /// The sources that spread, strongest first.
    pub fn spreading() -> impl Iterator<Item = Self> {
        [
            Self::Key,
            Self::CallArg,
            Self::CallResult,
            Self::Shape,
            Self::ErrorText,
            Self::BodyType,
        ]
        .into_iter()
    }
}

/// A proposed parameter name and its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamHint {
    pub name: String,
    pub source: ParamSource,
    /// One caller's word for what it passes. It goes on to the functions the
    /// parameter is passed to, never back to the function's other callers: they
    /// pass values of their own.
    pub from_one_caller: bool,
}

impl ParamHint {
    pub fn new(name: impl Into<String>, source: ParamSource) -> Self {
        Self {
            name: name.into(),
            source,
            from_one_caller: false,
        }
    }

    /// The hint as a function called with this parameter gets it.
    pub fn passed_down(&self) -> Self {
        Self {
            from_one_caller: true,
            ..self.clone()
        }
    }

    /// The source, lowered where the spelling itself says the evidence is weak.
    pub fn weight(&self) -> ParamSource {
        if is_type_name(&self.name) {
            return self.source.min(ParamSource::BodyType);
        }
        if self.source == ParamSource::Key && is_vague_key(&self.name) {
            return ParamSource::VagueKey;
        }
        self.source
    }
}

/// The hints of one call site or one body, by parameter index.
pub type HintSite = Vec<Option<ParamHint>>;

// The names register naming gives a local for its type alone, with or without
// the number that keeps two apart (`items`, `items2`).
fn is_type_name(name: &str) -> bool {
    matches!(
        name.trim_end_matches(|c: char| c.is_ascii_digit()),
        "arr" | "items" | "fn" | "flag" | "promise" | "iter" | "bigint" | "self"
    )
}

fn is_vague_key(name: &str) -> bool {
    matches!(name, "current" | "value" | "_value" | "v")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_name_is_weak_wherever_it_comes_from() {
        let weight = |n: &str, s| ParamHint::new(n, s).weight();
        assert_eq!(
            weight("items2", ParamSource::CallArg),
            ParamSource::BodyType
        );
        assert_eq!(weight("errors", ParamSource::Key), ParamSource::Key);
        assert_eq!(weight("current", ParamSource::Key), ParamSource::VagueKey);
        assert_eq!(
            weight("current", ParamSource::CallArg),
            ParamSource::CallArg
        );
    }

    #[test]
    fn spreading_lists_what_spreads_strongest_first() {
        let list: Vec<_> = ParamSource::spreading().collect();
        assert!(list.windows(2).all(|w| w[0] > w[1]));
        assert!(list.iter().all(|s| s.spreads()));
    }
}
