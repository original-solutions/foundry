use std::io::{Read, Write};

pub(super) trait Wire: Read + Write + Send + Sized + 'static {}
