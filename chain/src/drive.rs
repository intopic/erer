//! Sends ordinary transactions to a local test validator, and stops with an
//! error if one of them fails. All keys come from fixed labels, so the same
//! accounts exist in every run.

use {
    crate::{Failure, rpc::Rpc},
    base64::{Engine, prelude::BASE64_STANDARD},
    serde::{Deserialize, Serialize},
    serde_json::{Value, json},
    solana_instruction::Instruction,
    solana_keypair::Keypair,
    solana_pubkey::Pubkey,
    solana_signer::Signer,
    solana_stake_interface::{
        instruction as stake,
        state::{Authorized, Lockup, StakeAuthorize},
    },
    solana_system_interface::instruction as system,
    solana_transaction::Transaction,
    solana_vote_interface::{
        instruction as vote,
        state::{VoteAuthorize, VoteInit},
    },
    spl_associated_token_account_interface::{
        address::get_associated_token_address_with_program_id,
        instruction::create_associated_token_account,
    },
    spl_token_interface::instruction as token,
    std::{cell::Cell, collections::BTreeMap, fs, str::FromStr, thread::sleep, time::Duration},
};

const SOL: u64 = 1_000_000_000;
/// Slots that an account rests before it is used again. The planted faults
/// need at least 10.
const REST: u64 = 14;
/// The stake program refuses to work while an epoch's rewards are paid, so
/// stake transactions keep away from the ends of an epoch.
pub const SLOTS_PER_EPOCH: u64 = 64;
const STAKE_WINDOW: std::ops::Range<u64> = 5..56;

pub fn key(label: &str) -> Keypair {
    let mut seed = [0; 32];
    seed[..9].copy_from_slice(b"statesyn ");
    seed[9..9 + label.len()].copy_from_slice(label.as_bytes());
    Keypair::new_from_array(seed)
}

pub fn address(label: &str) -> Pubkey {
    // The token accounts of the first mint are at derived addresses.
    match label {
        "holder-a" | "holder-b" => get_associated_token_address_with_program_id(
            &key(label).pubkey(),
            &address("mint-1"),
            &spl_token_interface::id(),
        ),
        _ => key(label).pubkey(),
    }
}

#[derive(Clone, Copy)]
enum Wait {
    Slots(u64),
    NextEpoch,
}

type Make = Box<dyn Fn(&Rpc) -> Result<Vec<Instruction>, Failure>>;

struct Step {
    wait: Wait,
    make: Make,
    signers: Vec<&'static str>,
}

struct Pending {
    signature: String,
    transaction: String,
    sent: u64,
}

/// One sequence of transactions. The next one is sent only after the one
/// before it succeeded.
struct Actor {
    name: String,
    payer: String,
    stake: bool,
    repeat: bool,
    steps: Vec<Step>,
    next: usize,
    ready: u64,
    pending: Option<Pending>,
}

impl Actor {
    fn new(name: &str) -> Self {
        let mut actor = Self {
            name: name.into(),
            payer: format!("payer-{name}"),
            stake: false,
            repeat: false,
            steps: Vec::new(),
            next: 0,
            ready: 0,
            pending: None,
        };
        let (from, to) = (address("mint"), address(&actor.payer));
        actor.steps.push(Step {
            wait: Wait::Slots(0),
            make: Box::new(move |_| Ok(vec![system::transfer(&from, &to, 100 * SOL)])),
            signers: vec!["mint"],
        });
        actor
    }

    fn payer(&self) -> Pubkey {
        address(&self.payer)
    }

    fn then(&mut self, wait: u64, signers: &[&'static str], instructions: Vec<Instruction>) {
        self.make(
            Wait::Slots(wait),
            signers,
            Box::new(move |_| Ok(instructions.clone())),
        );
    }

    fn make(&mut self, wait: Wait, signers: &[&'static str], make: Make) {
        self.steps.push(Step {
            wait,
            make,
            signers: signers.to_vec(),
        });
    }

    fn done(&self) -> bool {
        !self.repeat && self.next == self.steps.len()
    }

    fn build(&self, rpc: &Rpc, blockhash: &str) -> Result<(String, String), Failure> {
        let step = &self.steps[self.next];
        let payer = key(if self.next == 0 { "mint" } else { &self.payer });
        let mut signers = vec![payer];
        signers.extend(
            step.signers
                .iter()
                .filter(|s| **s != "mint")
                .map(|s| key(s)),
        );
        let transaction = Transaction::new_signed_with_payer(
            &(step.make)(rpc)?,
            Some(&signers[0].pubkey()),
            &signers.iter().collect::<Vec<_>>(),
            solana_hash::Hash::from_str(blockhash)?,
        );
        let bytes = bincode::serialize(&transaction)?;
        Ok((
            transaction.signatures[0].to_string(),
            BASE64_STANDARD.encode(bytes),
        ))
    }
}

fn actors(validator_vote: Pubkey) -> Vec<Actor> {
    let mut all = Vec::new();

    // Plain transfers, to have at least one transaction in every slot.
    for (i, to) in [
        ["to-1", "to-2"],
        ["to-3", "to-4"],
        ["to-5", "to-6"],
        ["to-7", "to-8"],
    ]
    .into_iter()
    .enumerate()
    {
        let mut a = Actor::new(&format!("transfer-{i}"));
        for to in to {
            let (from, to, amount) = (a.payer(), address(to), Cell::new(3_000_000));
            // A new amount every time, so that no two transactions are equal.
            let make = move |_: &Rpc| {
                amount.set(amount.get() + 1);
                Ok(vec![system::transfer(&from, &to, amount.get())])
            };
            a.make(Wait::Slots(0), &[], Box::new(make));
        }
        a.repeat = true;
        all.push(a);
    }

    // An account that receives money and then rests.
    let mut a = Actor::new("receive");
    for amount in [5_000_000, 6_000_000, 7_000_000] {
        a.then(
            REST,
            &[],
            vec![system::transfer(&a.payer(), &address("receiver"), amount)],
        );
    }
    all.push(a);

    // An account that sends money and then rests. Its fees are paid by another.
    let mut a = Actor::new("send");
    a.then(
        1,
        &[],
        vec![system::transfer(&a.payer(), &address("sender"), SOL)],
    );
    for wait in [3, REST, REST] {
        let pay = system::transfer(&address("sender"), &address("to-1"), 10_000_000);
        a.then(wait, &["sender"], vec![pay]);
    }
    all.push(a);

    // An account that is created, closed, and created again later.
    let mut a = Actor::new("reopen");
    let (reopened, amount) = (address("reopened"), 5_000_000);
    for _ in 0..2 {
        let create = system::create_account(
            &a.payer(),
            &reopened,
            amount,
            0,
            &solana_system_interface::program::id(),
        );
        a.then(REST, &["reopened"], vec![create]);
        let close = system::transfer(&reopened, &a.payer(), amount);
        a.then(4, &["reopened"], vec![close]);
    }
    all.push(a);

    // Tokens: create a mint and two accounts, mint, transfer, burn, close.
    let program = spl_token_interface::id();
    let mint_account = |payer: &Pubkey, mint: &str| {
        vec![
            system::create_account(payer, &address(mint), 2_000_000, 82, &program),
            token::initialize_mint2(&program, &address(mint), &address("minter"), None, 6)
                .expect("valid instruction"),
        ]
    };
    let mut a = Actor::new("token");
    let (mint, minter) = (address("mint-1"), address("minter"));
    let (a_token, b_token) = (address("holder-a"), address("holder-b"));
    let (a_owner, b_owner) = (key("holder-a").pubkey(), key("holder-b").pubkey());
    let accounts = [&a_owner, &b_owner]
        .map(|owner| create_associated_token_account(&a.payer(), owner, &mint, &program));
    let to_b = |amount| {
        token::transfer_checked(
            &program,
            &a_token,
            &mint,
            &b_token,
            &a_owner,
            &[],
            amount,
            6,
        )
        .expect("valid instruction")
    };
    a.then(1, &["mint-1"], mint_account(&a.payer(), "mint-1"));
    a.then(1, &[], accounts.to_vec());
    let mint_to = token::mint_to(&program, &mint, &a_token, &minter, &[], 1_000_000)
        .expect("valid instruction");
    a.then(1, &["minter"], vec![mint_to]);
    a.then(REST, &["holder-a"], vec![to_b(250_000)]);
    a.then(REST, &["holder-a"], vec![to_b(100_000)]);
    let burn = token::burn_checked(&program, &b_token, &mint, &b_owner, &[], 350_000, 6)
        .expect("valid instruction");
    let close = token::close_account(&program, &b_token, &a.payer(), &b_owner, &[])
        .expect("valid instruction");
    a.then(REST, &["holder-b"], vec![burn]);
    a.then(1, &["holder-b"], vec![close]);
    all.push(a);

    // A token account that is created and rests before its first tokens.
    let mut a = Actor::new("token-new");
    let (mint, account) = (address("mint-2"), address("token-new"));
    a.then(1, &["mint-2"], mint_account(&a.payer(), "mint-2"));
    let create = vec![
        system::create_account(&a.payer(), &account, 3_000_000, 165, &program),
        token::initialize_account3(&program, &account, &mint, &a_owner).expect("valid instruction"),
    ];
    a.then(1, &["token-new"], create);
    let mint_to =
        token::mint_to(&program, &mint, &account, &minter, &[], 42).expect("valid instruction");
    a.then(REST, &["minter"], vec![mint_to]);
    all.push(a);

    // Stake: create, delegate, change the authority, deactivate, withdraw.
    let mut a = Actor::new("stake");
    a.stake = true;
    let (account, staker) = (address("stake-1"), address("staker"));
    let authorized = Authorized::auto(&staker);
    let create = stake::create_account(
        &a.payer(),
        &account,
        &authorized,
        &Lockup::default(),
        5 * SOL,
    );
    a.then(1, &["stake-1"], create);
    let delegate = stake::delegate_stake(&account, &staker, &validator_vote);
    a.then(1, &["staker"], vec![delegate]);
    let new_staker = address("staker-2");
    let authorize = stake::authorize(&account, &staker, &new_staker, StakeAuthorize::Staker, None);
    a.then(REST, &["staker"], vec![authorize]);
    let deactivate = stake::deactivate_stake(&account, &new_staker);
    a.make(
        Wait::NextEpoch,
        &["staker-2"],
        Box::new(move |_| Ok(vec![deactivate.clone()])),
    );
    let to = a.payer();
    a.make(
        Wait::NextEpoch,
        &["staker"],
        Box::new(move |rpc| {
            let all = rpc.balance(&account.to_string())?;
            Ok(vec![stake::withdraw(&account, &staker, &to, all, None)])
        }),
    );
    all.push(a);

    // A second stake that stays delegated over the epochs.
    let mut a = Actor::new("stake-keep");
    a.stake = true;
    let account = address("stake-2");
    let create = stake::create_account_and_delegate_stake(
        &a.payer(),
        &account,
        &validator_vote,
        &authorized,
        &Lockup::default(),
        3 * SOL,
    );
    a.then(1, &["stake-2", "staker"], create);
    all.push(a);

    // Vote account: create, change the authority, the commission and the
    // identity, and close.
    let mut a = Actor::new("vote");
    let (account, first, second) = (address("vote-1"), address("voter"), address("voter-2"));
    let init = VoteInit {
        node_pubkey: address("node"),
        authorized_voter: first,
        authorized_withdrawer: first,
        commission: 10,
    };
    let config = vote::CreateVoteAccountConfig::default();
    let amount = 40_000_000;
    let create = vote::create_account_with_config(&a.payer(), &account, &init, amount, config);
    a.then(1, &["vote-1", "node"], create);
    let authorize = vote::authorize(&account, &first, &second, VoteAuthorize::Withdrawer);
    a.then(2, &["voter"], vec![authorize]);
    a.then(
        REST,
        &["voter-2"],
        vec![vote::update_commission(&account, &second, 5)],
    );
    let identity = vote::update_validator_identity(&account, &second, &address("node-2"));
    a.then(REST, &["voter-2", "node-2"], vec![identity]);
    a.then(
        3,
        &["voter-2"],
        vec![vote::withdraw(&account, &second, amount, &a.payer())],
    );
    all.push(a);

    all
}

pub fn drive(port: &str, slots: &str, blocks: &str) -> Result<(), Failure> {
    let (rpc, slots) = (Rpc::new(port)?, slots.parse::<u64>()?);
    // The validator needs a moment to start.
    let mut tries = 0;
    while rpc.slot("confirmed").unwrap_or(0) == 0 {
        tries += 1;
        if tries > 600 {
            return Err("the validator did not start".into());
        }
        sleep(Duration::from_millis(200));
    }
    let votes = rpc.call("getVoteAccounts", json!([]))?;
    let listed = ["current", "delinquent"]
        .iter()
        .find_map(|kind| votes[kind][0]["votePubkey"].as_str());
    let validator_vote = Pubkey::from_str(listed.ok_or("the validator has no vote account")?)?;
    let mut actors = actors(validator_vote);
    let mut sent = 0u32;
    loop {
        let slot = rpc.slot("processed")?;
        let finished = slot >= slots && actors.iter().all(|a| a.done() || a.repeat);
        if finished && actors.iter().all(|a| a.pending.is_none()) {
            break;
        }
        let blockhash = rpc.call("getLatestBlockhash", json!([{"commitment": "confirmed"}]))?;
        let blockhash = blockhash["value"]["blockhash"]
            .as_str()
            .ok_or("no blockhash")?;
        for actor in &mut actors {
            advance(&rpc, actor, slot, blockhash, finished, &mut sent)?;
        }
        sleep(Duration::from_millis(60));
    }
    // Both clients replay only finalized slots.
    let last = rpc.slot("processed")?;
    let finalized = loop {
        let finalized = rpc.slot("finalized")?;
        if finalized >= last {
            break finalized;
        }
        sleep(Duration::from_millis(200));
    };
    let list = (1..=last).filter_map(|slot| {
        let block = block(&rpc, slot).transpose()?;
        Some(block.map(|transactions| (slot, transactions)))
    });
    let list = list.collect::<Result<Blocks, Failure>>()?;
    fs::write(blocks, serde_json::to_vec(&list)?)?;
    eprintln!("{sent} transactions succeeded, finalized up to slot {finalized}");
    println!("{last}");
    Ok(())
}

/// The transactions of each slot, in the order of the block.
pub type Blocks = BTreeMap<u64, Vec<Transacted>>;

#[derive(Deserialize, Serialize)]
pub struct Transacted {
    /// The first signature, which names the transaction.
    pub signature: String,
    pub signatures: u64,
    pub failed: bool,
    /// Program and type of each instruction.
    pub instructions: Vec<String>,
}

/// The transactions of one finalized slot, or nothing if it has no block.
fn block(rpc: &Rpc, slot: u64) -> Result<Option<Vec<Transacted>>, Failure> {
    let options = json!({
        "encoding": "jsonParsed", "maxSupportedTransactionVersion": 0, "rewards": false,
        "commitment": "finalized",
    });
    let mut tries = 0;
    let block = loop {
        match rpc.call("getBlock", json!([slot, options])) {
            Ok(block) if !block.is_null() => break block,
            Err(e) if e.to_string().contains("-32007") => return Ok(None), // skipped
            // The validator stores the results a moment later.
            other if tries == 50 => return Err(format!("getBlock {slot}: {other:?}").into()),
            _ => tries += 1,
        }
        sleep(Duration::from_millis(200));
    };
    let transactions = block["transactions"].as_array().ok_or("no transactions")?;
    let read = |t: &Value| -> Option<Transacted> {
        let (signatures, message) = (
            &t["transaction"]["signatures"],
            &t["transaction"]["message"],
        );
        let name = |i: &Value| {
            let program = i["program"].as_str().or(i["programId"].as_str())?;
            Some(format!(
                "{program} {}",
                i["parsed"]["type"].as_str().unwrap_or("?")
            ))
        };
        Some(Transacted {
            signature: signatures[0].as_str()?.into(),
            signatures: signatures.as_array()?.len().try_into().ok()?,
            failed: !t["meta"].as_object()?.get("err")?.is_null(),
            instructions: message["instructions"]
                .as_array()?
                .iter()
                .map(name)
                .collect::<Option<_>>()?,
        })
    };
    let list: Option<Vec<Transacted>> = transactions.iter().map(read).collect();
    Ok(Some(list.ok_or("a transaction in an unknown form")?))
}

fn advance(
    rpc: &Rpc,
    actor: &mut Actor,
    slot: u64,
    blockhash: &str,
    finished: bool,
    sent: &mut u32,
) -> Result<(), Failure> {
    let send = |transaction: &str| {
        let options = json!({"encoding": "base64", "skipPreflight": true, "maxRetries": 0});
        rpc.call("sendTransaction", json!([transaction, options]))
    };
    if let Some(pending) = &mut actor.pending {
        let statuses = rpc.call("getSignatureStatuses", json!([[pending.signature]]))?;
        let status = &statuses["value"][0];
        if status.is_null() {
            if slot >= pending.sent + 60 {
                return Err(format!("{} step {}: not executed", actor.name, actor.next).into());
            }
            // Sending the same transaction again cannot execute it twice.
            send(&pending.transaction)?;
            return Ok(());
        }
        if !status["err"].is_null() {
            let error = &status["err"];
            return Err(format!("{} step {}: {error}", actor.name, actor.next).into());
        }
        let landed = status["slot"].as_u64().ok_or("no slot in the status")?;
        *sent += 1;
        actor.pending = None;
        actor.next += 1;
        if actor.repeat && actor.next == actor.steps.len() {
            actor.next = 1; // step 0 funds the payer
        }
        actor.ready = match actor.steps.get(actor.next).map(|s| s.wait) {
            Some(Wait::Slots(n)) => landed + n,
            Some(Wait::NextEpoch) => (landed / SLOTS_PER_EPOCH + 1) * SLOTS_PER_EPOCH,
            None => 0,
        };
    }
    let resting =
        slot < actor.ready || actor.stake && !STAKE_WINDOW.contains(&(slot % SLOTS_PER_EPOCH));
    if actor.done() || resting || finished {
        return Ok(());
    }
    let (signature, transaction) = actor.build(rpc, blockhash)?;
    send(&transaction)?;
    actor.pending = Some(Pending {
        signature,
        transaction,
        sent: slot,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Building panics if a transaction has a signer too many or too few.
    #[test]
    fn every_transaction_has_the_right_signers() {
        let nowhere = Rpc::new("1").unwrap();
        let blockhash = solana_hash::Hash::default().to_string();
        for mut actor in actors(Pubkey::new_unique()) {
            while actor.next < actor.steps.len() {
                match actor.build(&nowhere, &blockhash) {
                    Ok((_, transaction)) => assert!(transaction.len() < 1644, "{}", actor.name),
                    // Only this one asks the validator for a balance.
                    Err(_) => assert_eq!((actor.name.as_str(), actor.next), ("stake", 5)),
                }
                actor.next += 1;
            }
        }
    }

    #[test]
    fn labels_give_different_accounts() {
        let labels = ["mint", "minter", "holder-a", "holder-b", "voter", "voter-2"];
        let addresses: std::collections::HashSet<_> = labels.iter().map(|l| address(l)).collect();
        assert_eq!(addresses.len(), labels.len());
    }
}
