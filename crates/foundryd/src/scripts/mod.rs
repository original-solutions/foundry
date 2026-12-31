pub(crate) mod answer;
pub mod command;
pub(crate) mod input;
pub mod manifest;
pub mod package;
pub(crate) mod run;

pub(crate) type ScriptWatch =
    crate::checks::watch::ShelfWatch<foundry_proto::script::ScriptManifest>;
