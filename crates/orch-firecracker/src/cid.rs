use std::collections::BTreeSet;
use std::sync::Mutex;

use orch_runtime::RuntimeError;

/// Allocates unique guest vsock CIDs within an operator-configured range.
#[derive(Debug)]
pub struct CidAllocator {
    min: u32,
    max: u32,
    state: Mutex<AllocatorState>,
}

#[derive(Debug)]
struct AllocatorState {
    next: u32,
    active: BTreeSet<u32>,
}

impl CidAllocator {
    pub fn new(min: u32, max: u32) -> Result<Self, RuntimeError> {
        if min < 3 || min > max {
            return Err(RuntimeError::invalid(
                "vsock.cid_range",
                "CID range must satisfy 3 <= cid_min <= cid_max",
            ));
        }
        Ok(Self {
            min,
            max,
            state: Mutex::new(AllocatorState {
                next: min,
                active: BTreeSet::new(),
            }),
        })
    }

    /// Reserve the next available CID in `[min, max]`.
    pub fn allocate(&self) -> Result<u32, RuntimeError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| RuntimeError::Backend("vsock CID allocator lock poisoned".to_owned()))?;
        let span = u64::from(self.max) - u64::from(self.min) + 1;
        if (state.active.len() as u64) >= span {
            return Err(RuntimeError::Backend(
                "no available vsock guest CIDs in configured range".to_owned(),
            ));
        }
        let mut candidate = state.next;
        loop {
            if !state.active.contains(&candidate) {
                state.active.insert(candidate);
                state.next = if candidate == self.max {
                    self.min
                } else {
                    candidate + 1
                };
                return Ok(candidate);
            }
            candidate = if candidate == self.max {
                self.min
            } else {
                candidate + 1
            };
        }
    }

    /// Return a previously reserved CID to the free pool.
    pub fn release(&self, cid: u32) {
        if let Ok(mut state) = self.state.lock() {
            state.active.remove(&cid);
        }
    }

    pub fn active_count(&self) -> usize {
        self.state.lock().map_or(0, |state| state.active.len())
    }
}
