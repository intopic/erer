#![no_main]
use {
    libfuzzer_sys::fuzz_target,
    statesyn::{
        bhd,
        compare::{Options, compare},
    },
};

fuzz_target!(|bytes: &[u8]| {
    let Ok(capture) = bhd::parse(bytes) else {
        return;
    };
    if let Ok(report) = compare(&capture, &capture, &Options::default()) {
        assert!(!report.different, "{report}");
        let _ = report.to_string();
    }
});
