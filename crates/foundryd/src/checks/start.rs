use std::path::Path;
use std::process::ExitCode;

pub fn command(_proxy: Option<&Path>, _command: &[String]) -> ExitCode {
    ExitCode::from(125)
}
