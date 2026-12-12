mod compile;
mod ip_guard;
mod matcher;
mod path;
mod rule_match;
mod simulate;

#[cfg(test)]
mod tests;

pub(crate) use compile::is_canonical_hostname;
pub use compile::{CompiledEgressPolicy, ShadowedRuleWarning, compile_policy};
pub(crate) use ip_guard::{is_explicit_ip_literal_rule, is_unconstrained_ip_allow};
pub use matcher::{EgressEvalInput, EgressEvalOutcome, EvalMethod};
pub use path::{canonical_path, fully_percent_decoded, is_path_match};
pub use simulate::simulate_policy;
