use std::{cell::Cell, rc::Rc};

use gatehouse_webui_api::AuthState;

#[derive(Clone)]
pub(crate) struct AuthOwner(Rc<Cell<u64>>, Rc<dyn Fn(u64)>);

impl Default for AuthOwner {
    fn default() -> Self {
        Self::new(Rc::new(|_| {}))
    }
}

impl PartialEq for AuthOwner {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl AuthOwner {
    pub(crate) fn new(changed: Rc<dyn Fn(u64)>) -> Self {
        Self(Rc::default(), changed)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.0.get()
    }

    pub(crate) fn ensure_invalidated_if(&self, generation: u64) -> bool {
        if generation != self.generation() {
            return false;
        }
        self.0.set(generation.wrapping_add(1));
        gatehouse_webui_provider_rum::clear_user();
        (self.1)(self.generation());
        true
    }

    pub(crate) fn begin_logout(&self, generation: u64) -> Option<LogoutAttempt> {
        self.ensure_invalidated_if(generation)
            .then(|| LogoutAttempt {
                owner: self.clone(),
                generation: self.generation(),
            })
    }

    pub(crate) fn begin(&self) -> Attempt {
        self.ensure_invalidated_if(self.generation());
        Attempt {
            owner: self.clone(),
            generation: self.generation(),
            finished: false,
        }
    }
}

pub(crate) struct Attempt {
    owner: AuthOwner,
    generation: u64,
    finished: bool,
}

impl Attempt {
    pub(crate) fn is_current(&self) -> bool {
        self.owner.generation() == self.generation
    }

    pub(crate) fn accept(mut self, state: AuthState) -> Option<AuthState> {
        self.finished = true;
        if self.owner.generation() != self.generation {
            return None;
        }
        gatehouse_webui_provider_rum::apply_session(&serde_json::json!({
            "principal": {"actor_id":state.principal.actor_id},
            "csrf_token":state.csrf_token,
            "rum":state.rum,
        }));
        Some(state)
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.finished {
            self.owner.ensure_invalidated_if(self.generation);
        }
    }
}

#[cfg(test)]
#[path = "auth_owner/tests.rs"]
mod tests;

pub(crate) struct LogoutAttempt {
    owner: AuthOwner,
    generation: u64,
}

impl LogoutAttempt {
    pub(crate) fn ensure_completed(self) -> bool {
        self.owner.ensure_invalidated_if(self.generation)
    }
}
