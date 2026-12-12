use crate::UsageError;
use gatehouse_wire::{CounterMode, EnsureValid, TokenCounts, UsageObservation};

/// A first cumulative sample is a baseline, not a billable delta from an assumed zero.
pub fn delta_since(
    current: &UsageObservation,
    previous: Option<&UsageObservation>,
) -> Result<TokenCounts, UsageError> {
    current
        .ensure_valid()
        .map_err(|error| UsageError::Invalid(error.to_string()))?;
    if current.mode == CounterMode::Delta {
        return Ok(current.tokens.clone());
    }
    let Some(previous) = previous else {
        return Ok(TokenCounts {
            is_cache_included_in_input: current.tokens.is_cache_included_in_input,
            is_reasoning_included_in_output: current.tokens.is_reasoning_included_in_output,
            ..TokenCounts::default()
        });
    };
    previous
        .ensure_valid()
        .map_err(|error| UsageError::Invalid(error.to_string()))?;
    if current.source != previous.source
        || current.scope_id != previous.scope_id
        || current.epoch != previous.epoch
        || current.mode != previous.mode
        || current.tokens.is_cache_included_in_input != previous.tokens.is_cache_included_in_input
        || current.tokens.is_reasoning_included_in_output
            != previous.tokens.is_reasoning_included_in_output
    {
        return Err(UsageError::Invalid(
            "cumulative baseline scope changed".into(),
        ));
    }
    let a = &current.tokens;
    let b = &previous.tokens;
    Ok(TokenCounts {
        input: difference(a.input, b.input)?,
        output: difference(a.output, b.output)?,
        cache_read: difference(a.cache_read, b.cache_read)?,
        cache_write: difference(a.cache_write, b.cache_write)?,
        reasoning: difference(a.reasoning, b.reasoning)?,
        is_cache_included_in_input: a.is_cache_included_in_input,
        is_reasoning_included_in_output: a.is_reasoning_included_in_output,
    })
}

fn difference(current: Option<u64>, previous: Option<u64>) -> Result<Option<u64>, UsageError> {
    match (current, previous) {
        (Some(current), Some(previous)) => {
            current.checked_sub(previous).map(Some).ok_or_else(|| {
                UsageError::Invalid("cumulative counter decreased without a new epoch".into())
            })
        }
        _ => Ok(None),
    }
}
