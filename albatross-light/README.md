# Albatross light client

An experimental port of the light client of [Nimiq](https://www.nimiq.com)'s Albatross blockchain from Rust to Blood. The original is the `light-blockchain` crate of [nimiq/core-rs-albatross](https://github.com/nimiq/core-rs-albatross), with the parts of the other crates that it needs.

A light client follows the chain without executing it. It downloads block headers and checks that the right validator made each block and that enough validators voted for each macro block.

**This is an experiment.** Nobody has audited it or the cryptography in it. It has checked recorded blocks of Nimiq's test network, but it has never been connected to a network itself. Don't trust it with anything of value.

## What it does

- **Decodes and hashes blocks** of the Albatross protocol, for the main network, the test network and upstream's unit test network, including their genesis blocks.
- **Checks them** as upstream does: the rules for each block and its place in the chain, the proposer's signature, the random seed, and the votes for macro blocks and skip blocks.
- **Follows the chain**: forks, changes of branch, validator elections, protocol upgrades, proofs that a proposer made two blocks for one slot, and forgetting old blocks.
- **Catches up** by jumping from macro block to macro block (`push_macro`), or straight to an election block that the caller trusts (`push_pico_election`).

All the cryptography that Blood's standard library lacks is written in Blood too: the MNT6-753 pairing with Nimiq's BLS signatures, and Curve25519 points with Nimiq's verifiable random function and the lenient Ed25519 rules (ZIP-215) that the chain depends on.

Not ported:

- the network: finding peers, requesting blocks, and the sync protocols built on that
- transactions, accounts and the proofs that they are part of a block
- micro blocks with a body (light clients ask for blocks without)
- the zero-knowledge proof sync

## Try it

Install [Blood](https://blood-lang.org) 0.0.26, then:

```sh
./build.sh                                      # makes ./albatross-light
./albatross-light genesis main                  # the first block of the main network and its validators
./albatross-light block fixtures/genesis_test.dat
./albatross-light replay fixtures/chain_*.json  # push recorded blocks and compare with upstream
blood test                                      # about 45 seconds; faster with --release
```

As a library:

```blood
let .Some(chain) = albatross_light.chain.Blockchain.new(.MainAlbatross) else { return }
let block = albatross_light.block.Block.decode(bytes)?
let pushed = chain.push(block)?   // fails with Orphan or InvalidBlock(why)
for event in pushed.events { .. } // Extended, Rebranched, Finalized, Fork, ..
```

## How it is checked

Upstream's Rust code is the reference. The code in [`oracle/`](oracle/) runs it at a fixed commit and records what it does in [`fixtures/`](fixtures/): results of the cryptography, valid and damaged blocks, and eight made-up chains with 1,185 steps and 14,950 queries. The tests repeat all of it and compare every result, event and answer. `oracle/generate.sh` writes these fixtures again; it needs Rust and a few minutes.

During development the port was also compared with upstream on random chains (more than 400,000 pushed blocks) and on random input for each layer. The only differences were the intended ones below. That comparison is not part of this folder.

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
| [`chain/`](chain/) | the chain itself: pushing blocks, branches, sync, lookups |
| [`block/`](block/) | blocks, validators, hashes, encoding, and the rules that need no signatures |
| [`bls/`](bls/) | MNT6-753 fields, curves and pairing, BLS signatures |
| [`curve25519/`](curve25519/) | Ed25519 signatures and the random seeds |
| [`replay/`](replay/), [`cli/`](cli/) | reading recorded chains, and the command line program |
| [`testkit/`](testkit/) | loading fixtures in tests |
| [`oracle/`](oracle/), [`fixtures/`](fixtures/) | upstream's behaviour and the Rust programs that record it |

Comments name the upstream file that a piece of code follows.

## Licence

A derived work of `core-rs-albatross`, copyright The Nimiq Foundation, under the [Apache License 2.0](LICENSE.md). It was rewritten in another language, with the changes listed above.
