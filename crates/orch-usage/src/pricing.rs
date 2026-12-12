use crate::UsageError;
use gatehouse_wire::TokenCounts;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenCategory {
    Input,
    UncachedInput,
    Output,
    CacheRead,
    CacheWrite,
    Reasoning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rate {
    pub category: TokenCategory,
    /// Millionths of the declared unit per token.
    pub micro_units_per_token: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateCard {
    pub revision: String,
    pub unit: String,
    pub rates: Vec<Rate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Charge {
    pub revision: String,
    pub unit: String,
    /// None means at least one required counter was unavailable.
    pub micro_units: Option<u64>,
}

impl RateCard {
    /// Calculates a labeled estimate for one delta. Cumulative baselines are the caller's responsibility.
    pub fn calculate(&self, tokens: &TokenCounts) -> Result<Charge, UsageError> {
        self.ensure_valid()?;
        let has = |category| self.rates.iter().any(|rate| rate.category == category);
        if (tokens.is_cache_included_in_input
            && has(TokenCategory::Input)
            && (has(TokenCategory::CacheRead) || has(TokenCategory::CacheWrite)))
            || (tokens.is_reasoning_included_in_output
                && has(TokenCategory::Output)
                && has(TokenCategory::Reasoning))
        {
            return Err(UsageError::Invalid(
                "rate categories overlap for this provider".into(),
            ));
        }
        let mut total = Some(0_u64);
        for rate in &self.rates {
            let value = count(tokens, rate.category);
            total = match (total, value) {
                (Some(total), Some(value)) => Some(
                    value
                        .checked_mul(rate.micro_units_per_token)
                        .and_then(|charge| total.checked_add(charge))
                        .ok_or_else(|| UsageError::Invalid("charge overflow".into()))?,
                ),
                _ => None,
            };
        }
        Ok(Charge {
            revision: self.revision.clone(),
            unit: self.unit.clone(),
            micro_units: total,
        })
    }

    fn ensure_valid(&self) -> Result<(), UsageError> {
        for value in [&self.revision, &self.unit] {
            if value.is_empty()
                || value.len() > 128
                || !value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-/".contains(&byte))
            {
                return Err(UsageError::Invalid("invalid rate revision or unit".into()));
            }
        }
        let categories: std::collections::BTreeSet<_> =
            self.rates.iter().map(|r| r.category).collect();
        if self.rates.is_empty() || self.rates.len() > 6 || categories.len() != self.rates.len() {
            return Err(UsageError::Invalid(
                "rates must have unique categories".into(),
            ));
        }
        if categories.contains(&TokenCategory::Input)
            && categories.contains(&TokenCategory::UncachedInput)
        {
            return Err(UsageError::Invalid("input rates overlap".into()));
        }
        Ok(())
    }
}

fn count(tokens: &TokenCounts, category: TokenCategory) -> Option<u64> {
    match category {
        TokenCategory::Output => tokens.output,
        TokenCategory::CacheRead => tokens.cache_read,
        TokenCategory::CacheWrite => tokens.cache_write,
        TokenCategory::Reasoning => tokens.reasoning,
        TokenCategory::UncachedInput if tokens.is_cache_included_in_input => tokens
            .input?
            .checked_sub(tokens.cache_read?)?
            .checked_sub(tokens.cache_write?),
        TokenCategory::Input | TokenCategory::UncachedInput => tokens.input,
    }
}
