use std::collections::BTreeMap;

use super::{RunContext, RunError, RunReads};

#[derive(Clone, Debug, Default)]
pub(in crate::factory) struct Faults(BTreeMap<String, String>);

impl Faults {
    pub(in crate::factory) fn settle(
        ctx: &RunContext<'_>,
        of: impl Fn(&mut RunReads) -> &mut Self,
        about: &str,
        done: Result<(), RunError>,
        warn: impl FnOnce(&str),
    ) -> Result<(), RunError> {
        let error = match done {
            Ok(()) => {
                of(&mut ctx.reads()).0.remove(about);
                return Ok(());
            }
            Err(error @ RunError::LeaseLost(_)) => return Err(error),
            Err(error) => ctx.hide(&error.to_string()),
        };
        let mut reads = ctx.reads();
        let faults = of(&mut reads);
        if faults.0.get(about) != Some(&error) {
            warn(&error);
            faults.0.insert(about.to_owned(), error);
        }
        Ok(())
    }

    pub(super) fn keep(&mut self, mut about: impl FnMut(&str) -> bool) {
        self.0.retain(|held, _| about(held));
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(in crate::factory) fn said(&self) -> BTreeMap<String, String> {
        self.0.clone()
    }
}
