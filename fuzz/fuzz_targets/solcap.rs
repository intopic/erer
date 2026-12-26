#![no_main]
use {
    libfuzzer_sys::fuzz_target,
    statesyn::{
        compare::{Options, compare},
        solcap,
    },
};

fuzz_target!(|bytes: &[u8]| {
    let Ok(capture) = solcap::parse(bytes) else {
        return;
    };
    // What parses must survive writing and reading, and equal itself.
    let again = solcap::parse(&solcap::write(&capture).unwrap()).unwrap();
    for strict in [false, true] {
        let options = Options {
            strict,
            ..Options::default()
        };
        if let Ok(report) = compare(&capture, &capture, &options) {
            assert!(!report.different, "{report}");
        }
        if let Ok(report) = compare(&capture, &again, &options) {
            assert!(report.divergences.iter().all(|d| d.accounts.is_empty()), "{report}");
        }
    }
});
