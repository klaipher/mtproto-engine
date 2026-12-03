use super::TransportError;
use super::buffer::InputBuffer;
use super::codec::{FrameDecoder, Framing, Incoming, MAX_INBOUND_FRAME_LEN, encode_frame};
use super::obfuscation::obfuscated_init;
use super::proxy_secret::ProxySecret;
use super::tls::{TlsRecordReader, TlsRecordWriter, client_hello, verify_server_hello};
use crate::crypto::{AesCtr, SecureRandom};

#[derive(Debug, Clone)]
pub struct TransportConfig {
    pub framing: Framing,
    pub dc_id: i16,
    pub secret: Option<ProxySecret>,
    pub unix_time: i32,
}

impl TransportConfig {
    pub fn effective_framing(&self) -> Framing {
        match &self.secret {
            Some(secret) if secret.use_random_padding() => Framing::PaddedIntermediate,
            _ => self.framing,
        }
    }
}

enum TlsState {
    Disabled,
    WaitingForServerHello { client_random: [u8; 32], secret: [u8; 16] },
    Established,
}

impl Drop for TlsState {
    fn drop(&mut self) {
        if let TlsState::WaitingForServerHello { client_random, secret } = self {
            zeroize::Zeroize::zeroize(client_random);
            zeroize::Zeroize::zeroize(secret);
        }
    }
}

pub struct TransportStream {
    decoder: FrameDecoder,
    encryptor: AesCtr,
    decryptor: AesCtr,
    pending_header: Option<[u8; 64]>,
    tls: TlsState,
    tls_writer: Option<TlsRecordWriter>,
    tls_reader: Option<TlsRecordReader>,
    raw_input: InputBuffer,
    decrypted_input: InputBuffer,
    queued_frames: Vec<u8>,
    outgoing: Vec<u8>,
    scratch: Vec<u8>,
    framing: Framing,
}

impl TransportStream {
    pub fn new(config: &TransportConfig, rng: &mut impl SecureRandom) -> Self {
        let framing = config.effective_framing();
        let emulate_tls = config.secret.as_ref().is_some_and(ProxySecret::emulate_tls);
        let proxy_key = config.secret.as_ref().map(ProxySecret::proxy_key);
        let init = obfuscated_init(framing, config.dc_id, proxy_key.as_ref(), emulate_tls, rng);
        let mut outgoing = Vec::new();
        let tls = if emulate_tls {
            let secret = config.secret.as_ref().expect("tls requires a secret");
            let key = secret.proxy_key();
            let hello = client_hello(secret.domain().unwrap_or_default(), &key, config.unix_time, rng);
            let client_random: [u8; 32] = hello[11..43].try_into().expect("32");
            outgoing.extend_from_slice(&hello);
            TlsState::WaitingForServerHello { client_random, secret: key }
        } else {
            TlsState::Disabled
        };
        Self {
            decoder: FrameDecoder::with_max_len(framing, MAX_INBOUND_FRAME_LEN),
            encryptor: init.encryptor,
            decryptor: init.decryptor,
            pending_header: Some(init.header),
            tls_writer: emulate_tls.then(TlsRecordWriter::new),
            tls_reader: emulate_tls.then(TlsRecordReader::new),
            tls,
            raw_input: InputBuffer::new(),
            decrypted_input: InputBuffer::new(),
            queued_frames: Vec::new(),
            outgoing,
            scratch: Vec::new(),
            framing,
        }
    }

    pub fn framing(&self) -> Framing {
        self.framing
    }

    pub fn is_ready(&self) -> bool {
        !matches!(self.tls, TlsState::WaitingForServerHello { .. })
    }

    pub fn send_packet(&mut self, payload: &[u8], quick_ack: bool, rng: &mut impl SecureRandom) {
        let start = self.queued_frames.len();
        encode_frame(self.framing, payload, quick_ack, rng, &mut self.queued_frames);
        let _ = start;
        if self.is_ready() {
            self.flush_frames();
        }
    }

    fn flush_frames(&mut self) {
        if self.queued_frames.is_empty() {
            return;
        }
        let mut frames = core::mem::take(&mut self.queued_frames);
        self.encryptor.apply(&mut frames);
        let header = self.pending_header.take();
        match &mut self.tls_writer {
            Some(writer) => {
                let mut chunk = Vec::with_capacity(frames.len() + 64);
                if let Some(header) = header {
                    chunk.extend_from_slice(&header);
                }
                chunk.extend_from_slice(&frames);
                writer.write(&chunk, &mut self.outgoing);
            }
            None => {
                if let Some(header) = header {
                    self.outgoing.extend_from_slice(&header);
                }
                // Nothing waiting: the encrypted frames become the output as they are, and the
                // emptied output buffer queues the next frames.
                if self.outgoing.is_empty() {
                    core::mem::swap(&mut self.outgoing, &mut frames);
                } else {
                    self.outgoing.extend_from_slice(&frames);
                }
            }
        }
        frames.clear();
        self.queued_frames = frames;
    }

    pub fn has_outgoing(&self) -> bool {
        !self.outgoing.is_empty()
    }

    pub fn take_outgoing(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.outgoing)
    }

    /// Hands the pending output over by swapping buffers with `empty`, which must be empty: the caller
    /// gets the output without a copy and the transport keeps `empty`'s capacity for the next.
    pub fn swap_outgoing(&mut self, empty: &mut Vec<u8>) {
        debug_assert!(empty.is_empty());
        empty.clear();
        core::mem::swap(&mut self.outgoing, empty);
    }

    pub fn outgoing(&self) -> &[u8] {
        &self.outgoing
    }

    pub fn consume_outgoing(&mut self, count: usize) {
        self.outgoing.drain(..count);
    }

    pub fn receive(&mut self, data: &[u8]) -> Result<(), TransportError> {
        match &self.tls {
            TlsState::Disabled => {
                let decryptor = &mut self.decryptor;
                self.decrypted_input.extend_transformed(data, |bytes| decryptor.apply(bytes));
                Ok(())
            }
            TlsState::WaitingForServerHello { client_random, secret } => {
                self.raw_input.extend(data);
                let (client_random, secret) = (*client_random, *secret);
                if verify_server_hello(&mut self.raw_input, &client_random, &secret)? {
                    self.tls = TlsState::Established;
                    self.flush_frames();
                    self.drain_tls_records()?;
                }
                Ok(())
            }
            TlsState::Established => {
                self.raw_input.extend(data);
                self.drain_tls_records()
            }
        }
    }

    fn drain_tls_records(&mut self) -> Result<(), TransportError> {
        let reader = self.tls_reader.as_mut().expect("tls reader");
        self.scratch.clear();
        while reader.read(&mut self.raw_input, &mut self.scratch)? {}
        if !self.scratch.is_empty() {
            self.decryptor.apply(&mut self.scratch);
            self.decrypted_input.extend(&self.scratch);
            self.scratch.clear();
        }
        Ok(())
    }

    pub fn next_incoming(&mut self) -> Result<Option<Incoming>, TransportError> {
        self.decoder.decode(&mut self.decrypted_input)
    }

    pub fn buffered_input_len(&self) -> usize {
        self.decrypted_input.len() + self.raw_input.len()
    }

    pub fn pending_frame_len(&self) -> Option<usize> {
        self.decoder.pending_frame_len(&self.decrypted_input)
    }

    pub fn pending_frame_head(&self) -> Option<(usize, &[u8])> {
        let (header, payload) = self.decoder.pending_frame(&self.decrypted_input)?;
        let data = self.decrypted_input.as_slice();
        if data.len() < header {
            return None;
        }
        let available = &data[header..data.len().min(header + payload)];
        Some((payload, available))
    }

    pub fn shrink_buffers(&mut self) {
        self.raw_input.shrink_if_idle(16 * 1024);
        self.decrypted_input.shrink_if_idle(16 * 1024);
        if self.scratch.capacity() > 64 * 1024 {
            self.scratch = Vec::new();
        }
        if self.outgoing.is_empty() && self.outgoing.capacity() > 64 * 1024 {
            self.outgoing = Vec::new();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::XorShiftRandom;
    use crate::transport::obfuscation::accept_obfuscated_header;
    use crate::transport::tls::{server_hello_for_tests, verify_client_hello_for_tests};

    fn encrypted_payload(seed: u8, blocks: usize) -> Vec<u8> {
        let mut payload = vec![seed; 8];
        payload.extend(vec![seed.wrapping_add(1); 16 + blocks * 16]);
        payload
    }

    fn server_roundtrip(config: TransportConfig) {
        let mut rng = XorShiftRandom::new(42);
        let mut client = TransportStream::new(&config, &mut rng);
        let first = encrypted_payload(1, 2);
        let second = encrypted_payload(2, 200);
        client.send_packet(&first, false, &mut rng);
        client.send_packet(&second, true, &mut rng);

        let mut wire = client.take_outgoing();
        let emulate_tls = config.secret.as_ref().is_some_and(ProxySecret::emulate_tls);
        let key = config.secret.as_ref().map(ProxySecret::proxy_key);
        if emulate_tls {
            assert_eq!(wire.len(), 5 + usize::from(u16::from_be_bytes([wire[3], wire[4]])));
            assert!(wire.len() >= super::super::tls::MIN_CLIENT_HELLO_LEN);
            assert_eq!(verify_client_hello_for_tests(&wire, key.as_ref().unwrap()), Some(config.unix_time));
            assert!(!client.is_ready());
            let response = server_hello_for_tests(&wire, key.as_ref().unwrap(), &mut rng);
            for chunk in response.chunks(7) {
                client.receive(chunk).unwrap();
            }
            assert!(client.is_ready());
            wire = client.take_outgoing();
            assert_eq!(&wire[..6], b"\x14\x03\x03\x00\x01\x01");
            let mut records = InputBuffer::new();
            records.extend(&wire[6..]);
            let mut reader = TlsRecordReader::new();
            let mut unwrapped = Vec::new();
            while reader.read(&mut records, &mut unwrapped).unwrap() {}
            wire = unwrapped;
        }

        let header: [u8; 64] = wire[..64].try_into().unwrap();
        let mut server = accept_obfuscated_header(&header, key.as_ref()).expect("header");
        assert_eq!(server.framing, config.effective_framing());
        assert_eq!(server.dc_id, config.dc_id);
        let mut rest = wire[64..].to_vec();
        server.decryptor.apply(&mut rest);
        let decoder = FrameDecoder::new(server.framing);
        let mut input = InputBuffer::new();
        input.extend(&rest);
        assert_eq!(decoder.decode_client_frame(&mut input).unwrap(), Some((first.clone(), false)));
        assert_eq!(decoder.decode_client_frame(&mut input).unwrap(), Some((second.clone(), true)));

        let mut reply = Vec::new();
        encode_frame(server.framing, &second, false, &mut rng, &mut reply);
        let mut quick_ack = Vec::new();
        match server.framing {
            Framing::Abridged => quick_ack.extend_from_slice(&0x8000_1234u32.to_be_bytes()),
            _ => quick_ack.extend_from_slice(&0x8000_1234u32.to_le_bytes()),
        }
        reply.extend_from_slice(&quick_ack);
        server.encryptor.apply(&mut reply);
        let reply = if emulate_tls {
            let mut writer = TlsRecordWriter::new();
            let mut out = Vec::new();
            writer.write(&reply, &mut out);
            out[6..].to_vec()
        } else {
            reply
        };
        for chunk in reply.chunks(5) {
            client.receive(chunk).unwrap();
        }
        assert_eq!(client.next_incoming().unwrap(), Some(Incoming::Packet(second)));
        assert_eq!(client.next_incoming().unwrap(), Some(Incoming::QuickAck(0x1234)));
        assert_eq!(client.next_incoming().unwrap(), None);
    }

    #[test]
    fn inbound_frames_above_four_mib_are_rejected_from_the_header() {
        for framing in [Framing::Abridged, Framing::Intermediate, Framing::PaddedIntermediate] {
            let config = TransportConfig { framing, dc_id: 2, secret: None, unix_time: 0 };
            let mut rng = XorShiftRandom::new(7);
            let mut client = TransportStream::new(&config, &mut rng);
            client.send_packet(&encrypted_payload(1, 1), false, &mut rng);
            let header: [u8; 64] = client.take_outgoing()[..64].try_into().unwrap();
            let mut server = accept_obfuscated_header(&header, None).expect("header");
            let frame_header = |len: usize| -> Vec<u8> {
                match framing {
                    Framing::Abridged => {
                        let words = (len / 4) as u32;
                        let mut out = vec![0x7f];
                        out.extend_from_slice(&words.to_le_bytes()[..3]);
                        out
                    }
                    _ => (len as u32).to_le_bytes().to_vec(),
                }
            };
            let mut accepted = frame_header(MAX_INBOUND_FRAME_LEN - MAX_INBOUND_FRAME_LEN % 16);
            server.encryptor.apply(&mut accepted);
            client.receive(&accepted).unwrap();
            assert_eq!(client.next_incoming().unwrap(), None);

            let mut client = TransportStream::new(&config, &mut rng);
            client.send_packet(&encrypted_payload(1, 1), false, &mut rng);
            let header: [u8; 64] = client.take_outgoing()[..64].try_into().unwrap();
            let mut server = accept_obfuscated_header(&header, None).expect("header");
            let mut oversized = frame_header(MAX_INBOUND_FRAME_LEN + 16);
            server.encryptor.apply(&mut oversized);
            client.receive(&oversized).unwrap();
            assert!(client.next_incoming().is_err(), "{framing:?}");
        }
    }

    /// Output taken packet by packet (`take_outgoing` and `swap_outgoing`, so the encrypted frames move
    /// into an empty output buffer without a copy) and output taken after several packets give the
    /// server the same frames in order; input received in pieces of any size decodes to the same packets.
    #[test]
    fn output_taken_per_packet_or_at_once_and_input_in_pieces_carry_the_same_frames() {
        for framing in [Framing::Abridged, Framing::Intermediate, Framing::PaddedIntermediate] {
            let config = TransportConfig { framing, dc_id: 2, secret: None, unix_time: 0 };
            let payloads: Vec<Vec<u8>> =
                (0..6u8).map(|seed| encrypted_payload(seed + 1, 1 + seed as usize * 37)).collect();
            let mut wires = Vec::new();
            for per_packet in [false, true] {
                let mut rng = XorShiftRandom::new(9);
                let mut client = TransportStream::new(&config, &mut rng);
                let mut wire = Vec::new();
                let mut spare = Vec::with_capacity(4096);
                for (index, payload) in payloads.iter().enumerate() {
                    client.send_packet(payload, index % 2 == 1, &mut rng);
                    if per_packet {
                        if index % 2 == 0 {
                            wire.extend_from_slice(&client.take_outgoing());
                        } else {
                            client.swap_outgoing(&mut spare);
                            wire.extend_from_slice(&spare);
                            spare.clear();
                        }
                        assert!(!client.has_outgoing());
                    }
                }
                wire.extend_from_slice(&client.take_outgoing());
                wires.push(wire);
            }
            assert_eq!(wires[0], wires[1], "{framing:?}: the same bytes either way");
            let wire = &wires[0];
            let header: [u8; 64] = wire[..64].try_into().unwrap();
            let mut server = accept_obfuscated_header(&header, None).expect("header");
            let mut rest = wire[64..].to_vec();
            server.decryptor.apply(&mut rest);
            let decoder = FrameDecoder::new(server.framing);
            let mut input = InputBuffer::new();
            input.extend(&rest);
            for (index, payload) in payloads.iter().enumerate() {
                assert_eq!(decoder.decode_client_frame(&mut input).unwrap(), Some((payload.clone(), index % 2 == 1)));
            }
            let mut rng = XorShiftRandom::new(10);
            let mut reply = Vec::new();
            for payload in &payloads {
                encode_frame(server.framing, payload, false, &mut rng, &mut reply);
            }
            server.encryptor.apply(&mut reply);
            let mut client_rng = XorShiftRandom::new(9);
            let mut client = TransportStream::new(&config, &mut client_rng);
            let mut received = Vec::new();
            for (index, chunk) in reply.chunks(1 + reply.len() / 7).enumerate() {
                let (a, b) = chunk.split_at(chunk.len().min(index));
                client.receive(a).unwrap();
                client.receive(b).unwrap();
                while let Some(incoming) = client.next_incoming().unwrap() {
                    received.push(incoming);
                }
            }
            let expected: Vec<Incoming> = payloads.iter().cloned().map(Incoming::Packet).collect();
            assert_eq!(received, expected, "{framing:?}");
        }
    }

    #[test]
    fn plain_obfuscated_abridged() {
        server_roundtrip(TransportConfig { framing: Framing::Abridged, dc_id: 2, secret: None, unix_time: 0 });
    }

    #[test]
    fn plain_obfuscated_intermediate_media_dc() {
        server_roundtrip(TransportConfig { framing: Framing::Intermediate, dc_id: -4, secret: None, unix_time: 0 });
    }

    #[test]
    fn mtproxy_simple_secret() {
        server_roundtrip(TransportConfig {
            framing: Framing::Abridged,
            dc_id: 10002,
            secret: Some(ProxySecret::from_link("00112233445566778899aabbccddeeff", false).unwrap()),
            unix_time: 0,
        });
    }

    #[test]
    fn mtproxy_padded_secret() {
        server_roundtrip(TransportConfig {
            framing: Framing::Abridged,
            dc_id: 5,
            secret: Some(ProxySecret::from_link("dd00112233445566778899aabbccddeeff", false).unwrap()),
            unix_time: 0,
        });
    }

    #[test]
    fn mtproxy_fake_tls_secret() {
        let mut raw = vec![0xee];
        raw.extend_from_slice(&[0x31; 16]);
        raw.extend_from_slice(b"telegram.org");
        server_roundtrip(TransportConfig {
            framing: Framing::Abridged,
            dc_id: 1,
            secret: Some(ProxySecret::from_binary(&raw, false).unwrap()),
            unix_time: 1_727_000_000,
        });
    }
}
