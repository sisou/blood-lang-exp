# Albatross light client

An experimental port of the light client of [Nimiq](https://www.nimiq.com)'s Albatross blockchain from Rust to Blood. The original is the `light-blockchain` crate of [nimiq/core-rs-albatross](https://github.com/nimiq/core-rs-albatross), with the parts of the other crates that it needs.

A light client follows the chain without executing it. It downloads block headers and checks that the right validator made each block and that enough validators voted for each macro block.

It connects to Nimiq's nodes by itself, catches up and follows the chain live. No Rust is involved.

**This is an experiment.** Nobody has audited it, the cryptography in it, or Blood's TLS. Don't trust it with anything of value.

## What it does

- **Talks to nodes** over WebSocket and TLS 1.3, with the protocols of libp2p that they use: Noise for encryption, Yamux for streams, Gossipsub for new blocks, and Nimiq's own requests and handshake.
- **Stays up to date** with the help of up to eight nodes at once. It believes none of them: each block has to pass the checks. A slow node is overtaken by another, one that sends false blocks is avoided, and lost ones are called again.
- **Decodes and hashes blocks** of the Albatross protocol, for the main network, the test network and upstream's unit test network, including their genesis blocks.
- **Checks them** as upstream does: the rules for each block and its place in the chain, the proposer's signature, the random seed, and the votes for macro blocks and skip blocks.
- **Follows the chain**: forks, changes of branch, validator elections, protocol upgrades, proofs that a proposer made two blocks for one slot, and forgetting old blocks.
- **Catches up** by jumping from macro block to macro block (`push_macro`), or straight to an election block that the caller trusts (`push_pico_election`).

All the cryptography that Blood's standard library lacks is written in Blood too: the MNT6-753 pairing with Nimiq's BLS signatures, and Curve25519 points with Nimiq's verifiable random function and the lenient Ed25519 rules (ZIP-215) that the chain depends on.

Not ported:

- serving others: the client doesn't pass on blocks, and tells nodes no more than where its chain ends
- finding nodes through a distributed hash table; it asks the nodes that it knows for others
- accounts and transactions: the parts that read, prove and sign them are here, but the client doesn't use them yet
- the zero-knowledge proof sync

## Try it

Install [Blood](https://blood-lang.org) 0.0.26, then:

```sh
./build.sh                                      # makes ./albatross-light
./albatross-light sync test                     # follow the test network until Ctrl-C
./albatross-light genesis main                  # the first block of the main network and its validators
./albatross-light block fixtures/genesis_test.dat
./albatross-light replay fixtures/chain_*.json  # push recorded blocks and compare with upstream
blood test                                      # one to a few minutes; faster with --release
```

`sync` calls the seed nodes that upstream has in its configuration. `--node` calls others, `--once` stops as soon as the client is up to date, and `sync --help` shows the rest. The client only calls itself up to date if it is connected to three nodes, if two thirds of them agree with it, and if the latest block is less than a minute old. If it knows fewer nodes, it has to be connected to all; one that others told it only counts once a connection has worked. The clock of the computer has to be right. For the main network it starts from the election block that upstream's release trusts too, for the test network from the first block.

So that the next run doesn't start from there again, the client keeps the number and hash of the last election block that it got to, in a small file in `~/.local/state/albatross-light` (or `$XDG_STATE_HOME/albatross-light`). Nothing else is stored. The next run trusts that block, so whoever can change the file can lead the client to another chain. If the nodes don't have the block, the client starts from the first known one again, and `--fresh` makes it do so in any case.

The nodes see your address, as they do with any client. From the block that you start with they can also tell about when you were there before. Each connection uses a new key.

As a library, the whole client:

```blood
let .Some(chain) = albatross_light.chain.Blockchain.new(.TestAlbatross) else { return }
let anchor = albatross_light.block.election_checkpoint(.TestAlbatross)
let nodes = albatross_light.client.seeds(.TestAlbatross)
let client = albatross_light.client.Client.open(chain, anchor, nodes, tls.TrustStore.system()?)?
defer client.close()
let news: Vec<albatross_light.client.News> = []
loop {
    client.poll(mut news, .None)?
    for item in news { .. }       // Connected, Lost, Chain(Extended(hash)), ..
    let head = client.chain().head()
}
```

`main` in [`cli/main.blood`](cli/main.blood) shows the layers that it needs.

Or only the chain:

```blood
let .Some(chain) = albatross_light.chain.Blockchain.new(.MainAlbatross) else { return }
let block = albatross_light.block.Block.decode(bytes)?
let pushed = chain.push(block)?   // fails with Orphan or InvalidBlock(why)
for event in pushed.events { .. } // Extended, Rebranched, Finalized, Fork, ..
```

## How it is checked

Upstream's Rust code is the reference. The code in [`oracle/`](oracle/) runs it at a fixed commit and records what it does in [`fixtures/`](fixtures/): results of the cryptography, valid and damaged blocks, transactions, accounts and proofs, network messages, and ten made-up chains with 1,301 steps and 14,950 queries. The tests repeat all of it and compare every result, event and answer. `oracle/generate.sh` writes these fixtures again. Four others it can't write: `yamux.json` and `noise.json` are recordings of connections to one of upstream's nodes, the latter with a second handshake that another implementation computed, `gossipsub.json` holds messages that such nodes sent on several connections, and `sending.json` holds transactions as such nodes pass them on, and a block that has them. The script needs Git, Perl, Rust 1.97.1 or newer, [the packages that upstream is built with](https://github.com/nimiq/core-rs-albatross#installation), and a few minutes.

During development the port was also compared with upstream on random chains (more than 400,000 pushed blocks) and on random input for each layer. The only differences were the intended ones below. That comparison is not part of this folder.

The client as a whole is tested in a simulated network whose nodes go away, fall silent or send false blocks. It has also followed local networks of upstream's own nodes for hours, through broken connections, slow lines and validator elections. It has followed Nimiq's public test network too. **It hasn't been tried on the main network yet.**

### Blocks of the real network

[`fixtures/chain_testnet.json`](fixtures/chain_testnet.json) is a recording of Nimiq's public test network from 30 December 2026. It has all 408 election blocks since genesis on 10 June, among them the change to version 2 of the protocol, the last checkpoint block, and each of the 209 blocks after it. The port does the same as upstream with all 618, and needs 5 seconds for it. There are no forks or skip blocks in it; only the made-up chains cover those.

To make another recording and compare the two clients on it:

```sh
oracle/record.sh testnet.json
./albatross-light replay testnet.json
```

The recorder uses upstream's network code. It downloads every election block since genesis and the last checkpoint block, follows the chain for three minutes, then gives all of it to upstream's light client and writes down each block and what came of it. `oracle/record.sh --help` lists the options, such as `--network main`.

It needs Git, Perl, Rust 1.97.1 or newer, [the packages that upstream is built with](https://github.com/nimiq/core-rs-albatross#installation), and a network that allows WebSocket connections. The build takes minutes and 5 GB in a temporary folder. To record more than once, set `CARGO_TARGET_DIR` to a folder that keeps most of it.

The file holds blocks, results and the time of the recording, and nothing about your computer or the nodes it talked to. The nodes see your address, as they do with any client.

## Where it differs on purpose

- Questions without an answer, such as the last macro block before genesis, return nothing or an error. Upstream treats some of them as a bug in the caller and panics.
- Nothing follows a block with the highest possible number, time or version. Upstream's release builds start again at zero.
- `push` returns the events, and fork proofs among them, instead of sending them to subscribers.
- The rules of a network are a value (`Policy`), not a global setting.
- At each height, only about 16 blocks beside the main chain are kept. The oldest makes room, and is fetched again if the chain goes on from it.
- `DevAlbatross` has no built-in genesis block.

## Speed

Medians of `blood bench` on a shared 4-core cloud machine, so only a rough guide:

| | |
|---|---|
| push a micro block | 0.19 ms |
| push a macro block | 10 ms |
| check a BLS signature | 9 ms |
| decode a voting key, once per validator and epoch | 4 ms |

## Where things are

| Folder | |
|---|---|
| [`client/`](client/) | the client as a whole: the event loop, and which nodes to connect to |
| [`sync/`](sync/) | what to ask which node, and how to judge the nodes |
| [`peer/`](peer/) | one connection: Nimiq's messages on one side, encrypted bytes on the other |
| [`transport/`](transport/), [`noise/`](noise/), [`multistream/`](multistream/), [`yamux/`](yamux/), [`gossipsub/`](gossipsub/), [`protobuf/`](protobuf/), [`messages/`](messages/) | the parts of a connection: WebSocket and TLS, encryption, choice of protocols, streams, new blocks, requests |
| [`chain/`](chain/) | the chain itself: pushing blocks, branches, jumping ahead, lookups |
| [`history/`](history/) | proofs of what happened in the chain, checked against the history root in a block |
| [`transaction/`](transaction/) | transactions, their hashes, signing transfers, and the bodies of blocks |
| [`block/`](block/) | blocks, validators, hashes, encoding, and the rules that need no signatures |
| [`trie/`](trie/) | proofs of what is in the state of the chain, checked against the state root in a block |
| [`account/`](account/) | addresses, amounts, and what accounts, contracts, stakes and validators say |
| [`bls/`](bls/) | MNT6-753 fields, curves and pairing, BLS signatures |
| [`curve25519/`](curve25519/) | Ed25519 signatures and the random seeds |
| [`replay/`](replay/), [`cli/`](cli/) | reading recorded chains, and the command line program |
| [`testkit/`](testkit/) | for tests: loading fixtures, and a simulated network with nodes |
| [`oracle/`](oracle/), [`fixtures/`](fixtures/) | upstream's behaviour and the Rust programs that record it |

Everything between `client/` and the network's bytes except `transport/` is a state machine without input or output of its own: bytes and the time go in, bytes and events come out. So the tests can cut the input anywhere, let time pass at will, and play the nodes.

Comments name the upstream file that a piece of code follows.

## Licence

A derived work of `core-rs-albatross`, copyright The Nimiq Foundation, under the [Apache License 2.0](LICENSE.md). It was rewritten in another language, with the changes listed above.
