//! Export checks for forwarding pairs identified by a backend.

use super::ModuleImportGraph;
use crate::{FindingKind, FindingPlace, ForwarderDirection, ForwarderFact, GraphFinding, Zone};

impl ModuleImportGraph<'_> {
    /// Production forwarders whose class and function the module both export.
    pub fn dual_surface_forwarders(&self) -> Vec<GraphFinding> {
        let mut findings = Vec::new();
        for module in self.modules {
            if module.zone != Zone::Production || module.entry_points.is_init {
                continue;
            }
            for forwarder in &module.forwards {
                let ForwarderFact {
                    direction,
                    class_name,
                    method,
                    function,
                    line,
                } = forwarder;
                if !module.exports.exports(class_name) || !module.exports.exports(function) {
                    continue;
                }
                let (symbol, evidence) = match direction {
                    ForwarderDirection::MethodToFunction => (
                        format!("{class_name}.{method}"),
                        format!(
                            "`{class_name}.{method}` only passes its arguments and `self` attributes to `{function}`, and this module exports both, so one behavior has two public entry points. Keep one: move the body of `{function}` into the method and drop `{function}` from the exports, or remove the method."
                        ),
                    ),
                    ForwarderDirection::FunctionToMethod => (
                        function.clone(),
                        format!(
                            "`{function}` only builds `{class_name}` and calls its `{method}` method, and this module exports both, so one behavior has two public entry points. Keep one: drop `{function}` and let callers use `{class_name}`, or make the class private."
                        ),
                    ),
                };
                findings.push(GraphFinding {
                    kind: FindingKind::DualSurfaceForwarder,
                    places: vec![FindingPlace::line(&module.shown, *line)],
                    evidence,
                    symbol: Some(symbol),
                });
            }
        }
        findings
    }
}
