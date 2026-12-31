use std::path::Path;

use foundry_proto::factory::CheckSecret;
use foundry_proto::script::{HeldScript, ScriptManifest};

use super::manifest;
use crate::checks::kept::{Packaged, SCRIPTS, Shelf};
use crate::checks::package::manifest_in;

impl Packaged for ScriptManifest {
    const SHELF: Shelf = SCRIPTS;
    type Held = HeldScript;

    fn read(folder: &Path) -> Result<Self, String> {
        manifest::parse(&manifest_in(folder)?)
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn version(&self) -> &str {
        &self.version
    }

    fn run(&self) -> &[String] {
        &self.run
    }

    fn secrets(&self) -> &[String] {
        &self.secrets
    }

    fn held(self, digest: String, secrets: Vec<CheckSecret>) -> HeldScript {
        HeldScript {
            digest,
            manifest: self,
            secrets,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
