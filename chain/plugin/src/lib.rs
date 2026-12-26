//! A Geyser plugin for an unchanged Agave. It writes down every account write
//! of a replay, with the signature of the transaction that made it.
//!
//! Each record of the output file is: slot (u64), signature (64 bytes, zeros
//! for a write outside of transactions), address (32), lamports (u64), owner
//! (32), executable (u8), data length (u64), data. Integers are little endian.

use {
    agave_geyser_plugin_interface::geyser_plugin_interface::{
        GeyserPlugin, GeyserPluginError, ReplicaAccountInfoVersions, Result,
    },
    std::{fs::File, io::Write, sync::Mutex},
};

#[derive(Debug, Default)]
struct Recorder(Option<Mutex<File>>);

fn failure(message: impl ToString) -> GeyserPluginError {
    GeyserPluginError::AccountsUpdateError {
        msg: message.to_string(),
    }
}

impl GeyserPlugin for Recorder {
    fn name(&self) -> &'static str {
        "statesyn"
    }

    fn on_load(&mut self, _config_file: &str, _is_reload: bool) -> Result<()> {
        let path = std::env::var_os("STATESYN_WRITES")
            .ok_or_else(|| failure("STATESYN_WRITES is not set"))?;
        self.0 = Some(Mutex::new(File::create(path)?));
        Ok(())
    }

    fn update_account_for_bank(
        &self,
        account: ReplicaAccountInfoVersions,
        slot: u64,
        _bank_id: u64,
    ) -> Result<()> {
        let ReplicaAccountInfoVersions::V0_0_3(account) = account else {
            return Err(failure("unknown account version"));
        };
        let mut record = Vec::with_capacity(account.data.len() + 160);
        record.extend(slot.to_le_bytes());
        match account.txn {
            Some(txn) => record.extend(txn.signature().as_ref()),
            None => record.extend([0; 64]),
        }
        record.extend(account.pubkey);
        record.extend(account.lamports.to_le_bytes());
        record.extend(account.owner);
        record.push(u8::from(account.executable));
        record.extend((account.data.len() as u64).to_le_bytes());
        record.extend(account.data);
        // One write per record, so the file is complete whenever Agave stops.
        let file = self.0.as_ref().ok_or_else(|| failure("not loaded"))?;
        let mut file = file.lock().map_err(failure)?;
        file.write_all(&record).map_err(failure)
    }
}

/// Agave's plugin loader calls this.
#[unsafe(no_mangle)]
#[allow(improper_ctypes_definitions)]
pub extern "C" fn _create_plugin() -> *mut dyn GeyserPlugin {
    Box::into_raw(Box::new(Recorder::default()))
}
