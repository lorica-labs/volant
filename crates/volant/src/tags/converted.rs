// SPDX-License-Identifier: GPL-3.0-or-later
//! The template value of each variable of a layer that a render read, by name, converted once
//! for all the renders that read it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

#[derive(Debug, Default)]
pub struct Converted {
    slots: Mutex<HashMap<String, Arc<OnceLock<minijinja::Value>>>>,
}

impl Converted {
    /// The value kept for `name`, or what `convert` makes, kept from now on. Renders that read
    /// the name at once wait for one conversion; a read of another name does not wait.
    pub fn get_or_convert(
        &self,
        name: &str,
        convert: impl FnOnce() -> minijinja::Value,
    ) -> minijinja::Value {
        let slot = {
            let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            match slots.get(name) {
                Some(slot) => Arc::clone(slot),
                None => Arc::clone(slots.entry(name.to_string()).or_default()),
            }
        };
        slot.get_or_init(convert).clone()
    }

    /// Takes `slot` as the conversion of `name`, unless one is kept already: a render the memo
    /// kept carries the conversion of its value, made once for every map it is written into.
    pub fn share(&self, name: &str, slot: Arc<OnceLock<minijinja::Value>>) {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if !slots.contains_key(name) {
            slots.insert(name.to_string(), slot);
        }
    }

    /// Whether `name` was converted.
    pub fn contains(&self, name: &str) -> bool {
        let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        slots.get(name).is_some_and(|slot| slot.get().is_some())
    }

    /// Forgets the conversion of `name`: its value changed.
    pub fn forget(&mut self, name: &str) {
        self.slots
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name);
    }

    /// Forgets every conversion: the values they were made from changed.
    pub fn clear(&mut self) {
        self.slots
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name being converted holds only its own slot: another name converts meanwhile.
    #[test]
    fn a_slow_conversion_stalls_no_other_name() {
        let converted = Arc::new(Converted::default());
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let slow = {
            let converted = Arc::clone(&converted);
            std::thread::spawn(move || {
                converted.get_or_convert("slow", || {
                    let freed = wait.recv_timeout(std::time::Duration::from_secs(10));
                    minijinja::Value::from(freed.is_ok())
                })
            })
        };
        while converted.slots.lock().unwrap().is_empty() {
            std::thread::yield_now();
        }
        let fast = converted.get_or_convert("fast", || minijinja::Value::from(2));
        assert_eq!(fast, minijinja::Value::from(2));
        go.send(()).unwrap();
        assert_eq!(slow.join().unwrap(), minijinja::Value::from(true));
    }
}
