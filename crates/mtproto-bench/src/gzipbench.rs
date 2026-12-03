//! `gzip_packed` decode micro-benchmark: what unpacking a server answer costs the engine.
//!
//! The payloads are synthesized TL that looks like what the server packs: message lists (text in
//! English and Ukrainian with a skewed word distribution, ids, dates, peers, entities, some photo
//! media with random hashes and file references), a dialogs-like blob (dialogs, top messages, users
//! with random access hashes and stripped thumbnails, chats) of 50 to 500 KB, and a 2 MB
//! difference. Each is packed once, by the build that runs `mtproto-bench gzip`, with its `gzip`
//! (flate2, default level), and every build unpacks those same bytes (`INPUTS_ENV`). Packed by each
//! build's own encoder, the inputs differed between builds: for the 1.2 KB answer one encoder (miniz_oxide
//! or zlib) wrote a fixed-Huffman stream and the other a dynamic one (2026-12-03 review, RUST-ZL-10).
//! Methods:
//!
//! - `gunzip`: the engine's path (`mtproto_core::tl::mtproto::gunzip`: its own gzip header parser, one
//!   inflate call into the declared size plus 258 bytes, then the CRC-32 and size checks);
//! - `inflate`: the raw deflate stream inflated in one call into an exact-size buffer (the floor
//!   for this inflater);
//! - `crc32`: the CRC-32 `gunzip` computes over the output (flate2's `Crc`, crc32fast);
//! - `gzip`: the engine's request compression (`mtproto_core::tl::mtproto::gzip`, default level),
//!   per byte of input.
//!
//! Two cases come after the baseline's six: `small-1k`, a short answer, and `langpack-300k`, string
//! tables that compress about 4x as real language packs and long text do. Each method's heap use is
//! taken from one call with the bench's allocation counter on (allocations, bytes, the most held at
//! once); the timed calls run with it off.
//!
//! `mtproto-bench gzip` runs `gzip-child` processes (one per round and build, alternating builds),
//! each timing every case for `--seconds` of thread CPU time, and prints median (best).

use std::io::BufRead;
use std::path::Path;
use std::process::{Command, Stdio};

use flate2::{Crc, Decompress, FlushDecompress};
use mtproto_engine::mtproto_core::tl::Writer;
use mtproto_engine::mtproto_core::tl::mtproto::{MAX_UNPACKED_SIZE, gunzip, gzip};

use crate::heap::{HeapProbe, HeapUse};
use crate::json::Value;
use crate::usage::{Usage, thread_cpu_seconds};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    /// Skewed towards small indices, as word frequencies are.
    fn skewed(&mut self, n: usize) -> usize {
        let u = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((u * u * u) * n as f64) as usize % n.max(1)
    }

    fn bytes(&mut self, count: usize) -> Vec<u8> {
        (0..count).map(|_| self.next() as u8).collect()
    }
}

const WORDS: &[&str] = &[
    "the",
    "and",
    "to",
    "a",
    "of",
    "in",
    "is",
    "it",
    "you",
    "that",
    "for",
    "on",
    "this",
    "with",
    "be",
    "are",
    "have",
    "not",
    "we",
    "at",
    "can",
    "just",
    "but",
    "so",
    "what",
    "will",
    "my",
    "was",
    "do",
    "if",
    "me",
    "all",
    "about",
    "і",
    "в",
    "не",
    "що",
    "на",
    "я",
    "з",
    "це",
    "так",
    "а",
    "як",
    "ти",
    "але",
    "ми",
    "до",
    "та",
    "вже",
    "бо",
    "привіт",
    "дякую",
    "добре",
    "завтра",
    "сьогодні",
    "зараз",
    "можна",
    "треба",
    "буде",
    "було",
    "дуже",
    "тут",
    "message",
    "photo",
    "video",
    "meeting",
    "tomorrow",
    "today",
    "please",
    "thanks",
    "really",
    "think",
    "know",
    "time",
    "work",
    "home",
    "call",
    "later",
    "morning",
    "evening",
    "weekend",
    "project",
    "release",
    "build",
    "telegram",
    "channel",
    "group",
    "link",
    "https://t.me/",
    "😂",
    "👍",
    "❤️",
    "🔥",
    "ok",
    "yes",
    "no",
    "maybe",
    "новини",
    "україна",
    "київ",
    "львів",
    "робота",
    "проєкт",
    "зустріч",
    "дзвінок",
    "повідомлення",
    "фото",
    "відео",
    "канал",
    "група",
    "посилання",
    "оновлення",
    "версія",
    "тест",
    "збірка",
    "питання",
    "відповідь",
    "everyone",
    "something",
    "anything",
    "because",
    "people",
    "should",
    "would",
    "could",
    "there",
    "their",
    "update",
    "version",
    "test",
    "question",
    "answer",
    "problem",
    "issue",
    "fixed",
    "works",
    "broken",
];

fn text(rng: &mut Rng, words: usize) -> String {
    let mut out = String::new();
    for index in 0..words {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(WORDS[rng.skewed(WORDS.len())]);
    }
    out
}

const VECTOR: u32 = 0x1cb5c415;

fn peer(writer: &mut Writer, rng: &mut Rng, users: u64) {
    match rng.below(10) {
        0..=6 => writer.write_u32(0x59511722),
        7 => writer.write_u32(0x36c6019a),
        _ => writer.write_u32(0xa2a5371e),
    }
    writer.write_i64(100_000_000 + rng.below(users) as i64);
}

fn message(writer: &mut Writer, rng: &mut Rng, id: i32, date: i32, users: u64) {
    let media = rng.below(5) == 0;
    let entities = rng.below(4) == 0;
    writer.write_u32(0x94345242);
    writer.write_i32(0x100 | if media { 0x200 } else { 0 } | if entities { 0x80 } else { 0 });
    writer.write_i32(0);
    writer.write_i32(id);
    peer(writer, rng, users);
    peer(writer, rng, users);
    writer.write_i32(date);
    let words = 3 + rng.skewed(40);
    writer.write_bytes(text(rng, words).as_bytes());
    if media {
        // messageMediaPhoto { photo { id access_hash file_reference date sizes dc_id } }
        writer.write_u32(0x695150d7);
        writer.write_i32(1);
        writer.write_u32(0xfb197a65);
        writer.write_i32(0);
        writer.write_i64(rng.next() as i64);
        writer.write_i64(rng.next() as i64);
        writer.write_bytes(&rng.bytes(29));
        writer.write_i32(date - rng.below(1000) as i32);
        writer.write_u32(VECTOR);
        writer.write_i32(3);
        for (kind, side) in [(b"s", 90), (b"m", 320), (b"x", 800)] {
            writer.write_u32(0x75c78e60);
            writer.write_bytes(kind);
            writer.write_i32(side);
            writer.write_i32(side * 3 / 4);
            writer.write_i32(side * side / 10 + rng.below(5000) as i32);
        }
        writer.write_i32(2 + rng.below(4) as i32);
    }
    if entities {
        writer.write_u32(VECTOR);
        let count = 1 + rng.below(3) as i32;
        writer.write_i32(count);
        for _ in 0..count {
            writer.write_u32(0x6ed02538);
            writer.write_i32(rng.below(40) as i32);
            writer.write_i32(1 + rng.below(30) as i32);
        }
    }
}

fn user(writer: &mut Writer, rng: &mut Rng, id: i64) {
    writer.write_u32(0x4b46c37e);
    writer.write_i32(0x7f | 0x20 | 0x10);
    writer.write_i32(0);
    writer.write_i64(id);
    writer.write_i64(rng.next() as i64);
    writer.write_bytes(text(rng, 1).as_bytes());
    writer.write_bytes(text(rng, 1).as_bytes());
    writer.write_bytes(format!("user{}", rng.below(1_000_000)).as_bytes());
    // userProfilePhoto { photo_id stripped_thumb dc_id }
    writer.write_u32(0x82d1f706);
    writer.write_i32(2);
    writer.write_i64(rng.next() as i64);
    let thumb = 24 + rng.below(16) as usize;
    writer.write_bytes(&rng.bytes(thumb));
    writer.write_i32(2);
    // userStatusOffline { was_online }
    writer.write_u32(0x008c703f);
    writer.write_i32(1_764_000_000 + rng.below(1_000_000) as i32);
}

fn chat(writer: &mut Writer, rng: &mut Rng, id: i64) {
    writer.write_u32(0xfe685355);
    writer.write_i32(0x2000 | 0x40);
    writer.write_i32(0);
    writer.write_i64(id);
    writer.write_i64(rng.next() as i64);
    let words = 1 + rng.below(4) as usize;
    writer.write_bytes(text(rng, words).as_bytes());
    writer.write_bytes(format!("channel{}", rng.below(1_000_000)).as_bytes());
    writer.write_u32(0x1c6e1c11);
    writer.write_i32(0);
    writer.write_i64(rng.next() as i64);
    writer.write_bytes(&rng.bytes(24));
    writer.write_i32(4);
    writer.write_i32(1_600_000_000 + rng.below(100_000_000) as i32);
    writer.write_i32(rng.below(200_000) as i32);
}

fn dialog(writer: &mut Writer, rng: &mut Rng, top: i32, users: u64) {
    writer.write_u32(0xd58a08c6);
    writer.write_i32(0);
    peer(writer, rng, users);
    writer.write_i32(top);
    writer.write_i32(top - rng.below(3) as i32);
    writer.write_i32(top - rng.below(5) as i32);
    writer.write_i32(rng.skewed(50) as i32);
    writer.write_i32(0);
    writer.write_i32(0);
    // peerNotifySettings
    writer.write_u32(0x99622c0c);
    writer.write_i32(if rng.below(3) == 0 { 4 } else { 0 });
    if rng.below(3) == 0 {
        writer.write_i32(i32::MAX);
    }
}

/// `messages.messages`-like: `count` messages, their senders and a few chats.
fn messages(seed: u64, count: usize) -> Vec<u8> {
    let mut rng = Rng(seed);
    let users = (count / 5).max(3) as u64;
    let mut writer = Writer::new();
    writer.write_u32(0x8c718e87);
    writer.write_u32(VECTOR);
    writer.write_i32(count as i32);
    let mut id = 1_500_000;
    let mut date = 1_764_500_000;
    for _ in 0..count {
        id -= 1 + rng.below(3) as i32;
        date -= rng.below(600) as i32;
        message(&mut writer, &mut rng, id, date, users);
    }
    writer.write_u32(VECTOR);
    writer.write_i32(3);
    for index in 0..3 {
        chat(&mut writer, &mut rng, 1_000_000_000 + index);
    }
    writer.write_u32(VECTOR);
    writer.write_i32(users as i32);
    for index in 0..users {
        user(&mut writer, &mut rng, 100_000_000 + index as i64);
    }
    writer.into_inner()
}

/// `messages.dialogs`-like, about `target` bytes: dialogs, their top messages, users and chats.
fn dialogs(seed: u64, target: usize) -> Vec<u8> {
    let mut rng = Rng(seed);
    // A dialog with its top message, a user and a share of a chat is about 450 bytes.
    let count = (target / 450).max(1);
    let users = count as u64;
    let mut sections = [Writer::new(), Writer::new(), Writer::new(), Writer::new()];
    let mut date = 1_764_500_000;
    for index in 0..count {
        let top = 1_000 + rng.below(2_000_000) as i32;
        date -= rng.below(3600) as i32;
        dialog(&mut sections[0], &mut rng, top, users);
        message(&mut sections[1], &mut rng, top, date, users);
        user(&mut sections[2], &mut rng, 100_000_000 + index as i64);
        if index % 4 == 0 {
            chat(&mut sections[3], &mut rng, 1_000_000_000 + index as i64);
        }
    }
    let mut writer = Writer::new();
    writer.write_u32(0x15ba6c40);
    for (section, items) in sections.iter().zip([count, count, count, count.div_ceil(4)]) {
        writer.write_u32(VECTOR);
        writer.write_i32(items as i32);
        writer.write_raw(section.as_slice());
    }
    writer.into_inner()
}

/// `langPackDifference`-like, about `target` bytes: string keys sharing prefixes with English text
/// values, some with placeholders and plural forms. Compresses about 4x.
fn langpack(seed: u64, target: usize) -> Vec<u8> {
    const SECTIONS: &[&str] = &[
        "lng_settings_",
        "lng_profile_",
        "lng_chat_",
        "lng_media_",
        "lng_call_",
        "lng_channel_",
        "lng_group_",
        "lng_privacy_",
        "lng_notification_",
        "lng_story_",
        "lng_premium_",
        "lng_payments_",
        "lng_bot_",
    ];
    let mut rng = Rng(seed);
    let mut strings = Writer::new();
    let mut count = 0;
    while strings.as_slice().len() < target {
        let section = SECTIONS[rng.skewed(SECTIONS.len())];
        let key_words = 1 + rng.below(2) as usize;
        let key = format!("{section}{}_{count}", text(&mut rng, key_words).replace(' ', "_"));
        let value_words = 2 + rng.skewed(24);
        let mut value = text(&mut rng, value_words);
        if rng.below(4) == 0 {
            value.push_str(" {count}");
        }
        if rng.below(6) == 0 {
            // langPackStringPluralized: one, other
            strings.write_u32(0x6c47ac9f);
            strings.write_i32(0x2 | 0x10);
            strings.write_bytes(key.as_bytes());
            strings.write_bytes(value.as_bytes());
            strings.write_bytes(format!("{value}s").as_bytes());
        } else {
            strings.write_u32(0xcad181f6);
            strings.write_bytes(key.as_bytes());
            strings.write_bytes(value.as_bytes());
        }
        count += 1;
    }
    let mut writer = Writer::new();
    writer.write_u32(0xf385c1f6);
    writer.write_bytes(b"uk");
    writer.write_i32(0);
    writer.write_i32(31_337);
    writer.write_u32(VECTOR);
    writer.write_i32(count);
    writer.write_raw(strings.as_slice());
    writer.into_inner()
}

pub struct Case {
    pub name: &'static str,
    pub raw: Vec<u8>,
    pub packed: Vec<u8>,
}

/// Where `run` puts the packed cases for its `gzip-child` processes: a directory with one
/// `<case>.gz` per case, packed once by the orchestrating build. A child reads its inputs from there,
/// so every build decodes the same streams; a child built before this existed ignores the variable
/// and packs its own (as all did until 2026-12-03).
const INPUTS_ENV: &str = "MTPROTO_BENCH_GZIP_INPUTS";

fn payloads() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("messages-20", messages(11, 20)),
        ("messages-100", messages(12, 100)),
        ("dialogs-50k", dialogs(13, 50 * 1024)),
        ("dialogs-200k", dialogs(14, 200 * 1024)),
        ("dialogs-500k", dialogs(15, 500 * 1024)),
        ("difference-2m", dialogs(16, 2 * 1024 * 1024)),
        ("small-1k", messages(17, 4)),
        ("langpack-300k", langpack(18, 300 * 1024)),
    ]
}

/// The cases, packed by this build's `gzip`.
pub fn cases() -> Vec<Case> {
    payloads().into_iter().map(|(name, raw)| Case { name, packed: gzip(&raw), raw }).collect()
}

/// The cases with the streams in `inputs` (`INPUTS_ENV`) where there is one, else packed here.
fn cases_from(inputs: Option<&Path>) -> Vec<Case> {
    payloads()
        .into_iter()
        .map(|(name, raw)| {
            let shared = inputs.and_then(|dir| std::fs::read(dir.join(format!("{name}.gz"))).ok());
            Case { name, packed: shared.unwrap_or_else(|| gzip(&raw)), raw }
        })
        .collect()
}

/// The raw deflate stream inside a gzip member written by flate2 (10-byte header, no name or
/// extra field, 8-byte trailer), inflated in one call into an exact-size buffer.
fn inflate_raw(packed: &[u8], size: usize) -> Vec<u8> {
    let mut output = Vec::with_capacity(size);
    let mut inflater = Decompress::new(false);
    inflater.decompress_vec(&packed[10..packed.len() - 8], &mut output, FlushDecompress::Finish).expect("inflate");
    output
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = Crc::new();
    crc.update(data);
    crc.sum()
}

/// The heap use of one call (the allocation counter on), then the call timed for at least `seconds` of
/// thread CPU time with the counter off.
fn time(seconds: f64, mut call: impl FnMut()) -> (u64, f64, u64, HeapUse) {
    call();
    crate::heap::start_counting();
    let probe = HeapProbe::start();
    call();
    let heap = probe.finish();
    crate::heap::stop_counting();
    for _ in 0..3 {
        call();
    }
    let usage_before = Usage::current();
    let started = thread_cpu_seconds();
    let mut calls = 0u64;
    loop {
        for _ in 0..8 {
            call();
        }
        calls += 8;
        if thread_cpu_seconds() - started >= seconds {
            break;
        }
    }
    let spent = thread_cpu_seconds() - started;
    let instructions =
        Usage::current().zip(usage_before).map(|(after, before)| after.since(&before).instructions).unwrap_or(0);
    (calls, spent, instructions, heap)
}

/// `gzip-child --seconds S`: one JSON line per case and method.
pub fn child(arguments: &[String]) {
    let mut seconds = 0.4;
    let mut iter = arguments.iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--seconds" => seconds = iter.next().and_then(|v| v.parse().ok()).expect("seconds"),
            other => panic!("unknown argument {other}"),
        }
    }
    let inputs = std::env::var_os(INPUTS_ENV).map(std::path::PathBuf::from);
    for case in cases_from(inputs.as_deref()) {
        let unpacked = gunzip(&case.packed, MAX_UNPACKED_SIZE).expect("gunzip");
        assert!(unpacked == case.raw, "{}: gunzip does not give back the payload", case.name);
        assert!(inflate_raw(&case.packed, case.raw.len()) == case.raw, "{}: raw inflate differs", case.name);
        let methods: [Method<'_>; 4] = [
            ("gunzip", Box::new(|| drop(std::hint::black_box(gunzip(&case.packed, MAX_UNPACKED_SIZE))))),
            ("inflate", Box::new(|| drop(std::hint::black_box(inflate_raw(&case.packed, case.raw.len()))))),
            (
                "crc32",
                Box::new(|| {
                    std::hint::black_box(crc32(&case.raw));
                }),
            ),
            ("gzip", Box::new(|| drop(std::hint::black_box(gzip(&case.raw))))),
        ];
        for (method, call) in methods {
            let (calls, spent, instructions, heap) = time(seconds, call);
            println!(
                "{}",
                Value::Object(vec![
                    ("case".into(), Value::String(case.name.into())),
                    ("method".into(), Value::String(method.into())),
                    ("raw".into(), Value::Number(case.raw.len() as f64)),
                    ("packed".into(), Value::Number(case.packed.len() as f64)),
                    ("calls".into(), Value::Number(calls as f64)),
                    ("cpu".into(), Value::Number(spent)),
                    ("instructions".into(), Value::Number(instructions as f64)),
                    ("allocations".into(), Value::Number(heap.allocations as f64)),
                    ("allocated".into(), Value::Number(heap.allocated as f64)),
                    ("peak".into(), Value::Number(heap.peak as f64)),
                ])
                .to_json()
            );
        }
    }
}

/// A named way to unpack one case.
type Method<'a> = (&'static str, Box<dyn FnMut() + 'a>);

struct Sample {
    case: String,
    method: String,
    client: String,
    raw: f64,
    packed: f64,
    micros: f64,
    instructions_per_byte: f64,
    allocations: f64,
    allocated: f64,
    peak: f64,
}

/// `gzip [--rounds N] [--seconds S] [--client LABEL=PATH]... [--out PREFIX]`.
pub fn run(arguments: &[String], own_path: &str) {
    let mut rounds = 5usize;
    let mut seconds = 0.4;
    let mut clients: Vec<(String, String)> = Vec::new();
    let mut out: Option<String> = None;
    let mut iter = arguments.iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--rounds" => rounds = iter.next().and_then(|v| v.parse().ok()).expect("rounds"),
            "--seconds" => seconds = iter.next().and_then(|v| v.parse().ok()).expect("seconds"),
            "--client" => {
                let spec = iter.next().expect("--client LABEL=PATH");
                let (label, path) = spec.split_once('=').expect("--client LABEL=PATH");
                clients.push((label.to_string(), path.to_string()));
            }
            "--out" => out = iter.next().cloned(),
            other => panic!("unknown argument {other}"),
        }
    }
    if clients.is_empty() {
        clients.push(("rust".into(), own_path.to_string()));
    }
    let inputs = std::env::temp_dir().join(format!("mtproto-bench-gzip-{}", std::process::id()));
    std::fs::create_dir_all(&inputs).expect("gzip inputs directory");
    for case in cases() {
        std::fs::write(inputs.join(format!("{}.gz", case.name)), &case.packed).expect("gzip input");
    }
    eprintln!("gzip inputs packed once by {own_path}, shared with every build through {INPUTS_ENV}");
    let mut samples: Vec<Sample> = Vec::new();
    for round in 0..rounds {
        let mut order: Vec<&(String, String)> = clients.iter().collect();
        if round % 2 == 1 {
            order.reverse();
        }
        for (label, path) in order {
            eprintln!("gzip round {} — {label}", round + 1);
            let mut child = Command::new(path)
                .args(["gzip-child", "--seconds", &seconds.to_string()])
                .env(INPUTS_ENV, &inputs)
                .stdout(Stdio::piped())
                .spawn()
                .expect("gzip-child");
            let stdout = child.stdout.take().expect("stdout");
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                let Some(value) = crate::json::parse(&line) else {
                    continue;
                };
                let number = |key: &str| value.get(key).and_then(Value::as_f64).unwrap_or(f64::NAN);
                let raw = number("raw");
                samples.push(Sample {
                    case: value.get("case").and_then(Value::as_str).unwrap_or_default().to_string(),
                    method: value.get("method").and_then(Value::as_str).unwrap_or_default().to_string(),
                    client: label.clone(),
                    raw,
                    packed: number("packed"),
                    micros: number("cpu") / number("calls") * 1e6,
                    instructions_per_byte: number("instructions") / number("calls") / raw,
                    allocations: number("allocations"),
                    allocated: number("allocated"),
                    peak: number("peak"),
                });
            }
            let status = child.wait().expect("gzip-child");
            assert!(status.success(), "gzip-child failed: {status}");
        }
    }
    let _ = std::fs::remove_dir_all(&inputs);
    let table = summary(&samples, rounds);
    println!("{table}");
    if let Some(path) = out {
        std::fs::write(format!("{path}.md"), &table).expect("write markdown");
    }
}

fn summary(samples: &[Sample], rounds: usize) -> String {
    let median = |mut values: Vec<f64>| -> f64 {
        values.sort_by(f64::total_cmp);
        let middle = values.len() / 2;
        if values.is_empty() {
            f64::NAN
        } else if values.len().is_multiple_of(2) {
            (values[middle - 1] + values[middle]) / 2.0
        } else {
            values[middle]
        }
    };
    let mut out = format!(
        "gzip_packed decode (and `gzip`: request compression), {rounds} rounds: thread CPU µs per call and MB/s of unpacked (raw) bytes, median (best); instructions per raw byte, median; heap use of one call: allocations, KB allocated, peak KB held at once.\n\n| Payload | Raw KB | Packed KB | Ratio | Method | Build | µs/call | MB/s | Instr/byte | Allocs | Alloc KB | Peak KB |\n|---|---|---|---|---|---|---|---|---|---|---|---|\n"
    );
    let mut keys: Vec<(String, String, String)> = Vec::new();
    for sample in samples {
        let key = (sample.case.clone(), sample.method.clone(), sample.client.clone());
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    for (case, method, client) in keys {
        let rows: Vec<&Sample> =
            samples.iter().filter(|s| s.case == case && s.method == method && s.client == client).collect();
        let raw = rows[0].raw;
        let packed = rows[0].packed;
        let micros: Vec<f64> = rows.iter().map(|s| s.micros).collect();
        let best = micros.iter().copied().fold(f64::INFINITY, f64::min);
        let med = median(micros.clone());
        out.push_str(&format!(
            "| {case} | {:.1} | {:.1} | {:.2} | {method} | {client} | {:.1} ({:.1}) | {:.0} ({:.0}) | {:.2} | {:.0} | {:.1} | {:.1} |\n",
            raw / 1024.0,
            packed / 1024.0,
            raw / packed,
            med,
            best,
            raw / med,
            raw / best,
            median(rows.iter().map(|s| s.instructions_per_byte).collect()),
            median(rows.iter().map(|s| s.allocations).collect()),
            median(rows.iter().map(|s| s.allocated).collect()) / 1024.0,
            median(rows.iter().map(|s| s.peak).collect()) / 1024.0,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_are_the_sizes_they_claim_and_unpack_to_themselves() {
        for case in cases() {
            let target = match case.name {
                "dialogs-50k" => 50 * 1024,
                "dialogs-200k" => 200 * 1024,
                "dialogs-500k" => 500 * 1024,
                "difference-2m" => 2 * 1024 * 1024,
                "small-1k" => 1024,
                "langpack-300k" => 300 * 1024,
                _ => case.raw.len(),
            };
            let size = case.raw.len() as f64;
            assert!(size > target as f64 * 0.7 && size < target as f64 * 1.4, "{}: {} bytes", case.name, size);
            // Text, ids and peers compress; hashes, file references and thumbnails do not. String
            // tables compress about 4x; a 1 KB answer hardly at all.
            let ratio = size / case.packed.len() as f64;
            let (low, high) = match case.name {
                "langpack-300k" => (3.0, 6.0),
                "small-1k" => (1.2, 6.0),
                _ => (1.5, 6.0),
            };
            assert!(ratio > low && ratio < high, "{}: ratio {ratio}", case.name);
            assert_eq!(gunzip(&case.packed, MAX_UNPACKED_SIZE).unwrap(), case.raw);
            assert_eq!(inflate_raw(&case.packed, case.raw.len()), case.raw);
            assert_eq!(
                crc32(&case.raw),
                u32::from_le_bytes(case.packed[case.packed.len() - 8..][..4].try_into().unwrap())
            );
        }
    }
}
