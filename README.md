# Blood Lang Experiments
Experiments with the new Blood programming language and AI

## Experiments

### [Gray Birds](gray-birds/)

A grayscale slingshot game in the style of Angry Birds, for phones and desktop. Topple every piece of the tower with five birds; each unused bird multiplies the round's score. The rules and the rigid-body physics are written in Blood and compiled to a 46 KB WebAssembly module, and a little JavaScript draws the game and handles input.

**Play it:** https://sisou.github.io/blood-lang-exp/gray-birds/

### [Albatross light client](albatross-light/)

A port of the light client of the Nimiq blockchain from Rust to Blood. It checks blocks, votes and signatures and follows forks and validator elections, with the pairing cryptography written in Blood too. Recordings of the original's behaviour serve as its tests, among them every validator election of Nimiq's testnet from June to December 2026. It connects to Nimiq's nodes by itself, over WebSocket, TLS, Noise and Yamux, and follows the chain live on the command line. It shows what an address owns and what has happened to it, with proofs instead of trust in a node, and can send payments, one command at a time or in a shell that stays connected. The same client also runs in a web page, compiled to WebAssembly, with buttons for the commands of the shell. Nobody has audited it.

**Try it:** https://sisou.github.io/blood-lang-exp/albatross-light/
