//! A full node and a light client on the same chain: what the node answers when it is asked for
//! transactions, and which of them upstream's light client believes. Some nodes lie.

use std::{str::FromStr, sync::Arc};

use futures::StreamExt;
use nimiq_block::{
    Block, BlockInclusionProof, EquivocationProof, ForkProof, MacroBlock, MicroJustification,
};
use nimiq_blockchain::{
    interface::HistoryInterface, BlockProducer, Blockchain, BlockchainConfig, HistoryStoreIndex,
};
use nimiq_blockchain_interface::{AbstractBlockchain, PushResult};
use nimiq_consensus::{
    messages::{
        RequestBlocksProof, RequestTransactionReceiptsByAddress, RequestTransactionsProof,
        ResponseBlocksProof, ResponseBlocksProofError, ResponseTransactionsProof,
    },
    sync::syncer_proxy::SyncerProxy,
    BlsCache, Consensus,
};
use nimiq_database::{
    mdbx::MdbxDatabase,
    traits::{Database, WriteTransaction},
};
use nimiq_genesis::NetworkInfo;
use nimiq_hash::Blake2bHash;
use nimiq_keys::{Address, KeyPair, PrivateKey};
use nimiq_light_blockchain::LightBlockchain;
use nimiq_mmr::mmr::proof::Proof;
use nimiq_network_interface::{
    network::Network,
    request::{Handle, Request, RequestCommon, RequestSerialize},
};
use nimiq_network_mock::{MockHub, MockNetwork, MockPeerId};
use nimiq_primitives::policy::Policy;
use nimiq_test_utils::{
    block_production::TemporaryBlockProducer,
    blockchain::{sign_macro_block, signing_key, validator_address, voting_key, REWARD_KEY},
};
use nimiq_transaction::{
    historic_transaction::{HistoricTransaction, HistoricTransactionData, RewardEvent},
    history_proof::HistoryTreeProof,
    ExecutedTransaction, Transaction,
};
use nimiq_transaction_builder::TransactionBuilder;
use nimiq_utils::{spawn, time::OffsetTime};
use parking_lot::{Mutex, RwLock};
use rand::{rngs::StdRng, SeedableRng};
use serde_json::{json, Value};
use tokio::runtime::Runtime;

use crate::{
    history::{copy, describe, in_block, pow_transactions, tree},
    messages::{describe_request, response_payload, Content},
    recorder::{variant, Recorder},
    transactions::coin,
    world::{World, NETWORK, NOW},
};

type Chain = Arc<RwLock<Blockchain>>;
type ProofAnswer = <RequestTransactionsProof as RequestCommon>::Response;
type BlocksAnswer = <RequestBlocksProof as RequestCommon>::Response;

/// The lookups, some answers of the node alone, and the light client's chain.
pub fn fixtures() -> (Vec<Value>, Vec<Value>, Value) {
    let old = pow_transactions(&mut World::new(62, 1));
    let mut node = Node::new(&old);
    let client = Recorder::new(NETWORK, &node.genesis, NOW);
    let p = Payments::new(&mut node);
    let mut lab = Lab {
        runtime: Runtime::new().unwrap(),
        node,
        client,
        steps: 0,
        lookups: vec![],
    };
    for epoch in 1..=7 {
        lab.give(election(epoch), true);
    }
    lab.give(checkpoint(8, 1), true);
    lab.give(checkpoint(8, 2), true);
    for number in 1..=7 {
        lab.give(checkpoint(8, 2) + number, false);
    }

    // The node is two blocks ahead of the client.
    honest(&mut lab, &old, &p);
    lies(&mut lab, &p);
    let answers = answers(&lab.node, &p);
    ahead(&mut lab, &p);
    (lab.lookups, answers, lab.client.finish("history"))
}

fn election(epoch: u32) -> u32 {
    Policy::election_block_of(epoch).unwrap()
}

/// The block that ends a batch of an epoch. Batch 0 is the election block before it.
fn checkpoint(epoch: u32, batch: u32) -> u32 {
    election(epoch - 1) + batch * Policy::blocks_per_batch()
}

/// A history node that makes the blocks itself.
struct Node {
    maker: TemporaryBlockProducer,
    genesis: Block,
    rng: StdRng,
    rich: KeyPair,
    /// Someone who is paid now and then, and pays once.
    friend: KeyPair,
}

impl Node {
    /// A node that also has the transactions from before the genesis block.
    fn new(old: &[HistoricTransaction]) -> Node {
        let volatile = || MdbxDatabase::new_volatile(Default::default()).unwrap();
        let before = volatile();
        let store = HistoryStoreIndex::new(before.clone(), NETWORK);
        let mut txn = before.write_transaction();
        for block in old.chunk_by(|a, b| a.block_number == b.block_number) {
            store
                .add_to_history_for_epoch(&mut txn, 0, block[0].block_number, block)
                .unwrap();
        }
        txn.commit();

        let info = NetworkInfo::from_network_id(NETWORK);
        let genesis = with_root(&info.genesis_block(), &tree(old).get_root().unwrap());
        let blockchain = Blockchain::with_genesis_merged(
            volatile(),
            Some(before),
            BlockchainConfig::default(),
            Arc::new(OffsetTime::new()),
            NETWORK,
            genesis.clone(),
            info.genesis_accounts(),
        )
        .unwrap();
        Node {
            maker: TemporaryBlockProducer {
                blockchain: Arc::new(RwLock::new(blockchain)),
                producer: BlockProducer::new(signing_key(), voting_key()),
            },
            genesis,
            rng: StdRng::seed_from_u64(61),
            rich: KeyPair::from(PrivateKey::from_str(REWARD_KEY).unwrap()),
            friend: KeyPair::from(PrivateKey::from_str(&"51".repeat(32)).unwrap()),
        }
    }

    fn chain(&self) -> &Chain {
        &self.maker.blockchain
    }

    fn head(&self) -> u32 {
        self.chain().read().block_number()
    }

    /// The block without its body, as light clients get it.
    fn block(&self, number: u32) -> Block {
        self.chain()
            .read()
            .get_block_at(number, false, None)
            .unwrap()
    }

    fn micro(&mut self, txs: Vec<Transaction>, forks: Vec<EquivocationProof>, skip: bool) {
        let skip = skip.then(|| self.maker.create_skip_block_proof());
        let pause = if skip.is_some() {
            Policy::MIN_PRODUCER_TIMEOUT
        } else {
            1000
        };
        let blockchain = self.maker.blockchain.read();
        let time = blockchain.timestamp() + pause;
        let block = self.maker.producer.next_micro_block_with_rng(
            &blockchain,
            time,
            forks,
            txs,
            vec![],
            skip,
            &mut self.rng,
        );
        drop(blockchain);
        self.push(Block::Micro(block.unwrap()));
    }

    /// Makes empty blocks, or macro blocks where they are due, up to a height.
    fn go_to(&mut self, number: u32) {
        while self.head() < number {
            if !Policy::is_macro_block_at(self.head() + 1) {
                self.micro(vec![], vec![], false);
                continue;
            }
            let blockchain = self.maker.blockchain.read();
            let time = blockchain.timestamp() + 1000;
            let proposal = self.maker.producer.next_macro_block_proposal_with_rng(
                &blockchain,
                time,
                0,
                vec![],
                None,
                &mut self.rng,
            );
            drop(blockchain);
            let proposal = proposal.unwrap();
            let block = sign_macro_block(&voting_key(), proposal.header, proposal.body);
            self.push(Block::Macro(block));
        }
    }

    fn push(&self, block: Block) {
        assert_eq!(self.maker.push(block), Ok(PushResult::Extended));
    }

    /// Puts a payment to the friend into the block at a height, and returns it.
    fn pay_at(&mut self, number: u32, value: u64, message: &str) -> HistoricTransaction {
        self.go_to(number - 1);
        let tx = TransactionBuilder::new_basic_with_data(
            &self.rich,
            Address::from(&self.friend.public),
            message.as_bytes().to_vec(),
            coin(value),
            coin(2),
            self.head(),
            NETWORK,
        );
        self.micro(vec![tx.unwrap()], vec![], false);
        self.last_of(number)
    }

    /// What the history has of a block.
    fn history(&self, number: u32) -> Vec<HistoricTransaction> {
        let blockchain = self.chain().read();
        blockchain
            .history_store
            .get_block_transactions(number, None)
    }

    fn last_of(&self, number: u32) -> HistoricTransaction {
        self.history(number).pop().unwrap()
    }

    /// Reports that the validator made a second block at a height.
    fn report_fork(&mut self, number: u32) {
        let Block::Micro(block) = self.block(number) else {
            panic!()
        };
        let Some(MicroJustification::Micro(first)) = block.justification else {
            panic!()
        };
        let mut other = copy(&block.header);
        other.timestamp += 1;
        let second = signing_key().sign(other.hash().as_slice());
        let proof = ForkProof::new(validator_address(), block.header, first, other, second);
        self.micro(vec![], vec![proof.into()], false);
    }
}

/// Transactions that are looked for. Most are in the third batch of their epoch.
struct Payments {
    /// Four in the first epoch. The third is the only one from the friend, and the last failed.
    first: HistoricTransaction,
    message: HistoricTransaction,
    back: HistoricTransaction,
    failed: HistoricTransaction,
    third: HistoricTransaction,
    fourth: HistoricTransaction,
    seventh: HistoricTransaction,
    /// In the first, second and third batch of the epoch that the client is in.
    early: HistoricTransaction,
    later: HistoricTransaction,
    recent: HistoricTransaction,
    /// In the client's last block.
    last: HistoricTransaction,
    /// In a block that the client doesn't have yet.
    next: HistoricTransaction,
}

impl Payments {
    fn new(node: &mut Node) -> Payments {
        let first = node.pay_at(checkpoint(1, 2) + 5, 1_000_000, "");
        let message = node.pay_at(checkpoint(1, 2) + 9, 1_000_000, "for the bike");
        node.go_to(checkpoint(1, 2) + 11);
        let back = TransactionBuilder::new_basic(
            &node.friend,
            Address::from(&node.rich.public),
            coin(300_000),
            coin(1),
            node.head(),
            NETWORK,
        );
        node.micro(vec![back.unwrap()], vec![], false);
        let back = node.last_of(node.head());
        // More than there is, so only the fee is paid.
        let failed = node.pay_at(checkpoint(1, 2) + 13, 2_000_000_000_000_000, "too much");
        assert!(failed.unwrap_basic().failed());
        Payments {
            first,
            message,
            back,
            failed,
            third: node.pay_at(checkpoint(3, 2) + 5, 3, ""),
            fourth: node.pay_at(checkpoint(4, 2) + 5, 4, ""),
            seventh: node.pay_at(checkpoint(7, 2) + 5, 7, ""),
            early: node.pay_at(checkpoint(8, 0) + 5, 81, ""),
            later: node.pay_at(checkpoint(8, 1) + 5, 82, ""),
            recent: node.pay_at(checkpoint(8, 2) + 5, 83, ""),
            last: node.pay_at(checkpoint(8, 2) + 7, 84, ""),
            next: node.pay_at(checkpoint(8, 2) + 9, 85, ""),
        }
    }
}

type Answer<R> = Box<dyn Fn(&R) -> <R as RequestCommon>::Response + Send + Sync>;

/// What a node says to requests.
struct Peer {
    proof: Answer<RequestTransactionsProof>,
    blocks: Answer<RequestBlocksProof>,
}

/// What a node with this chain says to a request.
fn ask<R: Request + Handle<MockNetwork, Chain>>(chain: &Chain, request: &R) -> R::Response {
    request.handle(MockPeerId::from(0), chain)
}

impl Peer {
    fn honest(chain: &Chain) -> Peer {
        let (a, b) = (Arc::clone(chain), Arc::clone(chain));
        Peer {
            proof: Box::new(move |r| ask(&a, r)),
            blocks: Box::new(move |r| ask(&b, r)),
        }
    }

    fn with_proof(
        self,
        proof: impl Fn(&RequestTransactionsProof) -> ProofAnswer + Send + Sync + 'static,
    ) -> Peer {
        Peer {
            proof: Box::new(proof),
            ..self
        }
    }

    fn with_blocks(
        self,
        blocks: impl Fn(&RequestBlocksProof) -> BlocksAnswer + Send + Sync + 'static,
    ) -> Peer {
        Peer {
            blocks: Box::new(blocks),
            ..self
        }
    }

    /// A node that answers another question.
    fn confusing(
        chain: &Chain,
        change: impl Fn(&mut RequestTransactionsProof) + Send + Sync + 'static,
    ) -> Peer {
        let other = Arc::clone(chain);
        Peer::honest(chain).with_proof(move |r| {
            let mut r = r.clone();
            change(&mut r);
            ask(&other, &r)
        })
    }

    /// A node that changes the proof that it would give.
    fn changing(
        chain: &Chain,
        change: impl Fn(&mut ResponseTransactionsProof) + Send + Sync + 'static,
    ) -> Peer {
        let other = Arc::clone(chain);
        Peer::honest(chain).with_proof(move |r| {
            ask(&other, r).map(|mut answer| {
                change(&mut answer);
                answer
            })
        })
    }

    /// A node that says that `tx` is the only transaction in the tree that belongs to `block`.
    fn inventing(chain: &Chain, tx: &HistoricTransaction, block: Block) -> Peer {
        let tx = tx.clone();
        Peer::honest(chain).with_proof(move |_| {
            Ok(ResponseTransactionsProof {
                proof: invented(&tx).0,
                block: block.clone(),
            })
        })
    }
}

type Wanted = Vec<(Blake2bHash, Option<u32>)>;

/// Lets a node answer all requests of one kind, and writes them down.
fn serve<R: Request>(net: &Arc<MockNetwork>, answer: Answer<R>, log: &Arc<Mutex<Vec<Value>>>) {
    let (net, log) = (Arc::clone(net), Arc::clone(log));
    let mut requests = net.receive_requests::<R>();
    spawn(async move {
        while let Some((request, id, _)) = requests.next().await {
            let answer = answer(&request);
            let exchange = json!({"request": hex::encode(request.serialize_request()),
                "response": hex::encode(response_payload::<R>(&answer))});
            log.lock().push(exchange);
            net.respond::<R>(id, answer).await.unwrap();
        }
    });
}

/// Lets upstream's light client ask a node for transactions. Returns the ones that it believes in,
/// or its error, and what went over the network.
fn upstream_lookup(
    runtime: &Runtime,
    light: &Arc<RwLock<LightBlockchain>>,
    wanted: &Wanted,
    peer: Peer,
) -> (Result<Vec<HistoricTransaction>, String>, Vec<Value>) {
    let log = Arc::default();
    let result = runtime.block_on(async {
        let mut hub = MockHub::default();
        let (theirs, ours) = (Arc::new(hub.new_network()), Arc::new(hub.new_network()));
        serve(&theirs, peer.proof, &log);
        serve(&theirs, peer.blocks, &log);
        theirs.dial_mock(&ours);
        let syncer = SyncerProxy::new_light(
            Arc::clone(light).into(),
            Arc::clone(&ours),
            Arc::new(Mutex::new(BlsCache::new_test())),
            ours.subscribe_events(),
        )
        .await;
        let consensus = Consensus::from_network(Arc::clone(light).into(), ours, syncer);
        let proxy = consensus.proxy();
        proxy
            .prove_transactions_from_receipts(wanted.clone(), 1)
            .await
    });
    let log = log.lock().clone();
    (result.map_err(|e| variant(&e)), log)
}

/// The node, the light client, and what was looked up so far.
struct Lab {
    runtime: Runtime,
    node: Node,
    client: Recorder,
    /// How many blocks the client has been given.
    steps: usize,
    lookups: Vec<Value>,
}

impl Lab {
    /// Gives the client a block of the node's.
    fn give(&mut self, number: u32, jump: bool) {
        let block = self.node.block(number);
        let result = if jump {
            self.client.push_macro("", &block)
        } else {
            self.client.push("", &block)
        };
        assert_eq!(result, "Extended");
        self.steps += 1;
    }

    fn lookup(&mut self, note: &str, wanted: Wanted, peer: Peer) {
        let (result, exchanges) = upstream_lookup(&self.runtime, &self.client.light, &wanted, peer);
        // Upstream returns them in no particular order within a block.
        let mut found: Vec<_> = result
            .iter()
            .flatten()
            .map(|tx| (tx.block_number, tx.tx_hash().to_hex()))
            .collect();
        found.sort();
        let wanted: Vec<_> = wanted.iter().map(|(h, n)| json!([h.to_hex(), n])).collect();
        let lookup = json!({"note": note, "steps": self.steps, "wanted": wanted,
            "exchanges": exchanges, "error": result.as_ref().err(),
            "found": found.iter().map(|(n, h)| json!([h, n])).collect::<Vec<_>>()});
        self.lookups.push(lookup);
    }

    fn honest(&mut self, note: &str, wanted: Wanted) {
        let peer = Peer::honest(self.node.chain());
        self.lookup(note, wanted, peer);
    }

    fn changed(
        &mut self,
        note: &str,
        wanted: Wanted,
        change: impl Fn(&mut ResponseTransactionsProof) + Send + Sync + 'static,
    ) {
        let peer = Peer::changing(self.node.chain(), change);
        self.lookup(note, wanted, peer);
    }
}

fn hash_of(tx: &HistoricTransaction) -> Blake2bHash {
    tx.tx_hash().into()
}

fn at(tx: &HistoricTransaction) -> (Blake2bHash, Option<u32>) {
    (hash_of(tx), Some(tx.block_number))
}

fn anywhere(tx: &HistoricTransaction) -> (Blake2bHash, Option<u32>) {
    (hash_of(tx), None)
}

/// A hash that nothing has.
fn unknown() -> Blake2bHash {
    Blake2bHash([9; 32])
}

/// A proof that a transaction which nobody made is the only one in a tree of its own, and the
/// tree's root.
fn invented(tx: &HistoricTransaction) -> (HistoryTreeProof, Blake2bHash) {
    let history = vec![tx.clone()];
    let root = tree(&history).get_root().unwrap();
    let proof = Proof {
        mmr_size: 1,
        nodes: vec![],
    };
    let proof = HistoryTreeProof {
        proof,
        positions: vec![0],
        history,
    };
    (proof, root)
}

/// The block with another history root.
fn with_root(block: &Block, root: &Blake2bHash) -> Block {
    let mut block = block.clone();
    match &mut block {
        Block::Macro(b) => b.header.history_root = root.clone(),
        Block::Micro(b) => b.header.history_root = root.clone(),
    }
    copy(&block)
}

/// Questions to a node that says what it knows.
fn honest(lab: &mut Lab, old: &[HistoricTransaction], p: &Payments) {
    lab.honest("in this batch", vec![at(&p.recent)]);
    lab.honest("in the last block", vec![at(&p.last)]);
    lab.honest("two of this batch", vec![at(&p.last), at(&p.recent)]);
    lab.honest("in a finished batch of this epoch", vec![at(&p.later)]);
    lab.honest("in an earlier batch of this epoch", vec![at(&p.early)]);
    let paid = lab.node.last_of(checkpoint(8, 2));
    lab.honest("a reward in the last checkpoint block", vec![at(&paid)]);
    lab.honest("in the last epoch", vec![at(&p.seventh)]);
    let paid = lab.node.last_of(election(7));
    lab.honest("a reward in the last election block", vec![at(&paid)]);
    lab.honest(
        "in an epoch that the last election block names",
        vec![at(&p.fourth)],
    );
    lab.honest("in an epoch that needs one more block", vec![at(&p.third)]);
    lab.honest("in an epoch that needs two more blocks", vec![at(&p.first)]);
    lab.honest(
        "three of the same old epoch",
        vec![at(&p.message), at(&p.first), at(&p.back)],
    );
    lab.honest("a failed one", vec![at(&p.failed)]);
    let old_reward = lab.node.last_of(election(3));
    lab.honest("a reward in an old election block", vec![at(&old_reward)]);
    lab.honest("before genesis", vec![at(&old[1])]);
    lab.honest("two before genesis", vec![at(&old[0]), at(&old[3])]);
    lab.honest("a reward before genesis", vec![at(&old[4])]);

    for (note, tx) in [
        ("this batch", &p.recent),
        ("a finished batch of this epoch", &p.later),
        ("the last epoch", &p.seventh),
        ("an old epoch", &p.first),
        ("a failed one", &p.failed),
        ("before genesis", &old[1]),
        ("a reward in an old election block", &old_reward),
        ("after the client's last block", &p.next),
    ] {
        lab.honest(&format!("without its number: {note}"), vec![anywhere(tx)]);
    }
    lab.honest("without its number: unknown", vec![(unknown(), None)]);
    let recent = Some(p.recent.block_number);
    let first = Some(p.first.block_number);
    lab.honest("unknown, this batch", vec![(unknown(), recent)]);
    lab.honest("unknown, an old epoch", vec![(unknown(), first)]);
    lab.honest(
        "one known and one unknown",
        vec![at(&p.first), (unknown(), first)],
    );
    lab.honest("after the client's last block", vec![at(&p.next)]);
    lab.honest(
        "another block of the same epoch",
        vec![(hash_of(&p.first), Some(p.message.block_number))],
    );
    lab.honest("a block of another epoch", vec![(hash_of(&p.third), first)]);
}

/// The same with nodes that lie, or answer something else.
fn lies(lab: &mut Lab, p: &Payments) {
    let chain = &Arc::clone(lab.node.chain());
    let head = p.last.block_number;
    let reward = RewardEvent {
        validator_address: validator_address(),
        reward_address: Address::from(&lab.node.friend.public),
        value: coin(1_000_000_000),
    };
    let lie = in_block(
        p.recent.block_number,
        HistoricTransactionData::Reward(reward),
    );
    let old_lie = HistoricTransaction {
        block_number: p.first.block_number,
        ..lie.clone()
    };
    let mut forged = p.recent.clone();
    let mut inner = p.recent.unwrap_basic().get_raw_transaction().clone();
    inner.value = coin(1_000_000_000);
    forged.data = HistoricTransactionData::Basic(ExecutedTransaction::Ok(inner));

    let real = hash_of(&p.recent);
    let ask_for_real = move |r: &mut RequestTransactionsProof| r.hashes = vec![real.clone()];
    let wanted = vec![at(&forged)];
    let peer = Peer::confusing(chain, ask_for_real.clone());
    lab.lookup(
        "lie: another transaction of the chain",
        wanted.clone(),
        peer,
    );
    let honest = Arc::clone(chain);
    let peer = Peer::honest(chain).with_proof(move |r| {
        let mut r = r.clone();
        ask_for_real(&mut r);
        ask(&honest, &r).map(|mut answer| {
            answer.proof.history[0] = forged.clone();
            answer
        })
    });
    lab.lookup(
        "lie: a changed value in the proof of a real one",
        wanted,
        peer,
    );

    // An invented tree, with a block that fits.
    let invent = |tx: &HistoricTransaction, block: Block| {
        Peer::inventing(chain, tx, with_root(&block, &invented(tx).1))
    };
    for (note, tx, number) in [
        ("lie: a false last block", &lie, head),
        ("lie: a false block after the last one", &lie, head + 1),
        ("lie: a false checkpoint block", &lie, checkpoint(8, 2)),
        ("lie: a false last election block", &old_lie, election(7)),
        ("lie: a false old election block", &old_lie, election(1)),
        ("lie: a false genesis block", &old_lie, election(0)),
    ] {
        let peer = invent(tx, lab.node.block(number));
        lab.lookup(note, vec![at(tx)], peer);
    }
    // Nodes don't keep old micro blocks, so this one is false in every respect.
    let mut micro = lab.node.block(head);
    micro.unwrap_micro_ref_mut().header.block_number = p.first.block_number;
    let peer = invent(&old_lie, micro);
    lab.lookup("lie: an old micro block", vec![at(&old_lie)], peer);
    // An invented tree, with a real block.
    for number in [
        head,
        checkpoint(8, 2),
        election(7),
        election(1),
        election(0),
    ] {
        let peer = Peer::inventing(chain, &lie, lab.node.block(number));
        lab.lookup("lie: a real block that does not fit", vec![at(&lie)], peer);
    }
    // A false election block, and another false one that names it.
    let target = with_root(&lab.node.block(election(1)), &invented(&old_lie).1);
    let mut hop = lab.node.block(election(2));
    hop.unwrap_macro_ref_mut().header.parent_election_hash = target.hash();
    let hops = [lab.node.block(election(4)), copy(&hop)].map(Block::unwrap_macro);
    let peer =
        invent(&old_lie, target).with_blocks(move |_| Ok(blocks_proof(hops.clone().to_vec())));
    lab.lookup(
        "lie: a false old block and one that names it",
        vec![at(&old_lie)],
        peer,
    );

    let first = vec![at(&p.first)];
    let peer = Peer::honest(chain).with_blocks(|_| Ok(blocks_proof(vec![])));
    lab.lookup("lie: no blocks for an old epoch", first.clone(), peer);
    let peer =
        Peer::honest(chain).with_blocks(|_| Err(ResponseBlocksProofError::BadBlockNumber(328)));
    lab.lookup("no blocks for an old epoch", first.clone(), peer);
    let honest = Arc::clone(chain);
    let peer = Peer::honest(chain).with_blocks(move |r| {
        ask(&honest, r).map(|mut answer| {
            answer.proof.proof.pop();
            answer
        })
    });
    lab.lookup("lie: a block missing for an old epoch", first.clone(), peer);
    lab.changed("a block without its signatures", first.clone(), |a| {
        a.block.unwrap_macro_ref_mut().justification = None;
    });
    lab.changed("lie: an old block with another time", first.clone(), |a| {
        let header = &mut a.block.unwrap_macro_ref_mut().header;
        header.timestamp += 1;
        header.cached_hash = None;
    });
    lab.changed("lie: a node of the tree changed", first.clone(), |a| {
        a.proof.proof.nodes[0].0[0] ^= 1;
    });
    lab.changed("lie: another position", first.clone(), |a| {
        a.proof.positions[0] += 1;
    });

    // Right, but not what was asked for.
    let both = vec![hash_of(&p.message), hash_of(&p.first)];
    let peer = Peer::confusing(chain, move |r| r.hashes = both.clone());
    lab.lookup("one that nobody asked for", first, peer);
    for (note, tx, number) in [
        (
            "against its own block instead of the last one",
            &p.recent,
            p.recent.block_number,
        ),
        (
            "against a block that the client doesn't have yet",
            &p.recent,
            head + 2,
        ),
        (
            "against an earlier checkpoint block",
            &p.early,
            checkpoint(8, 1),
        ),
        (
            "against the last block instead of the checkpoint block",
            &p.early,
            head,
        ),
    ] {
        let peer = Peer::confusing(chain, move |r| r.block_number = Some(number));
        lab.lookup(note, vec![at(tx)], peer);
    }
}

fn blocks_proof(blocks: Vec<MacroBlock>) -> ResponseBlocksProof {
    ResponseBlocksProof {
        proof: BlockInclusionProof { proof: blocks },
    }
}

/// Nodes that are further ahead of the client, which follows from time to time.
fn ahead(lab: &mut Lab, p: &Payments) {
    // A batch ahead.
    let head = p.last.block_number;
    lab.node.go_to(checkpoint(8, 3) + 4);
    lab.honest("this batch, a batch later", vec![at(&p.recent)]);
    lab.honest("a finished batch, a batch later", vec![at(&p.later)]);
    lab.honest(
        "without its number: this batch, a batch later",
        vec![anywhere(&p.recent)],
    );
    lab.honest(
        "without its number: a finished batch, a batch later",
        vec![anywhere(&p.later)],
    );
    for number in head + 1..=checkpoint(8, 3) + 4 {
        lab.give(number, false);
    }
    let end = lab.node.pay_at(checkpoint(8, 3) + 5, 86, "");
    lab.give(checkpoint(8, 3) + 5, false);
    lab.node.pay_at(checkpoint(8, 3) + 7, 87, "");
    lab.honest("next to last batch", vec![at(&p.recent)]);

    // In the next epoch, whose first block has no transactions.
    lab.node.go_to(election(8) + 1);
    lab.honest(
        "this batch, but the node is in the next epoch",
        vec![at(&end)],
    );
    lab.honest(
        "a finished batch, but the node is in the next epoch",
        vec![at(&p.recent)],
    );
    lab.honest(
        "without its number, but the node is in the next epoch",
        vec![anywhere(&p.recent)],
    );
    lab.honest(
        "an old epoch, but the node is in the next epoch",
        vec![at(&p.first)],
    );

    // That epoch has a fork and a skip block.
    let ninth = lab.node.pay_at(election(8) + 6, 9, "");
    lab.node.report_fork(election(8) + 3);
    let reported = lab.node.history(election(8) + 7);
    lab.node.micro(vec![], vec![], true);
    let skipped = lab.node.history(election(8) + 8);
    lab.honest(
        "this batch, but the node is well into the next epoch",
        vec![at(&end)],
    );
    lab.node.go_to(checkpoint(9, 1) + 2);
    lab.honest(
        "this batch, but the node is a batch into the next epoch",
        vec![at(&end)],
    );
    lab.give(election(8), true);
    for number in election(8) + 1..=checkpoint(9, 1) + 2 {
        lab.give(number, false);
    }
    lab.honest(
        "an equivocation and what follows from it",
        reported.iter().map(at).collect(),
    );
    lab.honest("a penalty", skipped.iter().map(at).collect());
    lab.honest("this epoch", vec![at(&ninth)]);
    lab.honest("what was this epoch before", vec![at(&p.recent), at(&end)]);
    lab.honest(
        "no more transactions in this batch",
        vec![(unknown(), Some(checkpoint(9, 1) + 1))],
    );
}

/// What the node says to requests, whoever asks.
fn answers(node: &Node, p: &Payments) -> Vec<Value> {
    fn answered<R: Request + Handle<MockNetwork, Chain>>(
        note: &str,
        chain: &Chain,
        request: R,
        content: Content<R>,
    ) -> Value {
        let answer = ask(chain, &request);
        let payload = response_payload::<R>(&answer);
        let content = content(answer);
        json!({"note": note, "request": describe_request(&request),
            "response": hex::encode(payload), "error": content.as_ref().err(),
            "content": content.as_ref().ok()})
    }

    let chain = node.chain();
    let friend = Address::from(&node.friend.public);
    let mut out = vec![];

    let mut receipts = |note: &str, address: &Address, max, start_at| {
        let r = RequestTransactionReceiptsByAddress {
            address: address.clone(),
            max,
            start_at,
        };
        out.push(answered(note, chain, r, |r| {
            Ok(r.receipts
                .iter()
                .map(|(h, n)| json!([h.to_hex(), n]))
                .collect())
        }));
    };
    receipts("all", &friend, None, None);
    receipts("the last three", &friend, Some(3), None);
    let later = Some(hash_of(&p.later));
    receipts("those before one", &friend, Some(3), later);
    let start = Some(unknown());
    receipts("those before an unknown one", &friend, None, start);
    receipts("none wanted", &friend, Some(0), None);
    receipts("nobody's", &Address::from([9; 20]), None, None);

    let mut proof = |note: &str, chain: &Chain, hashes, block_number| {
        let r = RequestTransactionsProof {
            hashes,
            block_number,
        };
        out.push(answered(note, chain, r, |r| {
            let r = r.map_err(|e| format!("{e:?}"))?;
            Ok(
                json!({"block": block_of(&r.block), "size": r.proof.proof.mmr_size,
                "nodes": r.proof.proof.nodes.iter().map(|n| n.to_hex()).collect::<Vec<_>>(),
                "positions": r.proof.positions,
                "history": r.proof.history.iter().map(describe).collect::<Vec<_>>()}),
            )
        }));
    };
    let old = || vec![hash_of(&p.first)];
    let recent = || vec![hash_of(&p.recent)];
    let nothing = || vec![unknown()];
    let head = node.head();
    proof("an old one", chain, old(), Some(election(1)));
    let later = vec![hash_of(&p.later)];
    proof("a finished batch", chain, later, Some(checkpoint(8, 2)));
    proof("the last block", chain, recent(), Some(head));
    proof(
        "a block before the last one",
        chain,
        recent(),
        Some(head - 1),
    );
    let before = Some(p.recent.block_number - 1);
    proof("a block before the transaction's", chain, recent(), before);
    proof("none", chain, vec![], Some(head));
    proof("too many", chain, vec![unknown(); 256], Some(head));
    proof("a later block", chain, recent(), Some(head + 1));
    let number = Some(checkpoint(1, 3));
    proof("a checkpoint block of an old epoch", chain, old(), number);
    let number = Some(p.first.block_number);
    proof("a micro block of an old batch", chain, old(), number);
    proof("an unknown one", chain, nothing(), Some(election(1)));
    proof("an unknown one, without a number", chain, nothing(), None);
    proof("a block that is not there", chain, nothing(), Some(127));

    let without = Blockchain::new(
        MdbxDatabase::new_volatile(Default::default()).unwrap(),
        BlockchainConfig {
            index_history: false,
            ..Default::default()
        },
        NETWORK,
        Arc::new(OffsetTime::new()),
    );
    let without = Arc::new(RwLock::new(without.unwrap()));
    proof("no index", &without, nothing(), None);

    let mut blocks = |note: &str, election_head, blocks| {
        let r = RequestBlocksProof {
            election_head,
            blocks,
        };
        out.push(answered(note, chain, r, |r| {
            let blocks = r.map_err(|e| format!("{e:?}"))?.proof.proof;
            Ok(blocks
                .into_iter()
                .map(|b| block_of(&Block::Macro(b)))
                .collect())
        }));
    };
    let last = election(7);
    blocks("one", last, vec![election(1)]);
    blocks(
        "two that share blocks",
        last,
        vec![election(1), election(3)],
    );
    blocks("one that needs none", last, vec![election(6)]);
    blocks(
        "from an earlier election block",
        election(5),
        vec![election(1)],
    );
    blocks("the last one itself", last, vec![last]);
    blocks("none", last, vec![]);
    blocks("too many", last, vec![election(1); 256]);
    blocks(
        "not an election block",
        last,
        vec![election(1), checkpoint(1, 1)],
    );
    blocks("a later one", election(3), vec![election(4)]);
    blocks("the genesis block", last, vec![election(0)]);
    blocks(
        "from an election block that is not there",
        election(8),
        vec![election(1)],
    );
    out
}

fn block_of(block: &Block) -> Value {
    json!({"number": block.block_number(), "hash": block.hash().to_hex()})
}
