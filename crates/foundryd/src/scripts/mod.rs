pub(crate) mod answer;
pub mod command;
pub(crate) mod input;
pub(crate) mod listed;
pub mod manifest;
pub mod new;
pub mod package;
pub(crate) mod run;
pub(crate) mod sample;
#[cfg(test)]
mod schema_tests;
pub mod trial;

pub(crate) type ScriptWatch =
    crate::checks::watch::ShelfWatch<foundry_proto::script::ScriptManifest>;
