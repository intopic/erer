//! Firedancer's solcap format: pcapng, one packet per message.
//!
//! Layout from Firedancer's `src/flamenco/capture/fd_solcap_proto.h` and
//! `fd_solcap_writer.c`. All integers are little-endian.

use crate::model::{Account, Bank, Capture, Error, Key, Write};

const SECTION_HEADER: u32 = 0x0A0D_0D0A;
const BYTE_ORDER: u32 = 0x1A2B_3C4D;
const INTERFACE: u32 = 1;
const PACKET: u32 = 6;
const LINK_TYPE: u16 = 147;

const WRITE_ACCOUNT: u32 = 1;
const BANK_PREIMAGE: u32 = 2;
/// Stake reward messages 3 to 5. They repeat what account writes show.
const LAST_KNOWN_MESSAGE: u32 = 5;

/// Reads fixed-size fields and never goes out of bounds.
struct Cursor<'a> {
    bytes: &'a [u8],
    /// Position of `bytes` in the file, for error messages.
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        if len > self.bytes.len() {
            return Err(Error::new(format!(
                "solcap: truncated at byte {}: need {len} bytes, have {}",
                self.offset,
                self.bytes.len()
            )));
        }
        let (head, tail) = self.bytes.split_at(len);
        self.bytes = tail;
        self.offset += len;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        Ok(self.take(N)?.try_into().expect("take returned N bytes"))
    }

    fn u16(&mut self) -> Result<u16, Error> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, Error> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, Error> {
        self.array().map(u64::from_le_bytes)
    }
}

pub fn is_solcap(bytes: &[u8]) -> bool {
    bytes.starts_with(&SECTION_HEADER.to_le_bytes())
}

pub fn parse(bytes: &[u8]) -> Result<Capture, Error> {
    let mut file = Cursor { bytes, offset: 0 };
    let mut capture = Capture::default();
    let (mut section, mut interface) = (false, false);
    while !file.bytes.is_empty() {
        let start = file.offset;
        let bad = |what: &str| Error::new(format!("solcap: block at byte {start}: {what}"));
        let kind = file.u32()?;
        let len = file.u32()? as usize;
        if len < 12 || !len.is_multiple_of(4) {
            return Err(bad("bad block length"));
        }
        let mut body = Cursor {
            offset: file.offset,
            bytes: file.take(len - 12)?,
        };
        if file.u32()? as usize != len {
            return Err(bad("the two block lengths differ"));
        }
        match kind {
            SECTION_HEADER => {
                if body.u32()? != BYTE_ORDER {
                    return Err(bad("not little-endian pcapng"));
                }
                section = true;
            }
            _ if !section => return Err(bad("no section header")),
            INTERFACE => {
                if body.u16()? != LINK_TYPE {
                    return Err(bad("wrong link type, not a solcap file"));
                }
                interface = true;
            }
            PACKET => {
                if !interface {
                    return Err(bad("packet before the interface block"));
                }
                body.take(12)?; // interface id and timestamp
                let packet_len = body.u32()? as usize;
                body.u32()?; // original length
                let offset = body.offset;
                let bytes = body.take(packet_len)?;
                message(Cursor { bytes, offset }, &mut capture).map_err(|e| bad(&e.to_string()))?;
            }
            _ => {} // other pcapng blocks carry no solcap data
        }
    }
    if !interface {
        return Err(Error::new("solcap: no interface block"));
    }
    Ok(capture)
}

fn message(mut packet: Cursor, capture: &mut Capture) -> Result<(), Error> {
    let kind = packet.u32()?;
    let slot = u64::from(packet.u32()?);
    let txn_index = packet.u64()?;
    match kind {
        WRITE_ACCOUNT => {
            let key: Key = packet.array()?;
            let lamports = packet.u64()?;
            let owner: Key = packet.array()?;
            let executable = packet.array::<4>()?[0] != 0; // 1 byte and 3 bytes padding
            let data_len = usize::try_from(packet.u64()?).unwrap_or(usize::MAX);
            let data = packet.take(data_len)?.to_vec();
            let account = Account {
                lamports,
                owner,
                executable,
                data,
            };
            capture.slots.entry(slot).or_default().writes.push(Write {
                txn_index: Some(txn_index),
                key,
                state: account.into_state(),
            });
        }
        BANK_PREIMAGE => {
            let bank = Bank {
                bank_hash: Some(packet.array()?),
                parent_bank_hash: Some(packet.array()?),
                accounts_lt_hash_checksum: Some(packet.array()?),
                last_blockhash: Some(packet.array()?),
                signature_count: Some(packet.u64()?),
            };
            let entry = capture.slots.entry(slot).or_default();
            if entry.bank != Bank::default() {
                return Err(Error::new(format!("slot {slot} was recorded twice")));
            }
            entry.bank = bank;
        }
        0 | LAST_KNOWN_MESSAGE.. if kind != LAST_KNOWN_MESSAGE => {
            return Err(Error::new(format!("unknown message type {kind}")));
        }
        _ => {}
    }
    Ok(())
}

/// Writes a capture as solcap. Writes without a transaction index get index 0.
/// Missing bank hash parts become zeros. Slots must fit in 32 bits.
pub fn write(capture: &Capture) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    block(&mut out, SECTION_HEADER, |b| {
        b.extend(BYTE_ORDER.to_le_bytes());
        b.extend([1, 0, 0, 0]); // version 1.0
        b.extend(u64::MAX.to_le_bytes());
    })?;
    block(&mut out, INTERFACE, |b| {
        b.extend(LINK_TYPE.to_le_bytes());
        b.extend([0; 6]);
    })?;
    for (&number, slot) in &capture.slots {
        let number = u32::try_from(number)
            .map_err(|_| Error::new(format!("slot {number} does not fit in solcap")))?;
        for w in &slot.writes {
            packet(
                &mut out,
                WRITE_ACCOUNT,
                number,
                w.txn_index.unwrap_or(0),
                |p| {
                    let empty = Account {
                        lamports: 0,
                        owner: [0; 32],
                        executable: false,
                        data: Vec::new(),
                    };
                    let account = w.state.as_deref().unwrap_or(&empty);
                    p.extend(w.key);
                    p.extend(account.lamports.to_le_bytes());
                    p.extend(account.owner);
                    p.extend([u8::from(account.executable), 0, 0, 0]);
                    p.extend((account.data.len() as u64).to_le_bytes());
                    p.extend(&account.data);
                },
            )?;
        }
        let bank = &slot.bank;
        packet(&mut out, BANK_PREIMAGE, number, 0, |p| {
            for hash in [
                bank.bank_hash,
                bank.parent_bank_hash,
                bank.accounts_lt_hash_checksum,
                bank.last_blockhash,
            ] {
                p.extend(hash.unwrap_or_default());
            }
            p.extend(bank.signature_count.unwrap_or(0).to_le_bytes());
        })?;
    }
    Ok(out)
}

fn block(out: &mut Vec<u8>, kind: u32, fill: impl FnOnce(&mut Vec<u8>)) -> Result<(), Error> {
    let mut body = Vec::new();
    fill(&mut body);
    body.resize(body.len().next_multiple_of(4), 0);
    let len = u32::try_from(body.len() + 12).map_err(|_| Error::new("solcap: block too large"))?;
    out.extend(kind.to_le_bytes());
    out.extend(len.to_le_bytes());
    out.extend(body);
    out.extend(len.to_le_bytes());
    Ok(())
}

fn packet(
    out: &mut Vec<u8>,
    kind: u32,
    slot: u32,
    txn_index: u64,
    fill: impl FnOnce(&mut Vec<u8>),
) -> Result<(), Error> {
    let mut packet = Vec::new();
    packet.extend(kind.to_le_bytes());
    packet.extend(slot.to_le_bytes());
    packet.extend(txn_index.to_le_bytes());
    fill(&mut packet);
    let len = u32::try_from(packet.len()).map_err(|_| Error::new("solcap: packet too large"))?;
    block(out, PACKET, |b| {
        b.extend([0; 12]);
        b.extend(len.to_le_bytes());
        b.extend(len.to_le_bytes());
        b.extend(packet);
    })
}
