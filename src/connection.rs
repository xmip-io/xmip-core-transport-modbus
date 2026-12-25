//! The server's side of one Modbus TCP connection: requests in turn, each
//! answered, and kept open between them.

use std::io::Write;
use std::net::{SocketAddr, TcpStream};

use transport::answer::Answer;
use transport::deadline::Within;
use transport::error::{Result, classify};
use transport::serving::{Open, Turn};
use transport::{Acknowledgement, Arrived, Refusal, Verdict};

use crate::adu::{
    Header, ILLEGAL_DATA_VALUE, ILLEGAL_FUNCTION, SERVER_DEVICE_BUSY, exception, frame, read_adu,
};

/// One request as it arrived, not yet answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// `modbus://peer/unit/1?transaction=7`.
    pub origin_uri: String,
    pub header: Header,
    pub pdu: Vec<u8>,
}

/// The server's side of one connection: requests in turn, each answered,
/// each read within its turn.
#[derive(Debug)]
pub struct Connection {
    stream: Within,
    peer: SocketAddr,
}

impl Connection {
    /// A connection a client opened from `peer`.
    #[must_use]
    pub const fn new(stream: Within, peer: SocketAddr) -> Self {
        Self { stream, peer }
    }

    /// The client the connection is from.
    #[must_use]
    pub const fn peer(&self) -> SocketAddr {
        self.peer
    }

    /// The next request, or `None` when the client closed the connection.
    ///
    /// # Errors
    /// A malformed ADU, or a connection that broke mid-frame.
    pub fn next_request(&mut self) -> Result<Option<Request>> {
        let Some(adu) = read_adu(&mut self.stream)? else {
            return Ok(None);
        };
        Ok(Some(Request {
            origin_uri: format!(
                "modbus://{}/unit/{}?transaction={}",
                self.peer, adu.header.unit, adu.header.transaction
            ),
            header: adu.header,
            pdu: adu.pdu,
        }))
    }

    /// The next write as a Stream whose verdict answers it: its write echo
    /// on accepted; the exception *illegal function* or *illegal
    /// data value* on refused, which the client does not send again; the
    /// exception *server device busy* on failed, so the client sends it
    /// again; let go without a verdict, the
    /// connection is shut ([`Answer`]). `None` when the client closed.
    ///
    /// # Errors
    /// As [`Connection::next_request`], or the connection could not be
    /// held for the answer.
    pub fn next_arrival(&mut self) -> Result<Option<Arrived>> {
        loop {
            match self.turn()? {
                Turn::Taken(arrival) | Turn::Last(arrival) => return Ok(Some(arrival)),
                Turn::Closed => return Ok(None),
                Turn::Nothing => {}
            }
        }
    }

    /// Take one write. Read requests need an application with register data
    /// using `next_request` and `respond`, never an invented success.
    ///
    /// # Errors
    /// A broken connection or unreadable request.
    pub fn turn(&mut self) -> Result<Turn<Arrived>> {
        let Some(request) = self.next_request()? else {
            return Ok(Turn::Closed);
        };
        let echo = match write_echo(&request.pdu) {
            Ok(echo) => echo,
            Err(response) => {
                self.respond(request.header, &response)?;
                return Ok(Turn::Nothing);
            }
        };
        let held = Answer::held(self.stream.socket())?;
        let Request {
            origin_uri,
            header,
            pdu,
        } = request;
        let function = pdu.first().copied().unwrap_or_default();
        let acknowledgement = Acknowledgement::deferred(move |verdict| {
            let answer: &[u8] = match verdict {
                Verdict::Accepted => &echo,
                Verdict::Refused(Refusal::Unidentified | Refusal::Forbidden) => {
                    &exception(function, ILLEGAL_FUNCTION)
                }
                Verdict::Refused(Refusal::Unacceptable) => &exception(function, ILLEGAL_DATA_VALUE),
                Verdict::Failed => &exception(function, SERVER_DEVICE_BUSY),
            };
            held.with(|stream| write_response(stream, header, answer))
        });
        Ok(Turn::Taken(
            Arrived::whole(origin_uri, pdu, acknowledgement).observing_peer(self.peer),
        ))
    }

    /// Answer a request under its own transaction and unit.
    ///
    /// # Errors
    /// Where the peer went away before the answer, or the PDU does not fit.
    pub fn respond(&mut self, header: Header, pdu: &[u8]) -> Result<()> {
        write_response(&mut self.stream, header, pdu)
    }
}

impl Open for Connection {
    fn socket(&self) -> &TcpStream {
        self.stream.socket()
    }
}

fn write_echo(pdu: &[u8]) -> std::result::Result<[u8; 5], [u8; 2]> {
    let function = pdu.first().copied().unwrap_or_default();
    let invalid = exception(function, ILLEGAL_DATA_VALUE);
    let Some((head, rest)) = pdu.split_first_chunk::<5>() else {
        return Err(invalid);
    };
    let [_, _, _, high, low] = *head;
    let value = u16::from_be_bytes([high, low]);
    let valid = match function {
        5 => rest.is_empty() && matches!(value, 0 | 0xff00),
        6 => rest.is_empty(),
        15 | 16 => {
            let Some((&count, data)) = rest.split_first() else {
                return Err(invalid);
            };
            let expected = if function == 15 && (1..=1968).contains(&value) {
                value.div_ceil(8)
            } else if function == 16 && (1..=123).contains(&value) {
                value.checked_mul(2).ok_or(invalid)?
            } else {
                return Err(invalid);
            };
            u16::from(count) == expected && data.len() == usize::from(count)
        }
        _ => return Err(exception(function, ILLEGAL_FUNCTION)),
    };
    valid.then_some(*head).ok_or(invalid)
}

fn write_response(stream: &mut impl Write, header: Header, pdu: &[u8]) -> Result<()> {
    stream
        .write_all(&frame(header, pdu)?)
        .map_err(|e| classify("writing the response", &e))?;
    stream
        .flush()
        .map_err(|e| classify("flushing the response", &e))
}
