use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub contract: u32,
    pub stage: String,
    pub run: Vec<String>,
    pub minutes: u32,
    pub network: bool,
    pub secrets: Vec<String>,
}

impl Package {
    pub fn read(_folder: &Path) -> Result<Package, String> {
        Err(String::new())
    }
}
