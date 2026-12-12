use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::Arc;

use gatehouse_wire::HarnessKind;

use crate::{DriverError, HarnessDriver};

#[derive(Clone, Default)]
pub struct DriverRegistry {
    drivers: BTreeMap<HarnessKind, Arc<dyn HarnessDriver>>,
}

impl DriverRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, driver: Arc<dyn HarnessDriver>) -> Result<(), DriverError> {
        let kind = driver.kind();
        match self.drivers.entry(kind) {
            Entry::Vacant(entry) => {
                entry.insert(driver);
                Ok(())
            }
            Entry::Occupied(_) => Err(DriverError::Duplicate(kind)),
        }
    }

    pub fn get(&self, kind: HarnessKind) -> Result<Arc<dyn HarnessDriver>, DriverError> {
        self.drivers
            .get(&kind)
            .cloned()
            .ok_or(DriverError::Missing(kind))
    }

    pub fn kinds(&self) -> impl Iterator<Item = HarnessKind> + '_ {
        self.drivers.keys().copied()
    }
}
