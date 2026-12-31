use std::path::Path;

use serde::Deserialize;

const FILE: &str = "plugin.json";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub contract: u32,
    pub stage: String,
    pub run: Vec<String>,
    pub minutes: u32,
    #[serde(default)]
    pub network: bool,
    #[serde(default)]
    pub secrets: Vec<String>,
}

impl Package {
    pub fn read(folder: &Path) -> Result<Package, String> {
        let file = folder.join(FILE);
        let text = std::fs::read(&file)
            .map_err(|error| format!("{} could not be read: {error}", file.display()))?;
        serde_json::from_slice(&text)
            .map_err(|error| format!("{} is not a package's {FILE}: {error}", file.display()))
    }
}
