//! The Modbus TCP application data unit: the MBAP header, the PDU, and the
//! exception response a server answers a request it did not carry out with.

use std::io::Read;

use transport::error::{Result, classify, protocol_error};

/// The Modbus protocol identifier in the MBAP header: always zero.
const PROTOCOL: u16 = 0;
/// The most a PDU may be: Modbus caps an ADU at 260 bytes.
pub const MAX_PDU: usize = 253;
/// The bit an exception response sets on the request's function code.
const EXCEPTION: u8 = 0x80;
/// Exception code 01, *illegal function*: the request is not an allowable
/// action for this server — what a sender not identified or not permitted
/// is answered; the client does not send it again (MODBUS Application
/// Protocol Specification V1.1b3, section 7).
pub const ILLEGAL_FUNCTION: u8 = 0x01;
/// Exception code 03, *illegal data value*: the request's data is not
/// allowable for this server — what content refused is answered; the
/// client does not send it again (section 7).
pub const ILLEGAL_DATA_VALUE: u8 = 0x03;
/// Exception code 06, *server device busy*: the server could not carry the
/// request out now, and the client sends it again later (section 7).
pub const SERVER_DEVICE_BUSY: u8 = 0x06;

/// The MBAP header, ADU less the PDU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub transaction: u16,
    pub unit: u8,
}

/// One application data unit, split.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adu {
    pub header: Header,
    pub pdu: Vec<u8>,
}

/// Frame `pdu` under `header`.
///
/// # Errors
/// A PDU over [`MAX_PDU`] does not fit the length field Modbus gives it.
pub fn frame(header: Header, pdu: &[u8]) -> Result<Vec<u8>> {
    // The length counts the unit and the PDU.
    let [length_high, length_low] = pdu
        .len()
        .checked_add(1)
        .filter(|_| pdu.len() <= MAX_PDU)
        .and_then(|length| u16::try_from(length).ok())
        .ok_or_else(|| protocol_error("a PDU over 253 bytes does not fit a Modbus ADU"))?
        .to_be_bytes();
    let [transaction_high, transaction_low] = header.transaction.to_be_bytes();
    let [protocol_high, protocol_low] = PROTOCOL.to_be_bytes();
    let mbap = [
        transaction_high,
        transaction_low,
        protocol_high,
        protocol_low,
        length_high,
        length_low,
        header.unit,
    ];
    Ok([&mbap[..], pdu].concat())
}

/// The exception response to a request whose function code is `function`.
#[must_use]
pub const fn exception(function: u8, code: u8) -> [u8; 2] {
    [function | EXCEPTION, code]
}

/// The exception code a response PDU carries, where it is one.
#[must_use]
pub fn exception_code(pdu: &[u8]) -> Option<u8> {
    match pdu {
        [function, code, ..] if function & EXCEPTION != 0 => Some(*code),
        _ => None,
    }
}

/// Read one ADU from `reader`, or `None` when the peer closed between ADUs.
///
/// # Errors
/// A connection that closes mid-frame, a protocol identifier that is not
/// Modbus, or a length outside what an ADU may carry.
pub fn read_adu(reader: &mut impl Read) -> Result<Option<Adu>> {
    let mut head = [0u8; 7];
    let first = reader
        .read(&mut head[..1])
        .map_err(|e| classify("reading the MBAP header", &e))?;
    if first == 0 {
        return Ok(None);
    }
    reader
        .read_exact(&mut head[1..])
        .map_err(|e| classify("reading the MBAP header", &e))?;
    let [
        transaction_high,
        transaction_low,
        protocol_high,
        protocol_low,
        high,
        low,
        unit,
    ] = head;
    if u16::from_be_bytes([protocol_high, protocol_low]) != PROTOCOL {
        return Err(protocol_error("a protocol identifier that is not Modbus"));
    }
    // The length counts the unit, then the PDU.
    let Some(length) = usize::from(u16::from_be_bytes([high, low]))
        .checked_sub(1)
        .filter(|&length| length <= MAX_PDU)
    else {
        return Err(protocol_error(
            "a length outside what a Modbus ADU may carry",
        ));
    };
    let mut pdu = vec![0u8; length];
    reader
        .read_exact(&mut pdu)
        .map_err(|e| classify("reading the PDU", &e))?;
    Ok(Some(Adu {
        header: Header {
            transaction: u16::from_be_bytes([transaction_high, transaction_low]),
            unit,
        },
        pdu,
    }))
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn an_adu_round_trips_and_a_bad_one_is_refused() {
        let header = Header {
            transaction: 7,
            unit: 3,
        };
        let framed = frame(header, &[0x03, 0x00, 0x10, 0x00, 0x02]).expect("frame");
        assert_eq!(framed, [0, 7, 0, 0, 0, 6, 3, 0x03, 0x00, 0x10, 0x00, 0x02]);
        let adu = read_adu(&mut framed.as_slice()).expect("adu").expect("one");
        assert_eq!(adu.header, header);
        assert_eq!(adu.pdu, [0x03, 0x00, 0x10, 0x00, 0x02]);
        assert_matches!(read_adu(&mut &[][..]), Ok(None), "closed between");
        assert_matches!(
            read_adu(&mut &[0, 1, 0, 9, 0, 2, 1, 0][..]),
            Err(_),
            "not Modbus"
        );
        assert_matches!(
            read_adu(&mut &[0, 1, 0, 0, 0, 0, 1][..]),
            Err(_),
            "zero length"
        );
        assert_matches!(
            read_adu(&mut &[0, 1, 0, 0, 0, 0xff, 1][..]),
            Err(_),
            "over 253 bytes"
        );
        assert_matches!(read_adu(&mut &[0, 1, 0, 0][..]), Err(_), "closed mid-frame");
        assert_matches!(frame(header, &[0; 254]), Err(_), "too long");
        assert_matches!(frame(header, &[0; MAX_PDU]), Ok(_), "the most");
    }

    #[test]
    fn an_exception_response_sets_the_function_codes_high_bit() {
        assert_eq!(exception(0x10, SERVER_DEVICE_BUSY), [0x90, 0x06]);
        assert_eq!(exception_code(&[0x90, 0x06]), Some(SERVER_DEVICE_BUSY));
        assert_eq!(exception_code(&[0x10, 0x00, 0x01]), None);
        assert_eq!(exception_code(&[]), None);
    }
}
