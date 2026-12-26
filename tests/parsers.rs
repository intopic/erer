//! Malformed input must give an error, never a panic or a wrong success.

mod common;

use {
    common::*,
    statesyn::{
        bhd,
        compare::{Options, compare},
        model::{Bank, Capture, Slot},
        solcap,
    },
    std::collections::BTreeMap,
};

fn sample() -> Capture {
    let mut rng = Rng(7);
    let slots = (0..3u64).map(|n| {
        let writes = (0..6).map(|i| write(i, rng.key(), rng.state())).collect();
        let slot = Slot {
            bank: Bank::default(),
            writes,
        };
        (n + 10, slot)
    });
    let mut capture = Capture {
        slots: slots.collect::<BTreeMap<_, _>>(),
    };
    seal(&mut capture, &World::new());
    capture
}

fn mutate(bytes: &mut Vec<u8>, rng: &mut Rng) {
    for _ in 0..1 + rng.below(4) {
        if bytes.is_empty() {
            return;
        }
        let at = rng.below(bytes.len());
        match rng.below(6) {
            0 => bytes[at] = rng.next() as u8,
            1 => bytes[at] ^= 1 << rng.below(8),
            2 => bytes.truncate(at),
            3 => bytes.insert(at, rng.next() as u8),
            4 => {
                let end = (at + rng.below(64)).min(bytes.len());
                bytes.drain(at..end);
            }
            _ => {
                let value = [0, 1, u32::MAX, u32::MAX - 11, 12][rng.below(5)];
                let at = at & !3;
                if let Some(word) = bytes.get_mut(at..at + 4) {
                    word.copy_from_slice(&value.to_le_bytes());
                }
            }
        }
    }
}

/// Parses mutated input and compares whatever still parses.
fn no_panics(original: &[u8], seed: u64, parse: impl Fn(&[u8]) -> Option<Capture>) {
    let reference = sample();
    let mut rng = Rng(seed);
    let mut parsed = 0;
    for _ in 0..100_000 {
        let mut bytes = original.to_vec();
        mutate(&mut bytes, &mut rng);
        if let Some(capture) = parse(&bytes) {
            parsed += 1;
            if let Ok(report) = compare(&reference, &capture, &Options::default()) {
                let _ = report.to_string();
            }
            if let Ok(report) = compare(&capture, &capture, &Options::default()) {
                assert!(!report.different, "a capture differs from itself: {report}");
            }
        }
    }
    assert!(
        parsed > 100,
        "mutations are too destructive: {parsed} parsed"
    );
}

#[test]
fn mutated_solcap_never_panics() {
    let bytes = solcap::write(&sample()).unwrap();
    no_panics(&bytes, 11, |b| solcap::parse(b).ok());
}

#[test]
fn mutated_json_never_panics() {
    no_panics(&to_json(&sample()), 12, |b| bhd::parse(b).ok());
}

#[test]
fn every_solcap_truncation_inside_a_block_is_an_error() {
    let bytes = solcap::write(&sample()).unwrap();
    let mut ends = vec![];
    let mut at = 0;
    while at < bytes.len() {
        at += u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        ends.push(at);
    }
    for len in 0..bytes.len() {
        let result = solcap::parse(&bytes[..len]);
        // Cuts between blocks are valid files once the two headers are there.
        assert_eq!(result.is_ok(), ends[1..].contains(&len), "length {len}");
    }
}

#[test]
fn a_huge_account_length_is_an_error() {
    let capture = sample();
    let key = capture.slots[&10].writes[0].key;
    let mut bytes = solcap::write(&capture).unwrap();
    let at = bytes.windows(32).position(|w| w == key).unwrap() + 32 + 44;
    bytes[at..at + 8].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(solcap::parse(&bytes).is_err());
}

#[test]
fn a_slot_recorded_twice_is_an_error() {
    let bytes = solcap::write(&sample()).unwrap();
    let headers = 28 + 20;
    let twice = [&bytes[..], &bytes[headers..]].concat();
    assert!(
        solcap::parse(&twice)
            .unwrap_err()
            .to_string()
            .contains("twice")
    );
}

#[test]
fn bank_hash_details_without_accounts_is_an_error() {
    let hash = bs58::encode([1; 32]).into_string();
    let text = format!(
        r#"{{"version":"x","account_data_encoding":"base64",
            "bank_hash_details":[{{"slot":5,"bank_hash":"{hash}"}}]}}"#
    );
    let error = bhd::parse(text.as_bytes()).unwrap_err().to_string();
    assert!(
        error.contains("slot 5") && error.contains("accounts"),
        "{error}"
    );
    assert!(bhd::parse(b"{}").is_err());
    assert!(bhd::parse(b"").is_err());
}
