//! Calls a client's `sol_compat` library for each fixture of a set.

use {
    crate::{Failure, fixtures},
    libloading::{Library, Symbol},
    prost::Message,
    std::path::Path,
};

/// Any fixture, with its input and output left encoded.
#[derive(Clone, PartialEq, Message)]
pub struct RawFixture {
    #[prost(bytes = "vec", tag = "2")]
    pub input: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    pub output: Vec<u8>,
}

type Execute = unsafe extern "C" fn(*mut u8, *mut u64, *mut u8, u64) -> i32;

const LOG_ERRORS_ONLY: i32 = 5;
const OUTPUT_BYTES: usize = 64 << 20;

/// Writes `<fixture>.out` (encoded effects) for each fixture that the client
/// accepts, and `<fixture>.solcap` for blocks. A client with a planted fault
/// also leaves `<fixture>.truth`, its log of what the fault did.
///
/// If the client stops the process, running the same command again goes on
/// after the fixture that stopped it: `progress-<shard>` counts the fixtures
/// that were started.
pub fn run(
    client: &str,
    library: &str,
    set: &str,
    fixture_dir: &str,
    out: &str,
    shard: &str,
) -> Result<(), Failure> {
    let (shard, shards) = shard
        .split_once('/')
        .ok_or("the shard must look like 0/4")?;
    let (shard, shards): (usize, usize) = (shard.parse()?, shards.parse()?);
    let capture_variable = match client {
        "agave" => "STATESYN_SOLCAP",
        "firedancer" => "FD_SOLCAP",
        _ => return Err(format!("unknown client {client}").into()),
    };
    std::fs::create_dir_all(out)?;
    let out = Path::new(out).canonicalize()?;
    let capture = out.join(format!("current-{shard}"));
    let progress = out.join(format!("progress-{shard}"));
    let started = match std::fs::read_to_string(&progress) {
        Ok(count) => count.parse()?,
        Err(_) => 0,
    };
    let fault_log = std::env::var_os("STATESYN_FAULT_LOG").map(std::path::PathBuf::from);
    if set == "block" {
        // SAFETY: no other thread is running yet.
        unsafe { std::env::set_var(capture_variable, &capture) };
    }

    // SAFETY: the library is a client build with the documented `sol_compat`
    // interface, and the buffers outlive each call.
    unsafe {
        let library = Library::new(library)?;
        let init: Symbol<unsafe extern "C" fn(i32)> = library.get(b"sol_compat_init")?;
        let execute: Symbol<Execute> =
            library.get(format!("sol_compat_{set}_execute_v1").as_bytes())?;
        init(LOG_ERRORS_ONLY);

        let mut output = vec![0; OUTPUT_BYTES];
        for (index, (name, path)) in fixtures(Path::new(fixture_dir))?.into_iter().enumerate() {
            if index % shards != shard || index < started {
                continue;
            }
            std::fs::write(&progress, (index + 1).to_string())?;
            if let Some(log) = &fault_log {
                std::fs::write(log, "")?;
            }
            if set == "block" {
                // Firedancer keeps the file open and writes from its start.
                std::fs::File::create(&capture)?;
            }
            let mut input = RawFixture::decode(&std::fs::read(path)?[..])?.input;
            let mut len = output.len() as u64;
            let accepted = execute(
                output.as_mut_ptr(),
                &mut len,
                input.as_mut_ptr(),
                input.len() as u64,
            );
            if accepted != 1 {
                continue; // the check reports the missing file
            }
            std::fs::write(out.join(format!("{name}.out")), &output[..len as usize])?;
            if set == "block" {
                std::fs::copy(&capture, out.join(format!("{name}.solcap")))?;
            }
            if let Some(log) = &fault_log {
                std::fs::copy(log, out.join(format!("{name}.truth")))?;
            }
        }
        // Neither library is unloaded: both leave threads behind.
        std::mem::forget(library);
    }
    if set == "block" {
        std::fs::remove_file(&capture)?;
    }
    Ok(())
}
