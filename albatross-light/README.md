# Albatross light client

An experimental port of the light client of [Nimiq](https://www.nimiq.com)'s Albatross blockchain from Rust to Blood. The original is the `light-blockchain` crate of [nimiq/core-rs-albatross](https://github.com/nimiq/core-rs-albatross), with the parts of the other crates that it needs.

A light client follows the chain without executing it. It downloads block headers and checks that the right validator made each block and that enough validators voted for each macro block.

It connects to Nimiq's nodes by itself, catches up and follows the chain live. No Rust is involved.

**In your browser:** https://sisou.github.io/blood-lang-exp/albatross-light/

**This is an experiment.** Nobody has audited it, the cryptography in it, or Blood's TLS. Don't trust it with anything of value.

## What it does

- **Talks to nodes** over WebSocket and TLS 1.3, with the protocols of libp2p that they use: Noise for encryption, Yamux for streams, Gossipsub for new blocks, and Nimiq's own requests and handshake.
- **Stays up to date** with the help of several nodes at once, usually up to eight. It believes none of them: each block has to pass the checks. A slow node is overtaken by another, one that sends false blocks is avoided, and lost ones are called again.
- **Shows what an address owns**: its coins, its contract, its stake, and what kind of validator it is. Nodes have to prove all of it for a block that the client has checked itself.
- **Shows what has happened** to an address: payments, stakes, contracts and rewards, or a single transaction by its hash. Each comes with a proof that it is in the chain.
- **Sends payments**: it signs them itself, hands them to nodes, and tells whether they have arrived or never will.
- **Decodes and hashes blocks** of the Albatross protocol, for mainnet, testnet and upstream's unit test network, including their genesis blocks.
- **Checks them** as upstream does: the rules for each block and its place in the chain, the proposer's signature, the random seed, and the votes for macro blocks and skip blocks.
- **Follows the chain**: forks, changes of branch, validator elections, protocol upgrades, proofs that a proposer made two blocks for one slot, and forgetting old blocks.
- **Catches up** by jumping from macro block to macro block (`push_macro`), or straight to an election block that the caller trusts (`push_pico_election`).

All the cryptography that Blood's standard library lacks is written in Blood too: the MNT6-753 pairing with Nimiq's BLS signatures, and Curve25519 points with Nimiq's verifiable random function and the lenient Ed25519 rules (ZIP-215) that the chain depends on.

Not ported:

- serving others: the client doesn't pass on blocks, and tells nodes no more than where its chain ends
- finding nodes through a distributed hash table; it asks the nodes that it knows for others
- transactions other than payments between ordinary addresses: staking, and making contracts or taking coins out of them
- wallets: a key is in a file of its own, without a password, and there are no recovery words
- the zero-knowledge proof sync

## Try it

Install [Blood](https://blood-lang.org) 0.0.28, then:

```sh
./build.sh                                      # makes ./albatross-light
./albatross-light sync testnet                  # follow testnet until Ctrl-C
./albatross-light account testnet NQ07 0000 0000 0000 0000 0000 0000 0000 0000
./albatross-light history testnet NQ07 0000 0000 0000 0000 0000 0000 0000 0000
./albatross-light transaction testnet HASH      # what became of the transaction with this hash
./albatross-light shell testnet                 # stay connected and type such commands one after the other
./albatross-light keygen ~/nimiq.key            # make a new key and show its address
./albatross-light address ~/nimiq.key           # show it again
./albatross-light send testnet --key ~/nimiq.key --to 'NQ..' --amount 12.5 --message 'Thank you!'
./albatross-light genesis mainnet               # the first block of mainnet and its validators
./albatross-light block fixtures/genesis_test.dat
./albatross-light replay fixtures/chain_*.json  # push recorded blocks and compare with upstream
blood test                                      # a few minutes, or half a minute with --release
```

`sync` calls the seed nodes that upstream has in its configuration. `--node` calls others, `--once` stops as soon as the client is up to date, and `sync --help` shows the rest. The client only calls itself up to date if it is connected to three nodes, if two thirds of them agree with it, and if the latest block is less than a minute old. If it knows fewer nodes, it has to be connected to all; one that others told it only counts once a connection has worked. The clock of the computer has to be right. On mainnet it starts from the election block that upstream's release trusts too, on testnet from the first block.

So that the next run doesn't start from there again, the client keeps the number and hash of the last election block that it got to, in a small file in `~/.local/state/albatross-light` (or `$XDG_STATE_HOME/albatross-light`). Nothing else is stored. The next run trusts that block, so whoever can change the file can lead the client to another chain. If the nodes don't have the block, the client starts from the first known one again, and `--fresh` makes it do so in any case.

The nodes see the internet address of your computer, as they do with any client. From the block that you start with they can also tell about when you were there before. Each connection uses a new key.

`account` connects in the same way, asks what up to 20 addresses own, and ends by itself. How sure is the answer?

- Nothing is taken on trust. A node has to prove what it says for a certain block, also if it says that there is no such account, and that block has to be on the chain that the client follows.
- The first answer is for the latest block. It can still be replaced, which gets less likely with each validator that builds on it.
- `account` then waits until that block is final. Every 60th block makes itself and all before it final, so that usually takes less than a minute. If the block is replaced, it says so and shows what is true instead. If the client has missed blocks, for example because it had no connection for a while, it can't always tell whether that block is still in the chain. Then it says that, and shows what is proven for a later one. Ctrl-C ends it earlier, with exit status 0 if there was an answer that still counts.
- An answer is only about the block that is named with it. By the time that this block is final, later ones can have changed something again.
- If no node can prove an answer, or not any more, `account` says so and its exit status is 1. That says nothing about the address.
- Without any node, or with too few that agree, there is no answer at all. Like the commands below, `account` says so once and goes on trying until Ctrl-C.

`history` shows the latest 20 things that have happened to an address, or up to 500 with `--count`, and `transaction` shows a single one by its hash. The examples come from a local network:

```
$ ./albatross-light transaction testnet 74631ac4e9a51bc0063c9fe712058f5f7b30896366c86d29b83b5a63d4056cdc
connecting to testnet, catching up ...
synced: block 3034383 in epoch 1
from              NQ02 1PF8 XJUU TXMU ETJB 2GYH CPYB GNP8 KX2N
to                NQ24 8AAM K52E PS4K 6VPE BKA1 BE9Y ANBV E307
amount            12.50000 NIM
fee               0.00138 NIM
message           "Thank you!"
result            succeeded
time              2026-12-30 20:15:25 UTC
block             3034277, final
hash              74631ac4e9a51bc0063c9fe712058f5f7b30896366c86d29b83b5a63d4056cdc
```

Here the same goes for each entry: nodes prove it, it's marked as long as its block can still be replaced, and the commands wait until that is ruled out. A transaction can be in the chain and have failed. Then it says so, and only the fee was paid. But **a list can't be proven to be complete.** Nodes can keep something back, and nobody would notice. So `history` asks up to three nodes, shows what any of them can prove, and tells how many have answered and how much they have named without a proof. If they don't prove something within ten seconds, the other connected nodes are asked for it as well. If `transaction` finds nothing, that is no proof either. It asks every connected node that can look up hashes before it says so. Rewards in the last block of an epoch are only found by `history`.

If the client has missed blocks, or blocks were replaced, what was shown for them has to be proven again. If a command ends before that, also with Ctrl-C, it says so, and its exit status is 1. That doesn't mean that the entry or the transaction is gone: look it up again. There is one exception. If a block was replaced and no node can prove any more what was in it, `history` shows a new list that counts it as not proven, and ends with 0.

The nodes that are asked learn that somebody at your computer's internet address is interested in these accounts and transactions.

`keygen` makes a new key for an ordinary address. The file has the secret in 64 hex digits, and only you can read it. **Whoever has the file can spend what the address owns, and without it nobody can.** There is no password and no other copy. `keygen` never overwrites anything. `address` refuses a file that others than its owner have access to. The secret is never shown or written anywhere else, and it is overwritten in memory after use.

`send` pays with such a key:

```
$ ./albatross-light send testnet --key ~/nimiq.key --to 'NQ24 8AAM K52E PS4K 6VPE BKA1 BE9Y ANBV E307' \
    --amount 12.5 --fee 0.00138 --message 'Thank you!'
connecting to testnet, catching up ...
synced: block 3034275 in epoch 1
network           testnet: its coins are worth nothing
from              NQ02 1PF8 XJUU TXMU ETJB 2GYH CPYB GNP8 KX2N
to                NQ24 8AAM K52E PS4K 6VPE BKA1 BE9Y ANBV E307
amount            12.50000 NIM
fee               0.00138 NIM
message           "Thank you!"
                  everybody can read it, and it stays for ever
balance           4999567.88399 NIM, and 4999555.38261 NIM after that
time limit        it gets into one of the next 600 blocks, or never
Send it? Type yes: yes
hash              74631ac4e9a51bc0063c9fe712058f5f7b30896366c86d29b83b5a63d4056cdc
last block        3034876, about 2026-12-30 20:25 UTC or later
                  if this program stops early, look up the hash once that block is final,
                  and don't send it again before that
handed to nodes over 4 connections
in the chain      block 3034277, not final yet
final             it has arrived in block 3034277
```

What you should know before you use it:

- **Try it on testnet first.** So far, `send` has only paid in local networks of upstream's nodes. For mainnet it wants `--real-money`, because nobody has audited this program.
- A payment can't be taken back. Before it asks, `send` refuses what would fail or can't be meant: an address whose check digits are wrong, NQ07 0000 0000 0000 0000 0000 0000 0000 0000, which nobody has the key of, a contract, more than the balance, more than five decimal places, or a fee of more than 10 NIM. It can't know whether an address belongs to whom you think.
- **Don't send a payment again before the first one is final or has expired**, or both can be paid. A payment is signed for the next 600 blocks only. If it isn't in the chain when the last one of them is final, it never will be. `send` waits for that, also if the connection is lost for a while. A block should come every second, but nobody can promise that, so go by the numbers of the blocks and not by the clock.
- If `send` is ended earlier, or if no node can show what has become of the payment, it names the last block that can have it, and the command that looks it up, and its exit status is 3. The status is 0 only if the payment has arrived for good, and 1 if it hasn't been sent, has failed or never will arrive. If `transaction` finds nothing, it names the last final block. Once that is the last block of the payment or a later one, the payment can't get into the chain any more, and `account` shows whether the money is still there.
- `send` keeps no list of payments. If you have lost the hash, for example because the terminal was closed, let `sync` tell you the number of the present block. Once a block that is 700 higher is final, the payment can't get into the chain any more. Then look at the `history` of your own address, and with `account` at what it still has: nodes can keep a payment back, but not what it took from the balance.
- Two payments of the same amount to the same address with the same fee and message are one and the same if they are signed after the same block. If you want to pay twice, wait for the first one, or use different messages.
- Everybody can see payments and their messages for ever. The nodes that get a payment first also see the internet address of your computer.

`shell` connects and catches up once, and then does what you type:

```
$ ./albatross-light shell testnet
connecting to testnet, catching up ...
synced: block 3077494 in epoch 2
help shows what you can ask here, and quit or Ctrl-D ends this

testnet> account NQ05 B6A9 UJP1 PGPK P8U9 68M9 X4D1 HP8M CQS2
NQ05 B6A9 UJP1 PGPK P8U9 68M9 X4D1 HP8M CQS2
account           basic
balance           1 NIM

as of             block 3077496, 2026-12-31 08:40:58 UTC
                  not final yet, no other validator has built on it so far

testnet> quit
```

- `account`, `history`, `transaction` and `send` are as above, but without the network and options like `--node`. `status` shows how far the client is, `help` shows all commands, and `help send` what one of them can do.
- The first three return as soon as there is a proven answer. It says so if it isn't final yet. With `--wait` they wait for that, as outside. If nodes already know of something in a block that the client doesn't have yet, `history` waits for that in any case, but no more than twenty seconds, and shows a new list then.
- Ctrl-C ends a command early, and the client stays connected. Lines that were typed or pasted for later are forgotten then, and also when `send` asks its question. `quit` or Ctrl-D ends the shell. Don't paste more than 4096 characters at a time: until the shell has read them, the terminal takes nothing else, not even Ctrl-C. Use a file for long lists. For a payment, the same rules hold as above: after Ctrl-C it can still arrive, so don't send it again before the block that `send` names is final.
- To get back earlier lines with the arrow keys and to edit them, start it with [`rlwrap`](https://github.com/hanslub42/rlwrap): `rlwrap ./albatross-light shell testnet`. There, Ctrl-Z only stops `rlwrap`: the shell goes on with the lines that you have entered already. Ctrl-C ends them.
- The lines can also come from a file or another program. Then there is no prompt, lines that begin with `#` are skipped, `send` needs `--yes`, Ctrl-C ends all of it, and the lines after a command that has failed are done nevertheless. The exit status is the highest one of all commands.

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
    for item in news { .. }       // Connected, Lost, Chain(Extended(hash)), Found { question, finding }, ..
    let head = client.chain().head()
}
```

Once `client.status()` is `.Synced`, `client.ask_accounts([address])` asks what an address owns, `client.ask_history(address, 20)` what has happened to it, and `client.ask_transaction(hash)` what a hash stands for. `client.pay(signed, head.block_number())` hands nodes a payment that `Transfer.sign` in [`transaction/`](transaction/) has signed. `Found` brings the answers, and later ones if something has changed or become final. `main` in [`cli/main.blood`](cli/main.blood) shows the layers that it needs.

Or only the chain:

```blood
let .Some(chain) = albatross_light.chain.Blockchain.new(.MainAlbatross) else { return }
let block = albatross_light.block.Block.decode(bytes)?
let pushed = chain.push(block)?   // fails with Orphan or InvalidBlock(why)
for event in pushed.events { .. } // Extended, Rebranched, Finalized, Fork, ..
```

## In the browser

[The web page](https://sisou.github.io/blood-lang-exp/albatross-light/) is the same client, compiled to WebAssembly. It connects to the nodes itself, as they speak WebSocket, and there is no server in between. Its buttons do what `shell` does: `Account`, `History`, `Transaction`, `Send` and `Status`. Several commands can go on at a time. Unlike in the shell, they all wait until their answer is final, and `Stop` ends one early.

- The browser takes care of TLS and WebSocket. Everything after that, from Noise to the pairings, is the code in this folder. The page brings the clock and the random numbers.
- The first visit to testnet has to check every validator election since genesis. That is slower than on the command line: with the elections up to December 2026 the computation alone takes about half a minute on a cloud machine. The page keeps the last election block in the browser's storage, so the next visit goes on from there. As with the file of the command line program, that block is trusted.
- `Make a new key` saves a key file that the command line program can use too, once only you can read it (`chmod 600`). Its address is only shown after the saved file has been opened. The key stays in the page's memory until you disconnect.
- The page keeps the hashes of payments whose end it hasn't seen, and shows them on the next visit. The rule is the same as above: don't send a payment again before its last block is final.
- You have to trust whoever serves the page, each time that you open it. With coins of value, that is a reason to use the command line instead.

`./build-site.sh` makes [`site/albatross-light.wasm`](site/) from [`web/`](web/). To try the page on your own computer, serve `site/` with any web server, like `python3 -m http.server -d site`. A page that came over `https` can only call nodes with `wss`.

## How it is checked

Upstream's Rust code is the reference. The code in [`oracle/`](oracle/) runs it at a fixed commit and records what it does in [`fixtures/`](fixtures/): results of the cryptography, valid and damaged blocks, transactions, accounts and proofs, network messages, and ten made-up chains with 1,301 steps and 14,950 queries. The tests repeat all of it and compare every result, event and answer. `oracle/generate.sh` writes these fixtures again. Six others it can't write: `yamux.json` and `noise.json` are recordings of connections to one of upstream's nodes, the latter with a second handshake that another implementation computed, `gossipsub.json` holds messages that such nodes sent on several connections, `sending.json` holds transactions as such nodes pass them on, and a block that has them, `payments.json` holds the blocks and answers of such nodes while this port made three payments, and `checkpoint.json` holds the same about two payments, before and after the next macro block. The script needs Git, Perl, Rust 1.97.1 or newer, [the packages that upstream is built with](https://github.com/nimiq/core-rs-albatross#installation), and a few minutes.

During development the port was also compared with upstream on random chains (more than 400,000 pushed blocks) and on random input for each layer. The only differences were the intended ones below. That comparison is not part of this folder.

The client as a whole is tested in a simulated network whose nodes go away, fall silent or send false blocks. It has also followed local networks of upstream's own nodes for hours, through broken connections, slow lines and validator elections. There, what `account` shows for 44 addresses of all kinds was the same as what the nodes themselves say for the same block, while payments went on. So was the `history` of 104 addresses, with 2,619 entries. `send` paid there while connections broke, while blocks were replaced, while all nodes were started again and while validators were elected, and what it said about payments that arrived, failed or expired was what the nodes say.

On Nimiq's public testnet, `sync`, `keygen`, `account`, and `shell` with `status` were tried and work. `history`, `transaction` and `send` weren't tried there yet. **Nothing was tried on mainnet yet.**

The web page's program is tested with the same played nodes. In Chromium the page was also tried with such nodes behind real WebSockets: looking things up, a payment until it was final, broken connections, and leaving early. **It wasn't tried with testnet or mainnet yet**, nor with other browsers.

### Blocks of the real network

[`fixtures/chain_testnet.json`](fixtures/chain_testnet.json) is a recording of Nimiq's public testnet from 30 December 2026. It has all 408 election blocks since genesis on 10 June, among them the change to version 2 of the protocol, the last checkpoint block, and each of the 209 blocks after it. The port does the same as upstream with all 618, and needs 5 seconds for it. There are no forks or skip blocks in it; only the made-up chains cover those.

To make another recording and compare the two clients on it:

```sh
oracle/record.sh testnet.json
./albatross-light replay testnet.json
```

The recorder uses upstream's network code. It downloads every election block since genesis and the last checkpoint block, follows the chain for three minutes, then gives all of it to upstream's light client and writes down each block and what came of it. `oracle/record.sh --help` lists the options, such as `--network mainnet`.

It needs Git, Perl, Rust 1.97.1 or newer, [the packages that upstream is built with](https://github.com/nimiq/core-rs-albatross#installation), and a network that allows WebSocket connections. The build takes minutes and 5 GB in a temporary folder. To record more than once, set `CARGO_TARGET_DIR` to a folder that keeps most of it.

The file holds blocks, results and the time of the recording, and nothing about your computer or the nodes it talked to. The nodes see the internet address of your computer, as they do with any client.

## Where it differs on purpose

- Questions without an answer, such as the last macro block before genesis, return nothing or an error. Upstream treats some of them as a bug in the caller and panics.
- Nothing follows a block with the highest possible number, time or version. Upstream's release builds start again at zero.
- An amount of more luna than fit into 64 bits is refused. Upstream's release builds start again at zero there as well, and read another amount.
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

As WebAssembly, catching up takes about six times as long.

## Where things are

| Folder | |
|---|---|
| [`client/`](client/) | the client as a whole: which nodes to connect to and what to do with their answers (`engine.blood`), and the event loop around it (`client.blood`) |
| [`sync/`](sync/) | what to ask which node, and how to judge the nodes |
| [`lookup/`](lookup/) | what to ask nodes about accounts, the history of an address and transactions, which answers count, and whether something can still change |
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
| [`web/`](web/), [`site/`](site/) | the client for the web page as a state machine with the commands of the shell, and the page itself |
| [`testkit/`](testkit/) | for tests: loading fixtures, and a simulated network with nodes |
| [`oracle/`](oracle/), [`fixtures/`](fixtures/) | upstream's behaviour and the Rust programs that record it |

Everything between `client/` and the network's bytes except `transport/` is a state machine without input or output of its own: bytes and the time go in, bytes and events come out. So the tests can cut the input anywhere, let time pass at will, and play the nodes.

Comments name the upstream file that a piece of code follows.

## Licence

A derived work of `core-rs-albatross`, copyright The Nimiq Foundation, under the [Apache License 2.0](LICENSE.md). It was rewritten in another language, with the changes listed above.
