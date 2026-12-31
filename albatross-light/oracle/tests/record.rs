//! Records a network of four real validators, which runs in this process and is reached through a
//! WebSocket like the public ones. This takes about six minutes, because the validators need a second
//! for each block.
//!
//! `RECORDING=file.json` keeps the recording, for `albatross-light replay`.

// Upstream has its own functions for tasks and timers, which also work in browsers. This never runs there.
#![allow(clippy::disallowed_methods)]

use std::{path::Path, sync::Arc, time::Duration};

use albatross_light_oracle::{
    network::{Collector, Way},
    write,
};
use nimiq_blockchain_interface::AbstractBlockchain;
use nimiq_database::mdbx::MdbxDatabase;
use nimiq_network_libp2p::{libp2p::Multiaddr, Network};
use nimiq_primitives::{
    networks::NetworkId,
    policy::{Policy, TEST_POLICY},
};
use nimiq_test_utils::validator::build_validators;
use nimiq_utils::spawn;
use tokio::time::sleep;

const ADDRESS: &str = "/ip4/127.0.0.1/tcp/28443/ws";

#[tokio::test(flavor = "multi_thread")]
async fn what_validators_send_extends_the_chain() {
    let _ = Policy::get_or_init(TEST_POLICY);
    let env = MdbxDatabase::new_volatile(Default::default()).unwrap();
    let validators = build_validators::<Network>(env, &[1, 2, 3, 4], &mut None).await;
    let blockchain = Arc::clone(&validators[0].blockchain);
    let address: Multiaddr = ADDRESS.parse().unwrap();
    validators[0].consensus.network.listen_on(vec![address.clone()]).await.unwrap();
    for validator in validators {
        spawn(validator);
    }

    // Two epochs, and then into the second batch.
    let genesis = blockchain.read().get_genesis_block();
    let start = Policy::election_block_of(2).unwrap() + Policy::blocks_per_batch() + 5;
    while blockchain.read().block_number() < start {
        sleep(Duration::from_millis(200)).await;
    }

    let record = async |last: Option<usize>, ways: &[Way]| {
        let mut collector = Collector::connect(genesis.clone(), vec![address.clone()]).await.unwrap();
        collector.catch_up(last).await.unwrap();
        assert_eq!(collector.sent.iter().map(|s| s.way).collect::<Vec<_>>(), ways);

        // Until after the next macro block. On a busy machine, blocks take longer than a second.
        let end = blockchain.read().macro_head().block_number() + Policy::blocks_per_batch();
        let left = end - blockchain.read().block_number() + 24;
        collector.follow(Duration::from_secs(left as u64)).await.unwrap();
        assert!(collector.sent.iter().any(|s| s.way == Way::Push && s.block.is_macro()));

        let recording = collector.record(NetworkId::UnitAlbatross).await.finish("validators");
        for step in recording["steps"].as_array().unwrap() {
            assert_eq!(step["result"], "Extended", "{step}");
        }
        recording
    };
    let (all, _) = tokio::join!(
        record(None, &[Way::Macro, Way::Macro, Way::Macro]),
        record(Some(1), &[Way::Pico, Way::Macro]),
    );
    if let Ok(file) = std::env::var("RECORDING") {
        write(Path::new(&file), &all).unwrap();
    }
}
