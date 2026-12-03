//! `gzip_packed` unpacking at its edges, for whichever inflater flate2 is built with (Apple's system
//! zlib in the apps, miniz_oxide or zlib-rs when the workspace is built with another feature): every
//! block type and header shape unpacks exactly into one allocation; truncated, corrupted and
//! lying streams fail without handing back a prefix, never exceed their limit, and the gzip path agrees
//! case by case with the streaming decoder the engine used before (kept below as `reference`).

use std::io::{Read, Write};

use flate2::{Compression, Crc, GzBuilder};
use mtproto_core::tl::TlError;
use mtproto_core::tl::mtproto::{MAX_UNPACKED_SIZE, gunzip, gunzip_within, gzip};

/// The engine's gunzip before the one-shot unpacker: flate2's streaming `GzDecoder` read in 16 KB
/// chunks, bounded by the trailer's declared size. The gzip path must agree with it on every input.
fn reference(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let declared = u32::from_le_bytes(data.get(data.len().saturating_sub(4)..)?.try_into().ok()?) as usize;
    let (mut reader, limit): (Box<dyn Read>, usize) = if is_gzip(data) {
        if declared > limit {
            return None;
        }
        (Box::new(flate2::read::GzDecoder::new(data)), declared)
    } else {
        (Box::new(flate2::read::ZlibDecoder::new(data)), limit)
    };
    let mut output = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let read = reader.read(&mut chunk).ok()?;
        if read == 0 {
            return Some(output);
        }
        if output.len() + read > limit {
            return None;
        }
        output.extend_from_slice(&chunk[..read]);
    }
}

fn is_gzip(data: &[u8]) -> bool {
    data.len() >= 18 && data[0] == 0x1f && data[1] == 0x8b
}

/// Our result on a gzip member (or what is left of one), checked against `reference`. Shorter
/// inputs take the zlib path, which must refuse them.
fn agree(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    if !is_gzip(data) {
        assert!(gunzip(data, limit).is_err(), "{} bytes of a gzip member are not a zlib stream", data.len());
        return None;
    }
    let ours = gunzip(data, limit);
    if let Ok(output) = &ours {
        assert!(output.len() <= limit, "{} bytes over a limit of {limit}", output.len());
    }
    let ours = ours.ok();
    assert_eq!(
        ours,
        reference(data, limit),
        "differs from the streaming decoder on {:02x?}",
        &data[..data.len().min(64)]
    );
    ours
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Zeros (long matches), text (dynamic Huffman with short matches) or random bytes (stored blocks).
fn payload(kind: usize, size: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed | 1);
    let words: [&[u8]; 8] = [
        b"the ",
        b"message ",
        b"channel ",
        b"\xd0\xbf\xd1\x80\xd0\xb8 ",
        b"42 ",
        b"\x00\x00\x00\x01",
        b"photo ",
        b"user ",
    ];
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        match kind {
            0 => out.push(0),
            1 => out.extend_from_slice(words[rng.below(words.len())]),
            _ => out.push(rng.next() as u8),
        }
    }
    out.truncate(size);
    out
}

fn gzip_level(data: &[u8], level: u32) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Compression::new(level));
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn zlib_level(data: &[u8], level: u32) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), Compression::new(level));
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// A gzip member around a raw deflate stream (`body`), with the trailer of `raw`.
fn member(flags: u8, fields: &[u8], body: &[u8], raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, flags, 1, 2, 3, 4, 0, 3];
    out.extend_from_slice(fields);
    out.extend_from_slice(body);
    let mut crc = Crc::new();
    crc.update(raw);
    out.extend_from_slice(&crc.sum().to_le_bytes());
    out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    out
}

/// The raw deflate stream inside a gzip member flate2 wrote (10-byte header, no optional fields).
fn deflate_body(packed: &[u8]) -> &[u8] {
    &packed[10..packed.len() - 8]
}

#[test]
fn valid_streams_of_every_shape_unpack_exactly_into_one_allocation() {
    let sizes = [0, 1, 2, 100, 255, 256, 4095, 4096, 32767, 32768, 32769, 65536, 100_000, 300_000];
    for (index, size) in sizes.into_iter().enumerate() {
        for kind in 0..3 {
            let raw = payload(kind, size, index as u64 * 3 + kind as u64);
            for level in [0, 1, 6, 9] {
                let packed = gzip_level(&raw, level);
                let unpacked = gunzip(&packed, MAX_UNPACKED_SIZE).unwrap_or_else(|error| {
                    panic!("size {size} kind {kind} level {level}: {error}");
                });
                assert!(unpacked == raw, "size {size} kind {kind} level {level}");
                // One allocation: the declared size and 258 bytes of room for zlib's fast decoding loop.
                assert_eq!(unpacked.capacity(), raw.len() + 258, "an honest stream gets one allocation");
                assert_eq!(agree(&packed, MAX_UNPACKED_SIZE).as_deref(), Some(raw.as_slice()));
                assert_eq!(gunzip(&packed, raw.len()).map(|v| v.len()).ok(), Some(raw.len()), "the limit is inclusive");
                if size > 0 {
                    assert!(gunzip(&packed, raw.len() - 1).is_err(), "one byte over the limit is refused");
                }
            }
            let packed = gzip(&raw);
            assert!(gunzip(&packed, MAX_UNPACKED_SIZE).unwrap() == raw, "the engine's own gzip round trips");
        }
    }
}

#[test]
fn an_empty_payload_unpacks_within_a_zero_budget() {
    let packed = gzip(&[]);
    assert_eq!(gunzip(&packed, 0).unwrap(), Vec::<u8>::new());
    let mut budget = 0;
    assert_eq!(gunzip_within(&packed, &mut budget).unwrap(), Vec::<u8>::new());
    assert_eq!(budget, 0);
}

#[test]
fn the_engines_gzip_writes_a_standard_member() {
    let raw = payload(1, 5000, 7);
    let packed = gzip(&raw);
    assert_eq!(&packed[..10], &[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff], "flate2's default gzip header");
    let mut unpacked = Vec::new();
    flate2::read::MultiGzDecoder::new(packed.as_slice()).read_to_end(&mut unpacked).unwrap();
    assert!(unpacked == raw);
    assert!(packed.len() < raw.len() / 2, "default level compresses text: {}", packed.len());
}

#[test]
fn optional_header_fields_are_parsed_as_flate2_parses_them() {
    let raw = payload(1, 3000, 11);
    let plain = gzip_level(&raw, 6);
    let body = deflate_body(&plain);
    let built = GzBuilder::new()
        .filename("history.tl")
        .comment("from the server")
        .extra(vec![1, 2, 3, 4, 5])
        .mtime(1_764_000_000)
        .operating_system(3)
        .write(Vec::new(), Compression::default());
    let built = {
        let mut encoder = built;
        encoder.write_all(&raw).unwrap();
        encoder.finish().unwrap()
    };
    assert_eq!(agree(&built, 1 << 20).as_deref(), Some(raw.as_slice()), "FEXTRA, FNAME, FCOMMENT");

    // FHCRC: the low 16 bits of the CRC-32 of every header byte before it.
    let mut header = vec![0x1f, 0x8b, 8, 0x02 | 0x08, 0, 0, 0, 0, 0, 0xff];
    header.extend_from_slice(b"name\0");
    let mut crc = Crc::new();
    crc.update(&header);
    let header_crc = (crc.sum() as u16).to_le_bytes();
    let good = member(0x02 | 0x08, &[b"name\0".as_slice(), &header_crc].concat(), body, &raw);
    let mut good_fixed = good.clone();
    good_fixed[4..10].copy_from_slice(&[0, 0, 0, 0, 0, 0xff]);
    assert_eq!(agree(&good_fixed, 1 << 20).as_deref(), Some(raw.as_slice()), "a right header CRC");
    let mut bad = good_fixed.clone();
    bad[15] ^= 1;
    assert_eq!(agree(&bad, 1 << 20), None, "a wrong header CRC");

    for flags in [0x20, 0x40, 0x80] {
        assert_eq!(agree(&member(flags, &[], body, &raw), 1 << 20), None, "reserved flag {flags:#x}");
    }
    let mut method = member(0, &[], body, &raw);
    method[2] = 7;
    assert_eq!(agree(&method, 1 << 20), None, "a compression method other than deflate");

    let longest = vec![b'n'; 65535];
    let fields = [longest.as_slice(), b"\0"].concat();
    assert_eq!(
        agree(&member(0x08, &fields, body, &raw), 1 << 20).as_deref(),
        Some(raw.as_slice()),
        "a 65535-byte name"
    );
    let too_long = [vec![b'n'; 65536].as_slice(), b"\0"].concat();
    assert_eq!(agree(&member(0x08, &too_long, body, &raw), 1 << 20), None, "a 65536-byte name");
    let comment = [vec![b'c'; 70000].as_slice(), b"\0"].concat();
    assert_eq!(agree(&member(0x10, &comment, body, &raw), 1 << 20), None, "a 70000-byte comment");
    assert_eq!(agree(&member(0x08, b"unterminated", &[], &[]), 1 << 20), None, "a name that never ends");
    let extra = [65535u16.to_le_bytes().as_slice(), &vec![9u8; 65535]].concat();
    assert_eq!(
        agree(&member(0x04, &extra, body, &raw), 1 << 20).as_deref(),
        Some(raw.as_slice()),
        "a 64 KB extra field"
    );
    let short_extra = [100u16.to_le_bytes().as_slice(), &[1, 2, 3]].concat();
    assert_eq!(agree(&member(0x04, &short_extra, &[], &[]), 1 << 20), None, "an extra field past the end");
}

#[test]
fn a_truncated_member_fails_at_every_length() {
    for (kind, level) in [(1, 6), (2, 0), (0, 9), (1, 1)] {
        let raw = payload(kind, 3000, kind as u64 + 40);
        let packed = gzip_level(&raw, level);
        for cut in 0..packed.len() {
            assert_eq!(agree(&packed[..cut], 1 << 20), None, "kind {kind} level {level} cut at {cut}");
        }
    }
}

#[test]
fn every_single_bit_flip_fails_or_unpacks_the_original() {
    let raw = payload(1, 1200, 99);
    let packed = gzip_level(&raw, 6);
    let mut accepted = 0;
    for byte in 0..packed.len() {
        for bit in 0..8 {
            let mut flipped = packed.clone();
            flipped[byte] ^= 1 << bit;
            if let Some(output) = agree(&flipped, 1 << 20) {
                assert!(output == raw, "byte {byte} bit {bit} unpacked to something else");
                accepted += 1;
            }
        }
    }
    // MTIME, XFL and OS are not checked (6 bytes); the deflate data, CRC and size are.
    assert!(accepted <= 48 + 16, "{accepted} flips accepted");
}

/// Deflate bits: values LSB first, Huffman codes MSB first (RFC 1951 §3.1.1).
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    used: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for bit in 0..count {
            if self.used.is_multiple_of(8) {
                self.out.push(0);
            }
            let last = self.out.len() - 1;
            self.out[last] |= (((value >> bit) & 1) as u8) << (self.used % 8);
            self.used += 1;
        }
    }

    fn code(&mut self, code: u32, count: u32) {
        for bit in (0..count).rev() {
            self.put((code >> bit) & 1, 1);
        }
    }

    /// A fixed-Huffman literal or length symbol (RFC 1951 §3.2.6).
    fn symbol(&mut self, symbol: u32) {
        match symbol {
            0..=143 => self.code(0x30 + symbol, 8),
            144..=255 => self.code(0x190 + symbol - 144, 9),
            256..=279 => self.code(symbol - 256, 7),
            _ => self.code(0xc0 + symbol - 280, 8),
        }
    }
}

/// One final fixed-Huffman block: `a`, then a 3-byte match at `distance` (codes 0-3: distances 1-4).
fn fixed_block(distance_code: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.put(1, 1);
    bits.put(1, 2);
    bits.symbol(u32::from(b'a'));
    bits.symbol(257);
    bits.code(distance_code, 5);
    bits.symbol(256);
    bits.out
}

#[test]
fn corrupt_deflate_blocks_fail() {
    assert_eq!(
        agree(&member(0, &[], &fixed_block(0), b"aaaa"), 1 << 20).as_deref(),
        Some(b"aaaa".as_slice()),
        "a match at distance 1"
    );
    let raw = b"abcabcabc".to_vec();
    let cases: [(&str, Vec<u8>); 6] = [
        ("reserved block type 3", vec![0x07, 0x00]),
        (
            "stored block whose length check is wrong",
            vec![0x01, 0x09, 0x00, 0xf6, 0xfe, b'a', b'b', b'c', b'a', b'b', b'c', b'a', b'b', b'c'],
        ),
        ("stored block longer than the input", vec![0x01, 0x09, 0x00, 0xf6, 0xff, b'a', b'b']),
        ("distance too far back", fixed_block(3)),
        ("no final block", vec![0x00, 0x09, 0x00, 0xf6, 0xff, b'a', b'b', b'c', b'a', b'b', b'c', b'a', b'b', b'c']),
        ("empty deflate stream", vec![]),
    ];
    for (name, body) in cases {
        assert_eq!(agree(&member(0, &[], &body, &raw), 1 << 20), None, "{name}");
    }
    let stored = vec![0x01, 0x09, 0x00, 0xf6, 0xff, b'a', b'b', b'c', b'a', b'b', b'c', b'a', b'b', b'c'];
    assert_eq!(agree(&member(0, &[], &stored, &raw), 1 << 20), Some(raw), "the same stored block, well formed");
}

#[test]
fn trailers_that_lie_fail_and_cut_the_output_at_the_declared_size() {
    let raw = payload(1, 50_000, 5);
    let packed = gzip_level(&raw, 6);
    let end = packed.len();
    for (name, crc_xor, size) in [
        ("wrong CRC", 1u32, raw.len() as u32),
        ("size one too small", 0, raw.len() as u32 - 1),
        ("size one too large", 0, raw.len() as u32 + 1),
        ("size zero", 0, 0),
        ("size a quarter", 0, raw.len() as u32 / 4),
    ] {
        let mut lying = packed.clone();
        let crc = u32::from_le_bytes(lying[end - 8..end - 4].try_into().unwrap()) ^ crc_xor;
        lying[end - 8..end - 4].copy_from_slice(&crc.to_le_bytes());
        lying[end - 4..].copy_from_slice(&size.to_le_bytes());
        assert_eq!(agree(&lying, 1 << 20), None, "{name}");
        let mut budget = 1 << 20;
        assert!(gunzip_within(&lying, &mut budget).is_err());
        let charged = (1 << 20) - budget;
        assert!(charged >= lying.len(), "{name}: a failure is charged at least its input ({charged})");
        assert!(charged <= (size as usize).max(lying.len()), "{name}: nothing past the declared size ({charged})");
    }
}

#[test]
fn only_the_first_member_is_unpacked() {
    let first = payload(1, 1000, 1);
    let second = payload(1, 3000, 2);
    let mut concatenated = gzip_level(&first, 6);
    concatenated.extend_from_slice(&gzip_level(&second, 6));
    assert_eq!(agree(&concatenated, 1 << 20).as_deref(), Some(first.as_slice()), "the last member declares more");
    let mut reversed = gzip_level(&second, 6);
    reversed.extend_from_slice(&gzip_level(&first, 6));
    assert_eq!(agree(&reversed, 1 << 20), None, "the last member declares less than the first holds");
    let mut padded = gzip_level(&first, 6);
    padded.extend_from_slice(&[0, 0, 0, 0, 0xe8, 0x03, 0, 0]);
    assert_eq!(agree(&padded, 1 << 20).as_deref(), Some(first.as_slice()), "trailing bytes are ignored");
}

#[test]
fn random_input_never_panics_and_stays_within_its_limit() {
    let mut rng = Rng(0x5eed);
    let raw = payload(1, 4000, 3);
    let packed = gzip_level(&raw, 6);
    for case in 0..4000 {
        let mut data = match case % 4 {
            0 => (0..rng.below(400)).map(|_| rng.next() as u8).collect::<Vec<u8>>(),
            1 => [
                &[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff][..],
                &(0..rng.below(400)).map(|_| rng.next() as u8).collect::<Vec<u8>>(),
            ]
            .concat(),
            2 => [&[0x78, 0x9c][..], &(0..rng.below(400)).map(|_| rng.next() as u8).collect::<Vec<u8>>()].concat(),
            _ => {
                let mut mutated = packed.clone();
                for _ in 0..1 + rng.below(6) {
                    let at = rng.below(mutated.len());
                    mutated[at] = rng.next() as u8;
                }
                mutated
            }
        };
        if case % 7 == 0 && data.len() >= 4 {
            let end = data.len();
            data[end - 4..].copy_from_slice(&(rng.below(1 << 16) as u32).to_le_bytes());
        }
        let limit = [0, 100, 4000, 1 << 20][rng.below(4)];
        if is_gzip(&data) {
            agree(&data, limit);
        } else if let Ok(output) = gunzip(&data, limit) {
            assert!(output.len() <= limit);
        }
    }
}

#[test]
fn zlib_streams_unpack_and_truncated_or_corrupt_ones_fail() {
    for (kind, size) in [(1, 0), (1, 3000), (0, 200_000), (2, 70_000)] {
        let raw = payload(kind, size, 77 + size as u64);
        let packed = zlib_level(&raw, 6);
        let unpacked = gunzip(&packed, 1 << 20).unwrap();
        assert!(unpacked == raw, "kind {kind} size {size}");
        assert_eq!(gunzip(&packed, raw.len()).map(|v| v.len()).ok(), Some(raw.len()), "the limit is inclusive");
        if size > 0 {
            assert!(matches!(gunzip(&packed, raw.len() - 1), Err(TlError::Gzip(_))), "one byte over the limit");
        }
        for cut in
            (0..packed.len()).step_by((packed.len() / 300).max(1)).chain(packed.len().saturating_sub(5)..packed.len())
        {
            assert!(
                gunzip(&packed[..cut], 1 << 20).is_err(),
                "kind {kind} size {size}: a stream cut at {cut} of {}",
                packed.len()
            );
        }
        let mut adler = packed.clone();
        let last = adler.len() - 1;
        adler[last] ^= 0x40;
        assert!(gunzip(&adler, 1 << 20).is_err(), "a wrong Adler-32");
    }
}
