//! A synthetic network: validators whose keys we hold, and blocks built for any parent.

use std::ops::Deref;

use nimiq_block::{
    Block, MacroBlock, MacroHeader, MicroBlock, MicroHeader, MicroJustification, MultiSignature,
    SkipBlockInfo, SkipBlockProof, TendermintProof,
};
use nimiq_blockchain_interface::AbstractBlockchain;
use nimiq_bls::{AggregateSignature, KeyPair as BlsKeyPair, SigHash};
use nimiq_collections::BitSet;
use nimiq_hash::{Blake2bHash, Blake2sHash, Hash};
use nimiq_keys::{Address, KeyPair, SecureGenerate};
use nimiq_light_blockchain::LightBlockchain;
use nimiq_primitives::{
    networks::NetworkId,
    policy::Policy,
    slots_allocation::{Validator, Validators},
    TendermintIdentifier, TendermintStep, TendermintVote,
};
use nimiq_vrf::VrfSeed;
use rand::{rngs::StdRng, RngExt, SeedableRng};

use crate::recorder::Recorder;

/// What the light client believes the time is, in every scenario.
pub const NOW: u64 = 1_800_000_000_000;
pub const GENESIS_TIME: u64 = NOW - 10 * 24 * 3_600_000;
pub const NETWORK: NetworkId = NetworkId::UnitAlbatross;

pub struct Keys {
    pub address: Address,
    pub signing: KeyPair,
    pub voting: BlsKeyPair,
}

pub struct World {
    pub rng: StdRng,
    pub keys: Vec<Keys>,
}

/// Changes a block after it was built from its parent, before (`header`) it is signed.
#[derive(Default)]
pub struct Opts<'a> {
    pub micro: Option<&'a dyn Fn(&mut MicroHeader)>,
    pub r#macro: Option<&'a dyn Fn(&mut MacroHeader)>,
    /// Replaces the parent's seed in the VRF message.
    pub round: u32,
    pub justification_round: Option<u32>,
    pub signers: Option<BitSet>,
    /// Slots whose signatures go into the aggregate, when they differ from `signers`.
    pub signed_by: Option<BitSet>,
    pub sign_as: Option<usize>,
    pub elect: Option<Validators>,
    pub vrf_by: Option<usize>,
}

pub fn slot_range(n: std::ops::Range<usize>) -> BitSet {
    n.collect()
}

impl World {
    pub fn new(seed: u64, n: usize) -> World {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut keys: Vec<Keys> = (0..n)
            .map(|_| {
                let signing = KeyPair::generate(&mut rng);
                Keys {
                    address: Address::from(&signing.public),
                    signing,
                    voting: BlsKeyPair::generate(&mut rng),
                }
            })
            .collect();
        keys.sort_by(|a, b| a.address.cmp(&b.address));
        World { rng, keys }
    }

    pub fn bytes32(&mut self) -> [u8; 32] {
        self.rng.random()
    }

    /// A validator set giving each listed validator that many slots, in order.
    pub fn set(&self, spec: &[(usize, u16)]) -> Validators {
        let mut start = 0;
        let list = spec
            .iter()
            .map(|&(i, n)| {
                let k = &self.keys[i];
                let v = Validator::new(
                    k.address.clone(),
                    k.voting.public_key,
                    k.signing.public,
                    start..start + n,
                );
                start += n;
                v
            })
            .collect();
        Validators::new(list)
    }

    fn by_address(&self, address: &Address) -> &Keys {
        self.keys.iter().find(|k| &k.address == address).unwrap()
    }

    pub fn genesis(&mut self, validators: Validators, version: u16) -> Block {
        let mut header = MacroHeader {
            network: NETWORK,
            version,
            block_number: Policy::genesis_block_number(),
            timestamp: GENESIS_TIME,
            interlink: Some(vec![]),
            validators: Some(validators),
            ..Default::default()
        };
        header.state_root = Blake2bHash(self.bytes32());
        header.history_root = Blake2bHash(self.bytes32());
        Block::Macro(MacroBlock { header, justification: None, body: None })
    }

    /// Signs `hash` for every slot in `slots` and sums the signatures.
    pub fn aggregate(&self, set: &Validators, slots: &BitSet, hash: &SigHash) -> AggregateSignature {
        let mut sigs = vec![];
        for v in set.iter() {
            let n = slots.iter().filter(|s| v.slots.contains(&(*s as u16))).count() as u16;
            if n > 0 {
                let key = &self.by_address(&v.address).voting.secret_key;
                sigs.push(key.sign_hash(hash.clone()).multiply(n));
            }
        }
        AggregateSignature::from_signatures(&sigs)
    }

    /// At least a 2f+1 quorum of random slots.
    pub fn quorum(&mut self) -> BitSet {
        let n = self.rng.random_range(Policy::TWO_F_PLUS_ONE as usize..=Policy::SLOTS as usize);
        let mut slots: Vec<usize> = (0..Policy::SLOTS as usize).collect();
        for i in 0..n {
            let j = self.rng.random_range(i..slots.len());
            slots.swap(i, j);
        }
        slots[..n].iter().copied().collect()
    }

    pub fn some_slots(&mut self, max: usize) -> BitSet {
        let n = self.rng.random_range(0..=max);
        (0..n).map(|_| self.rng.random_range(0..Policy::SLOTS as usize)).collect()
    }

    fn sign_seed(&mut self, by: usize, prev: &VrfSeed, number: u32) -> VrfSeed {
        let kp = KeyPair::from(self.keys[by].signing.private.clone());
        prev.sign_next_with_rng(&kp, number, &mut self.rng)
    }

    pub fn proposer(&self, lb: &LightBlockchain, parent: &Block, offset: u32) -> usize {
        let slot = lb
            .get_proposer(parent.block_number() + 1, offset, parent.seed().entropy())
            .unwrap();
        self.keys.iter().position(|k| k.address == slot.validator.address).unwrap()
    }

    pub fn micro(&mut self, lb: &LightBlockchain, parent: &Block, o: Opts) -> Block {
        let number = parent.block_number() + 1;
        let by = self.proposer(lb, parent, number);
        let extra = self.rng.random_range(0..=32usize);
        let mut header = MicroHeader {
            network: NETWORK,
            version: parent.version(),
            block_number: number,
            timestamp: parent.timestamp() + self.rng.random_range(0..2000u64),
            parent_hash: parent.hash(),
            seed: self.sign_seed(o.vrf_by.unwrap_or(by), parent.seed(), number),
            extra_data: (0..extra).map(|_| self.rng.random()).collect(),
            state_root: Blake2bHash(self.bytes32()),
            body_root: Blake2sHash(self.bytes32()),
            diff_root: Blake2bHash(self.bytes32()),
            history_root: Blake2bHash(self.bytes32()),
            ..Default::default()
        };
        if let Some(f) = o.micro {
            f(&mut header);
        }
        let key = &self.keys[o.sign_as.unwrap_or(by)].signing;
        let signature = key.sign(header.hash().as_slice());
        Block::Micro(MicroBlock {
            header,
            justification: Some(MicroJustification::Micro(signature)),
            body: None,
        })
    }

    pub fn skip(&mut self, lb: &LightBlockchain, parent: &Block, o: Opts) -> Block {
        let number = parent.block_number() + 1;
        let mut header = MicroHeader {
            network: NETWORK,
            version: parent.version(),
            block_number: number,
            timestamp: parent.timestamp() + Policy::MIN_PRODUCER_TIMEOUT,
            parent_hash: parent.hash(),
            seed: parent.seed().clone(),
            state_root: Blake2bHash(self.bytes32()),
            body_root: Blake2sHash(self.bytes32()),
            diff_root: Blake2bHash(self.bytes32()),
            history_root: Blake2bHash(self.bytes32()),
            ..Default::default()
        };
        if let Some(f) = o.micro {
            f(&mut header);
        }
        let info = SkipBlockInfo {
            network_id: header.network,
            block_number: header.block_number,
            vrf_entropy: parent.seed().entropy(),
        };
        let hash = info.signing_hash(&header.state_root, header.version);
        let signers = o.signers.unwrap_or_else(|| self.quorum());
        let signed_by = o.signed_by.unwrap_or_else(|| signers.clone());
        let set = lb.current_validators().unwrap();
        let sig = MultiSignature::new(self.aggregate(set, &signed_by, &hash), signers);
        Block::Micro(MicroBlock {
            header,
            justification: Some(MicroJustification::Skip(SkipBlockProof { sig })),
            body: None,
        })
    }

    /// A checkpoint or election block at `number`, on top of `parent` (which may be a macro block
    /// further back when macro syncing).
    pub fn macro_at(&mut self, lb: &LightBlockchain, parent: &Block, number: u32, o: Opts) -> Block {
        let election = Policy::is_election_block_at(number);
        let immediate = parent.block_number() + 1 == number;
        let by = if immediate { self.proposer(lb, parent, o.round) } else { 0 };
        let validators = election.then(|| {
            o.elect.clone().unwrap_or_else(|| lb.current_validators().unwrap().clone())
        });
        let extra = self.rng.random_range(0..=32usize);
        let mut header = MacroHeader {
            network: NETWORK,
            version: parent.version(),
            block_number: number,
            round: o.round,
            timestamp: parent.timestamp() + self.rng.random_range(0..2000u64),
            parent_hash: if immediate { parent.hash() } else { Blake2bHash(self.bytes32()) },
            parent_election_hash: lb.election_head_hash(),
            interlink: election.then(|| lb.election_head().get_next_interlink().unwrap()),
            seed: self.sign_seed(o.vrf_by.unwrap_or(by), parent.seed(), number),
            extra_data: (0..extra).map(|_| self.rng.random()).collect(),
            state_root: Blake2bHash(self.bytes32()),
            body_root: Blake2sHash(self.bytes32()),
            diff_root: Blake2bHash(self.bytes32()),
            history_root: Blake2bHash(self.bytes32()),
            validators,
            next_batch_initial_punished_set: self.some_slots(60),
            ..Default::default()
        };
        if let Some(f) = o.r#macro {
            f(&mut header);
        }
        let mut block = MacroBlock { header, justification: None, body: None };
        let vote = TendermintVote {
            proposal_hash: Some(block.hash_blake2s()),
            id: TendermintIdentifier {
                network: block.header.network,
                block_number: block.header.block_number,
                step: TendermintStep::PreCommit,
                round_number: o.round,
            },
        };
        let hash: SigHash = vote.hash();
        let signers = o.signers.unwrap_or_else(|| self.quorum());
        let signed_by = o.signed_by.unwrap_or_else(|| signers.clone());
        let set = lb.current_validators().unwrap();
        let sig = MultiSignature::new(self.aggregate(set, &signed_by, &hash), signers);
        block.justification =
            Some(TendermintProof { round: o.justification_round.unwrap_or(o.round), sig });
        Block::Macro(block)
    }

    /// The next valid block on `parent`: macro where one is due, else micro or skip.
    pub fn next(&mut self, lb: &LightBlockchain, parent: &Block, skip: bool) -> Block {
        let number = parent.block_number() + 1;
        if Policy::is_macro_block_at(number) {
            self.macro_at(lb, parent, number, Opts::default())
        } else if skip {
            self.skip(lb, parent, Opts::default())
        } else {
            self.micro(lb, parent, Opts::default())
        }
    }
}

impl Recorder {
    /// Extends the chain with `n` valid blocks.
    pub fn extend(&mut self, w: &mut World, n: u32, skip_every: u32) {
        for i in 0..n {
            let head = self.head();
            let skip = skip_every > 0 && i % skip_every == skip_every - 1;
            let block = w.next(self.light.read().deref(), &head, skip);
            assert_eq!(self.push("", &block), "Extended");
        }
    }
}
