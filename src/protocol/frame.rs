use std::time::Duration;

/// Abstract byte-stream transport for Sigma USB-Serial devices (19200 8N1 raw).
/// Implemented by `PosixSerialPort` for real devices and by in-memory mocks for tests.
pub trait SerialTransport {
    fn write_all(&mut self, data: &[u8]) -> Result<(), String>;
    fn read_exact_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<(), String>;
    fn flush_input(&mut self) -> Result<(), String>;
}

/// Build a Sigma XOR-framed request packet:
/// `[0x02, len_hi, len_lo, payload..., xor(packet[1..len-1])]`.
pub fn build_request(payload: &[u8]) -> Result<Vec<u8>, String> {
    if payload.len() > u16::MAX as usize {
        return Err(format!("Payload too large for Sigma frame: {} bytes", payload.len()));
    }
    let len = payload.len() as u16;
    let mut frame = Vec::with_capacity(payload.len() + 4);
    frame.push(0x02);
    frame.push((len >> 8) as u8);
    frame.push((len & 0xFF) as u8);
    frame.extend_from_slice(payload);
    let checksum = xor_checksum(&frame[1..]);
    frame.push(checksum);
    Ok(frame)
}

/// Compute the 1-byte XOR checksum over `bytes`.
/// Note: Sigma frames exclude byte 0 (header/STX) and the trailing checksum byte itself.
pub fn xor_checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, &b| acc ^ b)
}

/// Validate the trailing XOR checksum of a received Sigma response frame.
/// Mirrors `Rox70Decoder.isValidCheckSum` / `Rox100Decoder.isValidCheckSum`:
/// `XOR(frame[1 .. frame.len() - 1]) == frame[frame.len() - 1]`.
pub fn is_valid_checksum(frame: &[u8]) -> bool {
    if frame.len() < 4 {
        return false;
    }
    let expected = *frame.last().unwrap();
    let computed = xor_checksum(&frame[1..frame.len() - 1]);
    computed == expected
}

/// Discard whatever the device is still sending, e.g. for a request that was interrupted.
/// Waits until the line is quiet, because a flush only drops bytes that already arrived.
pub fn drain<T: SerialTransport + ?Sized>(transport: &mut T) {
    const QUIET: Duration = Duration::from_millis(300);
    const MAX_BYTES: usize = 16 * 1024; // several times the largest packet
    for _ in 0..MAX_BYTES {
        if transport.read_exact_timeout(&mut [0], QUIET).is_err() {
            break;
        }
    }
}

/// Send a Sigma request and read an exact-length response, verifying its XOR checksum.
pub fn exchange<T: SerialTransport + ?Sized>(
    transport: &mut T,
    payload: &[u8],
    expected_rx_len: usize,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let req = build_request(payload)?;
    transport.flush_input()?;
    transport.write_all(&req)?;
    let mut rx = vec![0u8; expected_rx_len];
    transport.read_exact_timeout(&mut rx, timeout)?;
    if !is_valid_checksum(&rx) {
        return Err(format!(
            "Checksum mismatch on response for cmd 0x{:02X} (received {} bytes, got 0x{:02X}, expected 0x{:02X})",
            payload.first().copied().unwrap_or(0),
            rx.len(),
            rx.last().copied().unwrap_or(0),
            xor_checksum(&rx[1..rx.len().saturating_sub(1)])
        ));
    }
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_datacenter_commands() {
        // Verified directly from SIGMA DataCenter.app ActionScript constants
        assert_eq!(build_request(&[17]).unwrap(), vec![2, 0, 1, 17, 16]);
        assert_eq!(build_request(&[133]).unwrap(), vec![2, 0, 1, 133, 132]);
        assert_eq!(build_request(&[64]).unwrap(), vec![2, 0, 1, 64, 65]);
        assert_eq!(build_request(&[41, 1]).unwrap(), vec![2, 0, 2, 41, 1, 42]);
        assert_eq!(build_request(&[41, 2]).unwrap(), vec![2, 0, 2, 41, 2, 41]);
        assert_eq!(build_request(&[41, 3]).unwrap(), vec![2, 0, 2, 41, 3, 40]);
        assert_eq!(build_request(&[73, 255, 255]).unwrap(), vec![2, 0, 3, 73, 255, 255, 74]);
        assert_eq!(build_request(&[156]).unwrap(), vec![2, 0, 1, 156, 157]);
        assert_eq!(build_request(&[148]).unwrap(), vec![2, 0, 1, 148, 149]);
        assert_eq!(build_request(&[158]).unwrap(), vec![2, 0, 1, 158, 159]);
    }

    #[test]
    fn checksum_validation_matches_rox_decoder() {
        let mut pkt = vec![0x40, 0x00, 0x02, 0x05, 0x00, 0x00];
        pkt[5] = xor_checksum(&pkt[1..5]);
        assert!(is_valid_checksum(&pkt));
        pkt[3] ^= 1;
        assert!(!is_valid_checksum(&pkt));
    }
}
