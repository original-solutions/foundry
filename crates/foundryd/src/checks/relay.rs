use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::thread;

pub(super) trait Wire: Read + Write + Send + Sized + 'static {
    fn again(&self) -> io::Result<Self>;
    fn end(&self, how: Shutdown);
}

impl Wire for TcpStream {
    fn again(&self) -> io::Result<Self> {
        self.try_clone()
    }

    fn end(&self, how: Shutdown) {
        let _ = self.shutdown(how);
    }
}

impl Wire for UnixStream {
    fn again(&self) -> io::Result<Self> {
        self.try_clone()
    }

    fn end(&self, how: Shutdown) {
        let _ = self.shutdown(how);
    }
}

pub(super) fn relay(mut client: impl Wire, mut server: impl Wire) -> io::Result<()> {
    let mut asking = client.again()?;
    let mut asked = server.again()?;
    let up = thread::Builder::new().spawn(move || {
        let _ = io::copy(&mut asking, &mut asked);
        asked.end(Shutdown::Write);
    })?;
    let _ = io::copy(&mut server, &mut client);
    client.end(Shutdown::Both);
    server.end(Shutdown::Both);
    let _ = up.join();
    Ok(())
}
