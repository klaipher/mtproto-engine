#![forbid(unsafe_code)]

use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr};

use mio::net::TcpStream;
use mio::{Interest, Registry, Token};

use crate::host_stream::HostPipe;

/// What a connection reads and writes: its own socket, or a stream the host opened for it.
pub(crate) enum Pipe {
    Socket(TcpStream),
    Host(HostPipe),
}

impl Pipe {
    pub(crate) fn connect(registry: &Registry, token: Token, address: SocketAddr) -> io::Result<Self> {
        let mut socket = TcpStream::connect(address)?;
        registry.register(&mut socket, token, Interest::READABLE | Interest::WRITABLE)?;
        Ok(Pipe::Socket(socket))
    }

    pub(crate) fn is_host(&self) -> bool {
        matches!(self, Pipe::Host(_))
    }

    /// Ok(true) once the connection is up, Ok(false) while it is still being made.
    pub(crate) fn finish_connect(&mut self) -> io::Result<bool> {
        match self {
            Pipe::Socket(socket) => {
                if let Some(error) = socket.take_error()? {
                    return Err(error);
                }
                match socket.peer_addr() {
                    Ok(_) => {
                        let _ = socket.set_nodelay(true);
                        Ok(true)
                    }
                    Err(error) if error.kind() == ErrorKind::NotConnected => Ok(false),
                    Err(error) => Err(error),
                }
            }
            Pipe::Host(pipe) => pipe.is_connected(),
        }
    }

    /// Whether it runs over cellular data. None when only the device's own path says: a VPN's tunnel, or
    /// a stream the host opened.
    pub(crate) fn is_cellular(&self) -> Option<bool> {
        let name = crate::interface::interface_name_for(self.local_address()?)?;
        crate::interface::is_cellular_interface(&name)
    }

    /// The device's address the socket is bound to; None for a host stream.
    fn local_address(&self) -> Option<IpAddr> {
        match self {
            Pipe::Socket(socket) => socket
                .local_addr()
                .ok()
                .map(|address| address.ip().to_canonical())
                .filter(|address| !address.is_unspecified()),
            Pipe::Host(_) => None,
        }
    }

    /// The device no longer has the address the socket is bound to: nothing gets through it again, and
    /// the kernel does not say so.
    pub(crate) fn is_stranded(&self, device_addresses: &[IpAddr]) -> bool {
        self.local_address().is_some_and(|address| !device_addresses.contains(&address))
    }

    /// Asks for writable events or stops them; a host stream reports writability whenever it took
    /// back a write it had refused.
    pub(crate) fn set_writable_interest(
        &mut self,
        registry: &Registry,
        token: Token,
        writable: bool,
    ) -> io::Result<()> {
        match self {
            Pipe::Socket(socket) => {
                let interest = if writable { Interest::READABLE | Interest::WRITABLE } else { Interest::READABLE };
                registry.reregister(socket, token, interest)
            }
            Pipe::Host(_) => Ok(()),
        }
    }

    pub(crate) fn close(&mut self, registry: &Registry) {
        match self {
            Pipe::Socket(socket) => {
                let _ = registry.deregister(socket);
                let _ = socket.shutdown(std::net::Shutdown::Both);
            }
            Pipe::Host(pipe) => pipe.close(),
        }
    }

    /// Bytes written that have not left yet: in the kernel's send queue, or not confirmed by the host.
    pub(crate) fn send_queue(&self) -> Option<usize> {
        match self {
            Pipe::Socket(socket) => crate::connection::kernel_send_queue(socket),
            Pipe::Host(pipe) => Some(pipe.unconfirmed()),
        }
    }
}

impl Read for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Pipe::Socket(socket) => socket.read(buffer),
            Pipe::Host(pipe) => pipe.read(buffer),
        }
    }
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Pipe::Socket(socket) => accepted(socket.write(bytes)?, bytes.len()),
            Pipe::Host(pipe) => pipe.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Pipe::Socket(socket) => socket.flush(),
            Pipe::Host(pipe) => pipe.flush(),
        }
    }
}

/// A macOS firewall that swallows a packet makes `send` return without a result: on Intel the count
/// is then the system call's number. How much was taken is unknown, so the connection cannot go on.
fn accepted(written: usize, offered: usize) -> io::Result<usize> {
    if written > offered {
        return Err(io::Error::other(format!("the socket reported {written} of {offered} bytes written")));
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A proxy written as `::ffff:a.b.c.d` gives a mapped local address; the interfaces list plain IPv4.
    #[test]
    fn an_ipv4_mapped_socket_is_not_stranded() {
        let listener = std::net::TcpListener::bind("[::]:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let poll = mio::Poll::new().unwrap();
        let address: SocketAddr = format!("[::ffff:127.0.0.1]:{port}").parse().unwrap();
        let pipe = Pipe::connect(poll.registry(), Token(1), address).unwrap();
        assert!(!pipe.is_stranded(&crate::interface::local_addresses().unwrap()));
        assert!(pipe.is_stranded(&["192.0.2.1".parse().unwrap()]));
    }

    #[test]
    fn a_socket_cannot_take_more_than_it_was_offered() {
        assert_eq!(accepted(0, 153).unwrap(), 0);
        assert_eq!(accepted(152, 153).unwrap(), 152);
        assert_eq!(accepted(153, 153).unwrap(), 153);
        assert_eq!(accepted(154, 153).unwrap_err().kind(), ErrorKind::Other);
        assert_eq!(accepted(0x200_0085, 153).unwrap_err().kind(), ErrorKind::Other);
    }
}
