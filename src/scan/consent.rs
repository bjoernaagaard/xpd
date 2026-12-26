//! The bundled rules whose fixes may delete a statement without a plan.

use xpd_fix::{Consent, SafeDeletion};

use crate::pack::Pack;
use crate::rule_id::RuleId;

/// Each rule that ships with xpd and deletes a statement, with the reason why that is safe. A
/// fix of any other rule that deletes code becomes a plan.
const SAFE_DELETIONS: &[(&str, &str, SafeDeletion)] = &[
    ("arch", "removed-in-arch", SafeDeletion::NoEffect),
    ("harden", "disabled-test", SafeDeletion::TestMarker),
    (
        "linearmodels",
        "deprecated-in-linearmodels",
        SafeDeletion::NoEffect,
    ),
    ("pandas", "deprecated-in-pandas-3", SafeDeletion::NoEffect),
    ("pymoo", "has-terminated-assignment", SafeDeletion::NoEffect),
    ("python", "pass-through-function", SafeDeletion::Inlined),
    ("python", "symbol-alias", SafeDeletion::Inlined),
    ("untangle", "single-use-module", SafeDeletion::Inlined),
    ("untangle", "single-use-wrapper", SafeDeletion::Inlined),
    ("xpd", "unused-suppression", SafeDeletion::UnusedSuppression),
];

/// What the fixes of the rule `id` in `pack` may delete.
pub(super) fn consent_of(pack: &Pack, id: &RuleId) -> Consent<'static> {
    if pack.is_local() {
        return Consent::Safe(SafeDeletion::ProjectRule);
    }
    bundled_consent(id.package(), id.name())
}

/// What the fix of the bundled rule `rule`, such as `python/symbol-alias`, may delete in a
/// workspace.
pub(crate) fn workspace_consent(rule: &str) -> Consent<'static> {
    let (package, name) = rule.split_once('/').unwrap_or(("", rule));
    bundled_consent(package, name)
}

fn bundled_consent(package: &str, name: &str) -> Consent<'static> {
    (SAFE_DELETIONS.iter())
        .find(|(of, rule, _)| *of == package && *rule == name)
        .map_or(Consent::None, |(_, _, reason)| Consent::Safe(*reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_rule_that_may_delete_exists() {
        for (package, name, _) in SAFE_DELETIONS {
            let pack = match *package {
                "xpd" => Pack::suppressions().unwrap(),
                package => crate::pack::embedded_pack(package).unwrap(),
            };
            let known = pack.rules.iter().any(|rule| rule.id.name() == *name);
            assert!(known, "{package}/{name}");
        }
    }
}
