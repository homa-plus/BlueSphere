//! A virtual connection as the byte stream the protocol's test client drives.

use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use soulshale_protocol::codec::write_varint;
use soulshale_server::VirtualConnection;

/// A virtual connection as a byte stream with uncompressed length-prefixed frames; a read
/// without data for `wait` ends with `TimedOut`, like a socket with a read timeout.
pub struct Mem {
    conn: VirtualConnection,
    /// How long a read waits for a packet.
    pub wait: Duration,
    input: Vec<u8>,
    pos: usize,
    output: Vec<u8>,
}

impl Mem {
    pub fn new(conn: VirtualConnection) -> Self {
        Mem {
            conn,
            wait: Duration::from_secs(20),
            input: Vec::new(),
            pos: 0,
            output: Vec::new(),
        }
    }
}

impl Read for Mem {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.input.len() {
            let deadline = Instant::now() + self.wait;
            let body = loop {
                match self.conn.from_server.try_recv() {
                    Ok(body) => break body,
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => return Ok(0),
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                        if Instant::now() > deadline {
                            return Err(io::ErrorKind::TimedOut.into());
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            };
            self.input.clear();
            self.pos = 0;
            write_varint(&mut self.input, i32::try_from(body.len()).unwrap());
            self.input.extend_from_slice(&body);
        }
        let n = buf.len().min(self.input.len() - self.pos);
        buf[..n].copy_from_slice(&self.input[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl Write for Mem {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.extend_from_slice(buf);
        loop {
            let (mut len, mut shift, mut header, mut complete) = (0usize, 0, 0, false);
            for &b in self.output.iter().take(5) {
                len |= usize::from(b & 0x7F) << shift;
                shift += 7;
                header += 1;
                if b & 0x80 == 0 {
                    complete = true;
                    break;
                }
            }
            if !complete || self.output.len() < header + len {
                return Ok(buf.len());
            }
            let body = self.output[header..header + len].to_vec();
            self.output.drain(..header + len);
            self.conn
                .to_server
                .blocking_send(body)
                .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
