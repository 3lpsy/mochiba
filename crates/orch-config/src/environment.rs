use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};

pub trait Environment {
    fn get(&self, name: &str) -> Option<OsString>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemEnvironment;

impl Environment for SystemEnvironment {
    fn get(&self, name: &str) -> Option<OsString> {
        std::env::var_os(name)
    }
}

#[derive(Debug, Clone, Default)]
pub struct MapEnvironment(BTreeMap<OsString, OsString>);

impl MapEnvironment {
    pub fn insert(&mut self, name: impl Into<OsString>, value: impl Into<OsString>) {
        self.0.insert(name.into(), value.into());
    }
}

impl Environment for MapEnvironment {
    fn get(&self, name: &str) -> Option<OsString> {
        self.0.get(OsStr::new(name)).cloned()
    }
}
