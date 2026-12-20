// Which names a slot may take from the context (`inherit_slot_names`).
//
// Accuracy guard: a placeholder, a counter fallback or a name that is no
// identifier is never inherited. An honest generic name is preferred over a
// wrong one.

// A slot name worth inheriting: not one of the generic fallbacks
// (`closure_N`, `outerN`, `argN`, `rN`, `tmp*`, `cN`, `reN`, `fN`).
pub(super) fn is_inheritable(name: &str) -> bool {
    if name.len() < 2 {
        return false;
    }
    // A name that is not a valid identifier was never a binding name: it is an
    // export key read verbatim, such as the `get ActivityIndicator` accessor a
    // module defines on its exports. Inheriting it puts a getter's name on the
    // module object, so `react-native` was printed as `get_ActivityIndicator`
    // once the space was sanitised away.
    if !crate::util::is_valid_identifier(name) {
        return false;
    }
    if crate::ir::placeholder::has_prefix(name) || name.starts_with("outer") {
        return false;
    }
    if name.starts_with("tmp") {
        return false;
    }
    // prefix + all-digits fallbacks: argN, rN, cN, fN, reN
    for pre in ["arg", "re", "r", "c", "f"] {
        if let Some(rest) = name.strip_prefix(pre) {
            if !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessor_keys_are_not_inheritable() {
        // An exports accessor key reaches a slot verbatim. It is a property name,
        // never the name of the binding holding the module, so inheriting it
        // renamed `react-native` into `get_ActivityIndicator`.
        assert!(!is_inheritable("get ActivityIndicator"));
        assert!(!is_inheritable("set value"));
        assert!(!is_inheritable("app-platform"));
        assert!(!is_inheritable("2fa"));
    }

    #[test]
    fn real_binding_names_still_inherit() {
        assert!(is_inheritable("SecureStore"));
        assert!(is_inheritable("_reactNative"));
        assert!(is_inheritable("$schema"));
    }

    #[test]
    fn generic_names_stay_rejected() {
        for name in ["r12", "arg3", "c0", "re7", "f2"] {
            assert!(!is_inheritable(name), "{name} should not be inherited");
        }
    }
}
