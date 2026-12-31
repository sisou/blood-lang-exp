//! Asks real peers for the blocks that a light client would ask them for.
//!
//! It uses upstream's network layer, but none of the code that decides what to believe: whatever
//! peers send is kept as it is, in an order in which a client can take it.

// Upstream has its own functions for tasks and timers, which also work in browsers. This never runs there.
#![allow(clippy::disallowed_methods)]

use std::{collections::HashSet, num::NonZeroU8, sync::Arc, time::Duration};

use futures::{future::join_all, stream, StreamExt, TryStreamExt};
use nimiq_block::Block;
use nimiq_blockchain_interface::Direction;
use nimiq_consensus::messages::{
    BlockHeaderTopic, Checkpoint, MacroChain, RequestBlock, RequestHead, RequestMacroChain,
    RequestMissingBlocks, ResponseHead,
};
use nimiq_hash::Blake2bHash;
use nimiq_network_interface::{
    network::{CloseReason, MsgAcceptance, Network as _},
    peer_info::{NodeType, Services},
    request::Request,
};
use nimiq_network_libp2p::{
    discovery::peer_contacts::PeerContact,
    libp2p::{Multiaddr, PeerId},
    Config, Keypair, Network,
};
use nimiq_primitives::networks::NetworkId;
use tokio::{
    task::JoinHandle,
    time::{sleep, timeout, timeout_at, Instant},
};

use crate::recorder::{clock, Recorder};

/// Peers forget requests and refuse them if there are too many, so everything is asked repeatedly.
const ATTEMPTS: usize = 15;
const MAX_EPOCHS: u16 = 1000;
/// How many batches to look back for a block that is known, before giving up.
const MAX_GAP: usize = 20;
/// Blocks come every second, or after a few if a validator is away.
const MAX_SILENCE: Duration = Duration::from_secs(30);

const ELECTION: &str = "election block";
const CHECKPOINT: &str = "checkpoint block";

/// How a client takes a block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Way {
    Push,
    Macro,
    Pico,
}

/// A block that a peer sent.
pub struct Sent {
    pub way: Way,
    pub note: &'static str,
    pub block: Block,
}

pub struct Collector {
    network: Arc<Network>,
    /// Tells peers that ask that this client is still at the genesis block.
    greeter: JoinHandle<()>,
    genesis: Block,
    /// The blocks so far. This is useful even if a later step fails.
    pub sent: Vec<Sent>,
    /// The hashes of the genesis block and of those blocks that connect to it.
    known: HashSet<Blake2bHash>,
}

/// Why the blocks before a new one are missing.
enum Gap {
    /// They may still arrive, or the new block is made up.
    Unexplained(String),
    /// The chain has moved on too far.
    TooLong,
}

impl Collector {
    /// Connects to the network that starts with `genesis`, through any of the `seeds`.
    pub async fn connect(genesis: Block, seeds: Vec<Multiaddr>) -> Result<Collector, String> {
        let network = Arc::new(Network::new(config(&genesis, seeds)?, ()).await);
        let greeter = tokio::spawn(tell_head(Arc::clone(&network), &genesis));
        network.start_connecting().await;
        let connected = timeout(Duration::from_secs(60), async {
            while peers(&network).is_empty() {
                sleep(Duration::from_millis(200)).await;
            }
            // Others follow shortly after the first.
            sleep(Duration::from_secs(3)).await;
        });
        connected.await.map_err(|_| "no seed node answered within a minute")?;
        let known = HashSet::from([genesis.hash()]);
        Ok(Collector { network, greeter, genesis, sent: vec![], known })
    }

    pub fn peer_count(&self) -> usize {
        peers(&self.network).len()
    }

    /// Gets the election blocks since genesis and the last checkpoint block. With `last`, only that
    /// many election blocks, and the client has to take the first one on trust.
    pub async fn catch_up(&mut self, last: Option<usize>) -> Result<(), String> {
        let mut hashes = vec![];
        let checkpoint = loop {
            let locator = hashes.last().cloned().unwrap_or_else(|| self.genesis.hash());
            let (epochs, checkpoint) = self.macro_chain(locator).await?;
            if epochs.is_empty() {
                break checkpoint;
            }
            hashes.extend(epochs);
        };
        let skipped = last.map_or(0, |n| hashes.len().saturating_sub(n));
        let mut wanted: Vec<_> =
            hashes.split_off(skipped).into_iter().map(|h| (h, Way::Macro, ELECTION)).collect();
        if let Some(first) = wanted.first_mut().filter(|_| skipped > 0) {
            first.1 = Way::Pico;
        }
        wanted.extend(checkpoint.map(|c| (c.hash, Way::Macro, CHECKPOINT)));

        let total = wanted.len();
        let network = &self.network;
        let mut blocks = stream::iter(wanted.into_iter().enumerate())
            .map(|(turn, (hash, way, note))| async move {
                let block = block_with_hash(network, turn, hash).await?;
                // Peers can name any block, but upstream's client takes only these in this way.
                if !block.is_macro() || (note == ELECTION && !block.is_election()) {
                    return Err(format!("a peer named block {}, which is no {note}", block.block_number()));
                }
                Ok::<_, String>(Sent { way, note, block })
            })
            .buffered(8);
        while let Some(sent) = blocks.try_next().await? {
            self.known.insert(sent.block.hash());
            self.sent.push(sent);
            if self.sent.len().is_multiple_of(50) || self.sent.len() == total {
                eprintln!("  {} of {total}", self.sent.len());
            }
        }
        Ok(())
    }

    /// The election blocks after `locator` and the last checkpoint block, as far as any peer knows.
    async fn macro_chain(
        &self,
        locator: Blake2bHash,
    ) -> Result<(Vec<Blake2bHash>, Option<Checkpoint>), String> {
        let request = RequestMacroChain { locators: vec![locator], max_epochs: MAX_EPOCHS };
        for attempt in 0..ATTEMPTS {
            if attempt > 0 {
                sleep(Duration::from_secs(1)).await;
            }
            let answers = peers(&self.network).into_iter().map(|peer| {
                let answer = self.network.request(request.clone(), peer);
                async { answer.await.ok()?.ok() }
            });
            let chains: Vec<_> = join_all(answers).await.into_iter().flatten().collect();
            if !chains.is_empty() {
                return Ok(newest(chains));
            }
        }
        Err("nobody sent the list of election blocks".to_string())
    }

    /// Takes the blocks that peers announce during `time`, and asks for those in between.
    pub async fn follow(&mut self, time: Duration) -> Result<(), String> {
        let end = Instant::now() + time;
        let base = self.sent.last().map_or(&self.genesis, |s| &s.block).block_number();
        let mut live =
            self.network.subscribe::<BlockHeaderTopic>().await.map_err(|e| e.to_string())?;
        let mut last_heard = Instant::now();
        let mut gap_is_open = false;
        // The timeout alone isn't enough, because it lets blocks through that are waiting already.
        while Instant::now() < end {
            let Ok(message) = timeout_at(end, live.next()).await else { break };
            let (header, id) = message.ok_or("the network has stopped")?;
            last_heard = Instant::now();
            // Nobody has checked this block, so don't pass it on.
            self.network.validate_message::<BlockHeaderTopic>(id, MsgAcceptance::Ignore);
            let block = Block::from(header);
            if self.known.contains(&block.hash()) {
                continue;
            }
            // An older block can only be on another branch.
            if block.block_number() <= base {
                self.sent.push(Sent { way: Way::Push, note: "live", block });
                continue;
            }
            let filled = timeout_at(end + MAX_SILENCE, self.fill_gap(&block, base)).await;
            match filled.unwrap_or_else(|_| Err(Gap::Unexplained("the time is up".to_string()))) {
                Ok(()) => {
                    self.push("live", block);
                    gap_is_open = false;
                }
                // Not a known block, so that the next one asks for the gap again.
                Err(Gap::Unexplained(e)) => {
                    eprintln!("  block {} has no known parent: {e}", block.block_number());
                    self.sent.push(Sent { way: Way::Push, note: "live", block });
                    gap_is_open = true;
                }
                Err(Gap::TooLong) => {
                    return Err(format!(
                        "the chain is at block {}, more than {MAX_GAP} batches ahead",
                        block.block_number()
                    ));
                }
            }
        }
        let silence = end.saturating_duration_since(last_heard);
        if silence > MAX_SILENCE {
            return Err(format!("no block has arrived in the last {} s", silence.as_secs()));
        }
        if gap_is_open {
            return Err("the blocks before the last one are missing".to_string());
        }
        Ok(())
    }

    fn push(&mut self, note: &'static str, block: Block) {
        self.known.insert(block.hash());
        self.sent.push(Sent { way: Way::Push, note, block });
    }

    /// Gets the blocks between a new one and those that are known. There are some when the first new
    /// block arrives, and whenever an announcement got lost. The first new block comes after `base`.
    async fn fill_gap(&mut self, block: &Block, base: u32) -> Result<(), Gap> {
        // Peers leave out the blocks that are named here, so name none whose own parent is missing.
        let sent = self.sent.iter().rev().map(|s| s.block.hash());
        let locators: Vec<_> = sent.filter(|h| self.known.contains(h)).take(100).collect();
        let mut batches: Vec<Vec<Block>> = vec![];
        let mut target = block.parent_hash().clone();
        while !self.known.contains(&target) {
            if batches.last().is_some_and(|b| b[0].block_number() <= base) {
                return Err(Gap::Unexplained("it is on another branch".to_string()));
            }
            if batches.len() == MAX_GAP {
                return Err(Gap::TooLong);
            }
            let request = RequestMissingBlocks {
                target_hash: target.clone(),
                include_body: false,
                locators: locators.clone(),
                direction: Direction::Backward,
            };
            // The answer reaches back to a known block or to the last macro block.
            let batch = ask(&self.network, batches.len(), "missing blocks", request, |r| {
                let blocks = r.map_err(|e| e.to_string())?.blocks;
                let linked = blocks.windows(2).all(|w| *w[1].parent_hash() == w[0].hash());
                if !linked || blocks.last().map(|b| b.hash()) != Some(target.clone()) {
                    return Err("these are other blocks".to_string());
                }
                Ok(blocks)
            })
            .await
            .map_err(Gap::Unexplained)?;
            target = batch[0].parent_hash().clone();
            batches.push(batch);
        }
        for block in batches.into_iter().rev().flatten() {
            self.push("", block);
        }
        Ok(())
    }

    /// Leaves the network and gives the blocks to upstream's light client.
    pub async fn record(self, network: NetworkId) -> Recorder {
        self.network.disconnect(CloseReason::GoingOffline).await;
        self.greeter.abort();
        // The time only has a say in blocks from the future. No block here is from after now.
        let mut recorder = Recorder::new(network, &self.genesis, clock());
        for Sent { way, note, block } in &self.sent {
            match way {
                Way::Push => recorder.push(note, block),
                Way::Macro => recorder.push_macro(note, block),
                Way::Pico => recorder.push_pico(note, block),
            };
        }
        recorder
    }
}

/// How `lib/src/client.rs` sets up the network for a light client, with the defaults of
/// `lib/src/config`, and with a new key.
pub fn config(genesis: &Block, seeds: Vec<Multiaddr>) -> Result<Config, String> {
    let key = Keypair::generate_ed25519();
    let contact = PeerContact::new(
        [],
        key.public(),
        Services::provided(NodeType::Light),
        clock() / 1000,
    )
    .map_err(|e| e.to_string())?;
    Ok(Config::new(
        key,
        contact,
        seeds,
        genesis.hash(),
        false,
        Services::required(NodeType::Light),
        None,
        12,
        4000,
        20,
        20,
        false,
        4,
        true,
        NonZeroU8::new(3).unwrap(),
        1024,
    ))
}

/// Answers with `genesis` whenever a peer asks how far this client is. Nodes ask each new light client,
/// and disconnect from those that don't answer. They don't mind one that is behind.
fn tell_head(network: Arc<Network>, genesis: &Block) -> impl Future<Output = ()> + use<> {
    let hash = genesis.hash();
    let head = ResponseHead {
        block_number: genesis.block_number(),
        block_hash: hash.clone(),
        macro_hash: hash.clone(),
        election_hash: hash,
    };
    // This registers the client for these requests, so it has to happen before connecting.
    let mut requests = network.receive_requests::<RequestHead>();
    async move {
        while let Some((_, id, _)) = requests.next().await {
            // The peer may be gone already.
            let _ = network.respond::<RequestHead>(id, head.clone()).await;
        }
    }
}

/// The most that any of these answers knows. Peers answer even while they are still catching up, and then
/// know fewer election blocks or an older checkpoint.
fn newest(chains: Vec<MacroChain>) -> (Vec<Blake2bHash>, Option<Checkpoint>) {
    let checkpoint =
        chains.iter().filter_map(|c| c.checkpoint.clone()).max_by_key(|c| c.block_number);
    let epochs = chains.into_iter().map(|c| c.epochs).max_by_key(Vec::len).unwrap_or_default();
    (epochs, checkpoint)
}

/// The connected peers that have whole blocks to offer.
fn peers(network: &Network) -> Vec<PeerId> {
    let mut peers = network.get_peers();
    peers.retain(|p| network.peer_provides_required_services(*p));
    peers.sort_unstable();
    peers
}

async fn block_with_hash(network: &Network, turn: usize, hash: Blake2bHash) -> Result<Block, String> {
    let request = RequestBlock { hash: hash.clone(), include_body: false };
    ask(network, turn, "a block", request, |r| match r {
        Ok(block) if block.hash() == hash => Ok(block),
        Ok(_) => Err("this is another block".to_string()),
        Err(e) => Err(e.to_string()),
    })
    .await
}

/// Asks one peer after the other until `read` likes an answer. `turn` picks the first one, to spread
/// requests evenly.
async fn ask<R: Request + Clone, T>(
    network: &Network,
    turn: usize,
    what: &str,
    request: R,
    read: impl Fn(R::Response) -> Result<T, String>,
) -> Result<T, String> {
    let mut problem = "no peer is connected".to_string();
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            sleep(Duration::from_secs(1)).await;
        }
        let peers = peers(network);
        if peers.is_empty() {
            continue;
        }
        let peer = peers[(turn + attempt) % peers.len()];
        match network.request(request.clone(), peer).await.map_err(|e| e.to_string()).and_then(&read) {
            Ok(answer) => return Ok(answer),
            Err(e) => problem = e,
        }
    }
    Err(format!("nobody sent {what}: {problem}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_that_are_behind_decide_nothing() {
        let hash = |n: u8| Blake2bHash::from([n; 32]);
        let chain = |epochs: &[u8], checkpoint: Option<u32>| MacroChain {
            epochs: epochs.iter().map(|&n| hash(n)).collect(),
            checkpoint: checkpoint.map(|n| Checkpoint { block_number: n, hash: hash(n as u8) }),
        };
        let numbers = |chains| {
            let (epochs, checkpoint) = newest(chains);
            (epochs, checkpoint.map(|c| c.block_number))
        };
        let (at_genesis, behind) = (chain(&[], None), chain(&[1], None));
        let (old, new) = (chain(&[], Some(10)), chain(&[], Some(20)));
        assert_eq!(
            numbers(vec![at_genesis.clone(), chain(&[1, 2], None), behind]),
            (vec![hash(1), hash(2)], None)
        );
        assert_eq!(numbers(vec![old, new.clone(), at_genesis.clone()]), (vec![], Some(20)));
        assert_eq!(numbers(vec![at_genesis]), (vec![], None));
    }
}
