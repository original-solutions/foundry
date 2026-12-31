use foundry_proto::script::ScriptManifest;

pub fn parse(bytes: &[u8]) -> Result<ScriptManifest, String> {
    let _ = bytes;
    Err("scripts are not read yet".into())
}

#[cfg(test)]
mod tests;
