// Where a parameter's name came from, and how much that is worth.
//
// The one place that orders the evidence for a parameter's name, as
// `NameSource` does for a slot's. A stronger source replaces a weaker one and
// never the reverse; `may_spread` says which names go on to the parameters
// linked to theirs.

/// Weakest first, so the derived order is the ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ParamSource {
    /// `p.userId` read in the body: the name of what `p` holds, not of `p`.
    MemberRead,
    /// Under a key, but through an operation: `{ userId: p.id }`, `{ off: !p }`.
    DerivedKey,
    /// What the body does with it: `str`, `arr`, `fn`.
    BodyType,
    /// The properties read on it fit a known shape: `location`, `response`.
    Shape,
    /// The method that takes the callback: `item`, `acc`, `result`.
    CallbackRole,
    /// A word of an error message about it.
    ErrorText,
    /// `{ login: p }` or `x.login = p`.
    Key,
    /// The text of a constant argument: `f("click")`.
    CallConstant,
    /// The noun of a call argument: `f(getEmail())`, `f(user.getName())`.
    CallResult,
    /// The object of an argument whose own property says nothing: `f(user[0])`.
    CallObject,
    /// The variable or property passed: `f(email)`, `f(user.email)`.
    CallArg,
}

/// A proposed parameter name and its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamHint {
    pub name: String,
    pub source: ParamSource,
}

impl ParamHint {
    pub fn new(name: impl Into<String>, source: ParamSource) -> Self {
        Self {
            name: name.into(),
            source,
        }
    }
}

/// The hints of one call site or one body, by parameter index.
pub type HintSite = Vec<Option<ParamHint>>;
