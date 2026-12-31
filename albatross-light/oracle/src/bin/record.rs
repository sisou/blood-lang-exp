//! Records what the network sends a light client, and what upstream's light client does with it.
//! See `record.sh`.

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

use albatross_light_oracle::{network::Collector, write};
use clap::{Parser, ValueEnum};
use nimiq_genesis::NetworkInfo;
use nimiq_network_libp2p::libp2p::Multiaddr;
use nimiq_primitives::{networks::NetworkId, policy::Policy};

/// Records blocks of the Nimiq network for `albatross-light replay`
///
/// Gets all election blocks since genesis and the last checkpoint block, then follows the chain for
/// a while. Ctrl-C ends the recording early and keeps what is there. The file has only blocks and
/// the results of upstream's light client, and nothing about this computer or its peers.
#[derive(Parser)]
struct Args {
    /// The file to write
    file: PathBuf,
    #[arg(long, value_enum, default_value = "testnet")]
    network: Net,
    /// How long to follow the chain. A batch takes a minute
    #[arg(long, default_value_t = 180)]
    seconds: u64,
    /// Get only the last N election blocks, and trust the first of them
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    elections: Option<u32>,
    /// Connect to this node instead of the usual seed nodes. Can be repeated
    #[arg(long, value_name = "MULTIADDRESS")]
    seed: Vec<Multiaddr>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Net {
    Testnet,
    Mainnet,
}

impl Net {
    fn id(self) -> NetworkId {
        match self {
            Net::Testnet => NetworkId::TestAlbatross,
            Net::Mainnet => NetworkId::MainAlbatross,
        }
    }

    /// From `lib/src/config/config_file/client.example.toml`.
    fn seeds(self) -> Vec<Multiaddr> {
        let seeds: &[&str] = match self {
            Net::Testnet => &[
                "/dns4/seed1.pos.nimiq-testnet.com/tcp/8443/wss",
                "/dns4/seed2.pos.nimiq-testnet.com/tcp/8443/wss",
                "/dns4/seed3.pos.nimiq-testnet.com/tcp/8443/wss",
                "/dns4/seed4.pos.nimiq-testnet.com/tcp/8443/wss",
            ],
            Net::Mainnet => &[
                "/dns4/aurora.seed.nimiq.com/tcp/443/wss",
                "/dns4/catalyst.seed.nimiq.network/tcp/443/wss",
                "/dns4/cipher.seed.nimiq-network.com/tcp/443/wss",
                "/dns4/eclipse.seed.nimiq.cloud/tcp/443/wss",
                "/dns4/lumina.seed.nimiq.systems/tcp/443/wss",
                "/dns4/nebula.seed.nimiq.com/tcp/443/wss",
                "/dns4/nexus.seed.nimiq.network/tcp/443/wss",
                "/dns4/polaris.seed.nimiq-network.com/tcp/443/wss",
                "/dns4/photon.seed.nimiq.cloud/tcp/443/wss",
                "/dns4/pulsar.seed.nimiq.systems/tcp/443/wss",
                "/dns4/quasar.seed.nimiq.com/tcp/443/wss",
                "/dns4/solstice.seed.nimiq.network/tcp/443/wss",
                "/dns4/vortex.seed.nimiq.cloud/tcp/443/wss",
                "/dns4/zenith.seed.nimiq.systems/tcp/443/wss",
            ],
        };
        seeds.iter().map(|s| s.parse().unwrap()).collect()
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    // Upstream reports even harmless races between connections as errors, so it is silent by default.
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "off".to_string());
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_writer(std::io::stderr)
        .init();
    match run(Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("record: {e}");
            if std::env::var_os("RUST_LOG").is_none() {
                eprintln!("record: with RUST_LOG=debug, upstream's code logs what it does");
            }
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> Result<(), String> {
    // Don't find out at the end that the file can't be written, and don't touch an older recording
    // before there is a new one.
    let unwritable = |e| format!("{}: {e}", args.file.display());
    let is_new = !args.file.exists();
    OpenOptions::new().append(true).create(true).open(&args.file).map_err(unwritable)?;
    if is_new {
        fs::remove_file(&args.file).map_err(unwritable)?;
    }

    let network = args.network.id();
    let _ = Policy::get_or_init(Policy::default_for_network(network));
    let genesis = NetworkInfo::from_network_id(network).genesis_block();
    let seeds = if args.seed.is_empty() { args.network.seeds() } else { args.seed.clone() };

    eprintln!("connecting to {} seed nodes of {network:?}", seeds.len());
    let mut collector = Collector::connect(genesis, seeds).await?;
    eprintln!("connected to {} peers", collector.peer_count());
    let collecting = async {
        eprintln!("getting election blocks");
        collector.catch_up(args.elections.map(|n| n as usize)).await?;
        eprintln!("following the chain for {} s", args.seconds);
        collector.follow(Duration::from_secs(args.seconds)).await
    };
    let collected = tokio::select! {
        done = collecting => done,
        _ = tokio::signal::ctrl_c() => {
            eprintln!("stopped early");
            Ok(())
        }
    };
    if let Err(e) = &collected {
        eprintln!("  {e}");
    }
    let Some(last) = collector.sent.last() else {
        return Err("no blocks to record".to_string());
    };

    eprintln!(
        "pushing {} blocks, up to block {}, into upstream's light client, which can take a minute",
        collector.sent.len(),
        last.block.block_number()
    );
    let name = match args.network {
        Net::Testnet => "testnet",
        Net::Mainnet => "mainnet",
    };
    let recording = collector.record(network).await.finish(name);
    let mut results = BTreeMap::new();
    for step in recording["steps"].as_array().unwrap() {
        *results.entry(step["result"].as_str().unwrap()).or_insert(0) += 1;
    }
    for (result, count) in results {
        eprintln!("  {count} {result}");
    }
    write(&args.file, &recording).map_err(unwritable)?;
    collected.map_err(|_| "the recording is incomplete, but what it has can be replayed".to_string())
}
