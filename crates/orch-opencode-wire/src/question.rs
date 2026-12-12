use serde::Serialize;

use crate::OpenCodeWireError;
use crate::limits::MAX_TEXT_BYTES;
use crate::validation::ensure_text;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuestionReply {
    pub answers: Vec<Vec<String>>,
}

impl QuestionReply {
    pub fn repeated(value: impl Into<String>, count: usize) -> Result<Self, OpenCodeWireError> {
        let value = value.into();
        ensure_text(&value, "answers[0][0]", MAX_TEXT_BYTES)?;
        if !(1..=16).contains(&count) {
            return Err(OpenCodeWireError::invalid(
                "answers",
                "must answer between 1 and 16 questions",
            ));
        }
        Ok(Self {
            answers: vec![vec![value]; count],
        })
    }
}
