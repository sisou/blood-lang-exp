//! Accounts and stakes in the trie of upstream's nodes, and proofs of what is in it.

use std::collections::BTreeMap;

use nimiq_account::{
    Account, Accounts, BasicAccount, BlockState, HashedTimeLockedContract, ReservedBalance, Staker,
    StakingContract, StakingContractStoreWrite, Tombstone, TransactionLog, Validator,
    VestingContract,
};
use nimiq_bls::CompressedPublicKey;
use nimiq_database::{
    mdbx::MdbxDatabase,
    traits::{Database, WriteTransaction},
};
use nimiq_hash::{Blake2bHash, Blake2bHasher, Hasher, Sha256Hasher};
use nimiq_keys::{Address, Ed25519Signature, KeyPair, SecureGenerate};
use nimiq_primitives::{
    account::AccountError, coin::Coin, key_nibbles::KeyNibbles, policy::Policy,
    trie::trie_proof::TrieProof,
};
use nimiq_serde::{Deserialize, Serialize};
use nimiq_transaction::{
    account::htlc_contract::{AnyHash, AnyHash64, OutgoingHTLCTransactionProof, PreImage},
    SignatureProof, Transaction,
};
use nimiq_trie::WriteTransactionProxy;
use rand::{rngs::StdRng, RngExt, SeedableRng};
use serde_json::{json, Value};

use crate::{
    recorder::variant,
    transactions::coin,
    trie::{self, staker_key, text, tombstone_key, validator_key},
    world::{NETWORK, NOW},
};

pub const DEPOSIT: u64 = Policy::VALIDATOR_DEPOSIT;
/// The next block after the example, and its time.
const NUMBER: u32 = 700;
const TIME: u64 = NOW;

pub fn fixtures() -> Value {
    let rng = &mut StdRng::seed_from_u64(60);
    let (mut ledger, c) = example(rng);
    let mut proofs = trie::account_proofs(&ledger, &c);
    let (small_entries, small_proofs) = trie::small_proofs();
    proofs.extend(small_proofs);
    json!({"addresses": addresses(&c), "typed_addresses": typed_addresses(),
        "keys": trie::keys(), "nodes": trie::nodes(&ledger, &c), "entries": entries(&ledger),
        "small_entries": small_entries, "damaged_values": damaged_values(&ledger, &c),
        "proofs": proofs, "vesting": vesting(&ledger, &c), "htlc": htlc(&ledger, &c),
        "releases": releases(&mut ledger)})
}

/// The accounts of a node, in a trie of their own.
pub struct Ledger {
    accounts: Accounts,
    contract: StakingContract,
}

impl Ledger {
    pub fn empty() -> Ledger {
        let accounts = Accounts::new(MdbxDatabase::new_volatile(Default::default()).unwrap());
        Ledger {
            accounts,
            contract: StakingContract::default(),
        }
    }

    fn change(&self, change: impl FnOnce(&mut WriteTransactionProxy)) {
        let mut raw = self.accounts.env.write_transaction();
        let mut txn = (&mut raw).into();
        change(&mut txn);
        self.accounts.tree.update_root(&mut txn).unwrap();
        raw.commit();
    }

    pub fn put(&self, key: &KeyNibbles, value: impl Serialize) {
        self.change(|txn| self.accounts.tree.put(txn, key, value).unwrap());
    }

    pub fn remove(&self, key: &KeyNibbles) {
        self.change(|txn| self.accounts.tree.remove(txn, key));
    }

    pub fn put_basic(&self, address: &Address, balance: u64) {
        let balance = coin(balance);
        self.put(&address.into(), Account::Basic(BasicAccount { balance }));
    }

    /// Lets upstream's staking contract do something, and stores it.
    pub fn stake<R>(
        &mut self,
        act: impl FnOnce(&mut StakingContract, &mut StakingContractStoreWrite) -> R,
    ) -> R {
        let mut contract = self.contract.clone();
        let mut raw = self.accounts.env.write_transaction();
        let mut txn = (&mut raw).into();
        let result = {
            let store = self.accounts.data_store(&Policy::STAKING_CONTRACT_ADDRESS);
            let mut write = store.write(&mut txn);
            act(
                &mut contract,
                &mut StakingContractStoreWrite::new(&mut write),
            )
        };
        let key = KeyNibbles::from(&Policy::STAKING_CONTRACT_ADDRESS);
        self.accounts
            .tree
            .put(&mut txn, &key, Account::Staking(contract.clone()))
            .unwrap();
        self.accounts.tree.update_root(&mut txn).unwrap();
        raw.commit();
        self.contract = contract;
        result
    }

    pub fn root(&self) -> Blake2bHash {
        self.accounts.get_root_hash_assert(None)
    }

    pub fn prove(&self, keys: &[KeyNibbles]) -> TrieProof {
        self.accounts
            .get_proof(None, keys.iter().collect())
            .unwrap()
    }

    pub fn entries(&self) -> BTreeMap<KeyNibbles, Vec<u8>> {
        let chunk = self
            .accounts
            .get_chunk(KeyNibbles::ROOT, usize::MAX - 1, None);
        chunk
            .items
            .into_iter()
            .map(|item| (item.key, item.value))
            .collect()
    }
}

/// The people, contracts and validators of the example.
pub struct Cast {
    pub alice: Address,
    pub bob: Address,
    carol: Address,
    pub dave: Address,
    erin: Address,
    frank: Address,
    grace: Address,
    pub nobody: Address,
    pub twins: [Address; 2],
    pub vesting: Vec<Address>,
    owner: KeyPair,
    pub htlcs: Vec<Address>,
    sender: KeyPair,
    recipient: KeyPair,
    pub validators: Vec<Address>,
}

impl Cast {
    fn new(rng: &mut StdRng) -> Cast {
        let mut address = || Address(rng.random());
        let (alice, bob, carol, dave) = (address(), address(), address(), address());
        let (erin, frank, grace, nobody) = (address(), address(), address(), address());
        let twin = address();
        let mut other = twin.clone();
        other.0[19] ^= 1;
        let vesting = (0..5).map(|_| address()).collect();
        let htlcs = (0..3).map(|_| address()).collect();
        let validators = (0..6).map(|_| address()).collect();
        Cast {
            alice,
            bob,
            carol,
            dave,
            erin,
            frank,
            grace,
            nobody,
            twins: [twin, other],
            vesting,
            htlcs,
            validators,
            owner: KeyPair::generate(rng),
            sender: KeyPair::generate(rng),
            recipient: KeyPair::generate(rng),
        }
    }
}

/// Every kind of account, staker and validator.
fn example(rng: &mut StdRng) -> (Ledger, Cast) {
    let mut ledger = Ledger::empty();
    let c = Cast::new(rng);
    ledger.put_basic(&c.alice, 123_456_789);
    ledger.put_basic(&c.bob, 1);
    ledger.put_basic(&c.grace, Coin::MAX_SAFE_VALUE);
    ledger.put_basic(&Address::burn_address(), 500_000);
    let mut next = [0; 20];
    next[19] = 2;
    ledger.put_basic(&Address(next), 77);
    ledger.put_basic(&c.twins[0], 10);
    ledger.put_basic(&c.twins[1], 11);
    for _ in 0..40 {
        ledger.put_basic(&Address(rng.random()), rng.random_range(1..1_000_000_000));
    }

    // Balance, start, step in time, step in value, total.
    let schedules = [
        (900, TIME, 1000, 100, 1000),
        (1000, TIME + 5_000_000, 3_600_000, 333, 1000),
        (1000, 0, 0, 100, 1000),
        (1000, TIME, 1000, 0, 1000),
        (5000, 0, u64::MAX, 1, 700),
    ];
    for (address, (balance, start_time, time_step, step, total)) in c.vesting.iter().zip(schedules)
    {
        ledger.put(
            &address.into(),
            Account::Vesting(VestingContract {
                balance: coin(balance),
                owner: Address::from(&c.owner),
                start_time,
                time_step,
                step_amount: coin(step),
                total_amount: coin(total),
            }),
        );
    }

    let hashes = [
        (
            AnyHash::from(Blake2bHasher::default().digest(&[7; 32])),
            1,
            1_000_000,
        ),
        (
            AnyHash::from(Sha256Hasher::default().digest(&[7; 32])),
            3,
            1_000_000,
        ),
        (AnyHash::Sha512(AnyHash64([0xab; 64])), 255, 999_999),
    ];
    for (address, (hash_root, hash_count, total)) in c.htlcs.iter().zip(hashes) {
        ledger.put(
            &address.into(),
            Account::HTLC(HashedTimeLockedContract {
                balance: coin(1_000_000),
                sender: Address::from(&c.sender),
                recipient: Address::from(&c.recipient),
                hash_root,
                hash_count,
                timeout: TIME,
                total_amount: coin(total),
            }),
        );
    }

    let log = &mut TransactionLog::empty();
    let v = &c.validators;
    ledger.stake(|contract, store| {
        for (i, address) in v.iter().enumerate() {
            let signing = KeyPair::generate(rng);
            // Not a key, but nothing here decompresses it.
            let mut voting = CompressedPublicKey {
                public_key: [0; 285],
            };
            voting
                .public_key
                .iter_mut()
                .for_each(|byte| *byte = rng.random());
            let signal = (i == 1).then_some(Blake2bHash([0x5a; 32]));
            contract
                .create_validator(
                    store,
                    address,
                    signing.public,
                    voting,
                    Address(rng.random()),
                    signal,
                    coin(DEPOSIT),
                    None,
                    None,
                    false,
                    201,
                    log,
                )
                .unwrap();
        }
        let mut stake = |who: &Address, value: u64, to: Option<usize>| {
            let to = to.map(|i| v[i].clone());
            contract
                .create_staker(store, who, coin(value), to, Coin::ZERO, None, log)
                .unwrap();
        };
        stake(&c.alice, 50_000_000, Some(0));
        stake(&c.bob, 60_000_000, Some(0));
        stake(&c.carol, 70_000_000, Some(3));
        stake(&c.dave, 80_000_000, Some(5));
        stake(&c.erin, 90_000_000, None);
        stake(&c.frank, 40_000_000, Some(1));

        // Bob keeps a part, Carol is with a validator that goes to jail, Dave with one that is
        // deleted.
        let mut set_active = |who: &Address, value: u64, number: u32| {
            contract
                .set_active_stake(store, who, coin(value), number, log)
                .unwrap();
        };
        set_active(&c.bob, 20_000_000, NUMBER - 1);
        set_active(&c.carol, 0, 210);
        set_active(&c.dave, 0, 210);
        set_active(&c.erin, 0, NUMBER - 1);
        set_active(&c.frank, 0, 210);

        contract.jail_validator(store, &v[3], 600, log).unwrap();
        contract.retire_validator(store, &v[4], 690, log).unwrap();
        contract.retire_validator(store, &v[5], 205, log).unwrap();
        contract
            .delete_validator(store, &v[5], 500, coin(DEPOSIT), log)
            .unwrap();
        contract
            .retire_stake(store, &c.frank, coin(40_000_000), 500, log)
            .unwrap();
        contract
            .retire_stake(store, &c.dave, coin(30_000_000), 500, log)
            .unwrap();
        contract
            .punished_slots
            .current_batch_punished_slots
            .insert(v[3].clone(), [3, 200, 511].into());
        contract.punished_slots.previous_batch_punished_slots = [0, 64, 500].into_iter().collect();
    });
    (ledger, c)
}

fn describe_account(bytes: &[u8]) -> Value {
    let hex_of = |address: &Address| address.to_hex();
    match Account::deserialize_all(bytes).unwrap() {
        Account::Basic(a) => json!({"type": "basic", "balance": u64::from(a.balance)}),
        Account::Vesting(a) => json!({"type": "vesting", "balance": u64::from(a.balance),
            "owner": hex_of(&a.owner), "start_time": a.start_time.to_string(),
            "time_step": a.time_step.to_string(), "step_amount": u64::from(a.step_amount),
            "total_amount": u64::from(a.total_amount)}),
        Account::HTLC(a) => {
            let algorithm = match a.hash_root {
                AnyHash::Blake2b(_) => "blake2b",
                AnyHash::Sha256(_) => "sha256",
                AnyHash::Sha512(_) => "sha512",
            };
            json!({"type": "htlc", "balance": u64::from(a.balance), "sender": hex_of(&a.sender),
                "recipient": hex_of(&a.recipient), "hash_algorithm": algorithm,
                "hash_root": a.hash_root.to_hex(), "hash_count": a.hash_count,
                "timeout": a.timeout.to_string(), "total_amount": u64::from(a.total_amount)})
        }
        Account::Staking(a) => json!({"type": "staking", "balance": u64::from(a.balance),
            "active_validators": a.active_validators.iter()
                .map(|(address, stake)| json!([hex_of(address), u64::from(*stake)]))
                .collect::<Vec<_>>(),
            "current_batch_punished_slots": a.punished_slots.current_batch_punished_slots.iter()
                .map(|(address, slots)| json!([hex_of(address), slots])).collect::<Vec<_>>(),
            "previous_batch_punished_slots":
                a.punished_slots.previous_batch_punished_slots.iter().collect::<Vec<_>>()}),
    }
}

/// The two nibbles that tell the kinds of entries below the staking contract apart.
fn kind(key: &KeyNibbles) -> Option<String> {
    (key.len() == 82).then(|| key.slice(40, 42).to_string())
}

/// What the trie has at a key, decoded.
pub fn describe_value(key: &KeyNibbles, bytes: &[u8]) -> Value {
    match kind(key).as_deref() {
        Some("00") => {
            let v = Validator::deserialize_all(bytes).unwrap();
            json!({"type": "validator", "address": v.address.to_hex(),
                "signing_key": v.signing_key.to_hex(), "voting_key": v.voting_key.to_hex(),
                "reward_address": v.reward_address.to_hex(),
                "signal_data": v.signal_data.map(|data| data.to_hex()),
                "total_stake": u64::from(v.total_stake), "deposit": u64::from(v.deposit),
                "num_stakers": v.num_stakers, "inactive_from": v.inactive_from,
                "jailed_from": v.jailed_from, "retired": v.retired})
        }
        Some("01") => {
            let s = Staker::deserialize_all(bytes).unwrap();
            json!({"type": "staker", "address": s.address.to_hex(),
                "active_balance": u64::from(s.active_balance),
                "inactive_balance": u64::from(s.inactive_balance), "inactive_from": s.inactive_from,
                "retired_balance": u64::from(s.retired_balance),
                "delegation": s.delegation.map(|address| address.to_hex())})
        }
        Some("02") => {
            let t = Tombstone::deserialize_all(bytes).unwrap();
            json!({"type": "tombstone", "remaining_stake": u64::from(t.remaining_stake),
                "num_remaining_stakers": t.num_remaining_stakers})
        }
        _ => describe_account(bytes),
    }
}

/// Everything in the trie.
fn entries(ledger: &Ledger) -> Vec<Value> {
    let entries = ledger.entries();
    entries
        .iter()
        .map(|(key, bytes)| {
            json!({"key": text(key), "bytes": hex::encode(bytes),
                "value": describe_value(key, bytes)})
        })
        .collect()
}

/// Changed values, and whether upstream can read them: with `deserialize_from_vec`, which doesn't
/// look at what comes after the value, and with `deserialize_all`, which refuses it.
fn damaged_values(ledger: &Ledger, c: &Cast) -> Vec<Value> {
    fn case<T: Deserialize>(kind: &str, note: &str, bytes: Vec<u8>) -> Value {
        json!({"type": kind, "note": note, "bytes": hex::encode(&bytes),
            "readable": T::deserialize_from_vec(&bytes).is_ok(),
            "complete": T::deserialize_all(&bytes).is_ok()})
    }
    let entries = ledger.entries();
    let get = |key: KeyNibbles| entries[&key].clone();
    let edit = |bytes: &[u8], at: usize, value: u8| {
        let mut bytes = bytes.to_vec();
        bytes[at] = value;
        bytes
    };
    let with = |bytes: &[u8], more: &[u8]| [bytes, more].concat();

    let basic = get(KeyNibbles::from(&c.alice));
    let vesting = get(KeyNibbles::from(&c.vesting[0]));
    let htlc = get(KeyNibbles::from(&c.htlcs[0]));
    let staker = get(staker_key(&c.bob));
    let validator = get(validator_key(&c.validators[3]));
    let mut most = vec![0];
    most.extend(Coin::MAX_SAFE_VALUE.to_be_bytes());
    let mut too_much = vec![0];
    too_much.extend((Coin::MAX_SAFE_VALUE + 1).to_be_bytes());
    let account = |note, bytes| case::<Account>("account", note, bytes);
    let mut out = vec![
        account("nothing", vec![]),
        account("an unknown type", edit(&basic, 0, 4)),
        account(
            "the type as a varint of two bytes",
            with(&[0x80, 0], &basic[1..]),
        ),
        account("the highest balance", most),
        account("a balance that is one too high", too_much),
        account("cut off", basic[..8].to_vec()),
        account("a byte too many", with(&basic, &[0])),
        account(
            "a vesting contract that is cut off",
            vesting[..vesting.len() - 1].to_vec(),
        ),
        account(
            "a contract with an unknown hash algorithm",
            edit(&htlc, 49, 2),
        ),
        account(
            "a contract with a longer hash than there are bytes",
            edit(&htlc, 49, 4),
        ),
    ];
    let cut = staker[..staker.len() - 1].to_vec();
    out.extend(
        [
            ("unchanged", staker.clone()),
            (
                "neither with nor without a block number",
                edit(&staker, 36, 2),
            ),
            ("cut off", cut),
            ("a byte too many", with(&staker, &[0])),
        ]
        .map(|(note, bytes)| case::<Staker>("staker", note, bytes)),
    );
    let last = validator.len() - 1;
    out.extend(
        [
            ("neither retired nor not", edit(&validator, last, 2)),
            ("cut off", validator[..last].to_vec()),
        ]
        .map(|(note, bytes)| case::<Validator>("validator", note, bytes)),
    );
    out
}

/// The keys of what belongs to an address.
fn addresses(c: &Cast) -> Vec<Value> {
    [
        &c.alice,
        &c.twins[0],
        &Address::burn_address(),
        &Policy::STAKING_CONTRACT_ADDRESS,
    ]
    .map(|address| {
        json!({"address": address.to_hex(), "text": address.to_user_friendly_address(),
            "account": text(&KeyNibbles::from(address)), "staker": text(&staker_key(address)),
            "validator": text(&validator_key(address)),
            "tombstone": text(&tombstone_key(address))})
    })
    .to_vec()
}

/// Addresses as people type them, and what upstream reads.
fn typed_addresses() -> Vec<Value> {
    [
        (
            "as it is shown",
            "NQ35 7KA2 90BT 0T6M VKYK KM92 2LNA XKQF 3DXY",
        ),
        ("without spaces", "NQ357KA290BT0T6MVKYKKM922LNAXKQF3DXY"),
        (
            "with spaces elsewhere",
            " NQ 35 7KA290BT 0T6M VKYK KM92 2LNA XKQF 3DXY  ",
        ),
        ("hexadecimal", "3cd424817b06cd5ecff39d522152caf4f0f1b7df"),
        (
            "hexadecimal in capitals",
            "3CD424817B06CD5ECFF39D522152CAF4F0F1B7DF",
        ),
        ("nothing", ""),
        (
            "a character too few",
            "NQ35 7KA2 90BT 0T6M VKYK KM92 2LNA XKQF 3DX",
        ),
        (
            "two characters swapped",
            "NQ35 7KA2 90BT 0T6M VKYK KM92 2LNA XKQF 3DYX",
        ),
        (
            "another check sum",
            "NQ36 7KA2 90BT 0T6M VKYK KM92 2LNA XKQF 3DXY",
        ),
        (
            "another country",
            "NL35 7KA2 90BT 0T6M VKYK KM92 2LNA XKQF 3DXY",
        ),
        (
            "small letters",
            "nq35 7ka2 90bt 0t6m vkyk km92 2lna xkqf 3dxy",
        ),
        (
            "small letters at the end",
            "NQ35 7KA2 90BT 0T6M VKYK KM92 2LNA XKQF 3dxy",
        ),
        (
            "a letter that isn't used, with the right check sum",
            "NQ30 I000 0000 0000 0000 0000 0000 0000 0000",
        ),
        ("a tab", "NQ35\t7KA2 90BT 0T6M VKYK KM92 2LNA XKQF 3DXY"),
        (
            "hexadecimal, a byte too few",
            "3cd424817b06cd5ecff39d522152caf4f0f1b7",
        ),
    ]
    .map(|(note, text)| {
        let address = Address::from_any_str(text)
            .ok()
            .map(|address| address.to_hex());
        json!({"note": note, "text": text, "address": address,
            "error": Address::from_user_friendly_address(text).err().map(|e| variant(&e))})
    })
    .to_vec()
}

/// How much `proof` can take out of a contract in a block, if upstream lets it take anything. The
/// signatures in it can be empty, because they are checked elsewhere.
fn spendable(
    address: &Address,
    account: &Account,
    time: u64,
    proof: Vec<u8>,
) -> Result<u64, AccountError> {
    let ledger = Ledger::empty();
    let balance = account.balance();
    let mut tx = Transaction::new_basic(
        address.clone(),
        Address::burn_address(),
        balance,
        Coin::ZERO,
        NUMBER,
        NETWORK,
    );
    tx.sender_type = account.account_type();
    tx.proof = proof;
    let state = BlockState::new(NUMBER, time, 2);
    let mut reserved = ReservedBalance::new(address.clone());
    match ledger
        .accounts
        .reserve_balance(account, &tx, &mut reserved, &state, None)
    {
        Ok(()) => Ok(balance.into()),
        Err(AccountError::InsufficientFunds { balance, .. }) => Ok(balance.into()),
        Err(e) => Err(e),
    }
}

/// What can be taken out of the vesting contracts over time.
fn vesting(ledger: &Ledger, c: &Cast) -> Vec<Value> {
    let entries = ledger.entries();
    let signature = SignatureProof::from_ed25519(c.owner.public, Ed25519Signature::default());
    let mut rows = vec![];
    for address in &c.vesting {
        let account = Account::deserialize_all(&entries[&address.into()]).unwrap();
        let Account::Vesting(contract) = &account else {
            panic!()
        };
        let start = contract.start_time;
        let step = contract.time_step.min(1 << 40);
        let mut times = vec![0, start.saturating_sub(1), start, start + 1, u64::MAX];
        for steps in [1, 2, 3, 4, 9, 10, 11, 1000] {
            times.extend([
                (start + steps * step).saturating_sub(1),
                start + steps * step,
            ]);
        }
        times.sort_unstable();
        times.dedup();
        let available: Vec<_> = times
            .iter()
            .map(|&time| {
                let available =
                    spendable(address, &account, time, signature.serialize_to_vec()).unwrap();
                json!([time.to_string(), available])
            })
            .collect();
        rows.push(json!({"key": text(&KeyNibbles::from(address)), "available": available}));
    }
    rows
}

/// What can be taken out of the hashed timelocked contracts, and by whom.
fn htlc(ledger: &Ledger, c: &Cast) -> Vec<Value> {
    let entries = ledger.entries();
    let signed =
        |by: &KeyPair| SignatureProof::from_ed25519(by.public, Ed25519Signature::default());
    let mut rows = vec![];
    for address in &c.htlcs {
        let account = Account::deserialize_all(&entries[&address.into()]).unwrap();
        let Account::HTLC(contract) = &account else {
            panic!()
        };
        let mut proofs = vec![
            (
                "both".to_string(),
                OutgoingHTLCTransactionProof::EarlyResolve {
                    signature_proof_recipient: signed(&c.recipient),
                    signature_proof_sender: signed(&c.sender),
                },
            ),
            (
                "sender".to_string(),
                OutgoingHTLCTransactionProof::TimeoutResolve {
                    signature_proof_sender: signed(&c.sender),
                },
            ),
        ];
        let mut depths = vec![
            0,
            1,
            contract.hash_count / 2,
            contract.hash_count - 1,
            contract.hash_count,
        ];
        depths.sort_unstable();
        depths.dedup();
        proofs.extend(depths.into_iter().map(|hash_depth| {
            (
                format!("recipient {hash_depth}"),
                OutgoingHTLCTransactionProof::RegularTransfer {
                    hash_depth,
                    hash_root: contract.hash_root.clone(),
                    pre_image: PreImage::from(Blake2bHash([0; 32])),
                    signature_proof: signed(&c.recipient),
                },
            )
        }));
        for (who, proof) in proofs {
            for time in [TIME - 1, TIME, TIME + 1] {
                let row = match spendable(address, &account, time, proof.serialize_to_vec()) {
                    Ok(available) => json!(available),
                    Err(AccountError::InvalidForSender) => Value::Null,
                    Err(e) => panic!("{e}"),
                };
                rows.push(json!({"key": text(&KeyNibbles::from(address)), "who": who,
                    "time": time.to_string(), "available": row}));
            }
        }
    }
    rows
}

/// The first block in which each staker can retire inactive stake.
fn releases(ledger: &mut Ledger) -> Vec<Value> {
    let entries = ledger.entries();
    let stakers: Vec<Staker> = entries
        .iter()
        .filter(|(key, _)| kind(key).as_deref() == Some("01"))
        .map(|(_, bytes)| Staker::deserialize_all(bytes).unwrap())
        .filter(|staker| !staker.inactive_balance.is_zero())
        .collect();
    let policy = json!([
        Policy::genesis_block_number(),
        Policy::blocks_per_epoch(),
        Policy::JAIL_EPOCHS
    ]);
    let mut rows = vec![];
    for staker in stakers {
        let mut can_retire = |number: u32| {
            let raw = &mut ledger.accounts.env.write_transaction();
            let mut txn = raw.into();
            let store = ledger
                .accounts
                .data_store(&Policy::STAKING_CONTRACT_ADDRESS);
            let mut write = store.write(&mut txn);
            ledger
                .contract
                .clone()
                .retire_stake(
                    &mut StakingContractStoreWrite::new(&mut write),
                    &staker.address,
                    staker.inactive_balance,
                    number,
                    &mut TransactionLog::empty(),
                )
                .is_ok()
        };
        let from = (200..5000).find(|&number| can_retire(number)).unwrap();
        assert!((from..from + 300).all(&mut can_retire));
        let validator = staker.delegation.as_ref().map(validator_key);
        let jailed_from = validator
            .as_ref()
            .and_then(|key| entries.get(key))
            .and_then(|bytes| Validator::deserialize_all(bytes).unwrap().jailed_from);
        rows.push(json!({"staker": text(&staker_key(&staker.address)),
            "validator": validator.as_ref().map(text), "policy": policy,
            "inactive_from": staker.inactive_from, "jailed_from": jailed_from,
            "first_block": from}));
    }
    rows
}
