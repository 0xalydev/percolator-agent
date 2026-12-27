//! `desk auto` lets the market maker of `agent/` run the desk by itself. `desk mcp` hands the agent's key to a
//! model over the Model Context Protocol. Both are a simulation on this machine: see `src/sim.rs`.
use desk_svm_tests::sim::{Sim, UNIT, USUAL_LIMITS};
use percolator_agent::{Brain, Skew};

fn dollars(v: u64) -> String {
    format!("{}.{:02}", v / UNIT, v % UNIT / 10_000)
}

fn flag(args: &[String], name: &str, default: u64) -> u64 {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map_or(default, |v| v.parse().unwrap_or_else(|_| panic!("{name} takes a number")))
}

fn auto(rounds: u64, seed: u64) {
    let mut sim = Sim::new(USUAL_LIMITS, seed);
    let mut brain = Skew { edge_bps: 10, lean_bps: 40, size: 6 * UNIT };
    let l = sim.limits;
    println!("simulation: Percolator's Core and the desk on LiteSVM, no network, no money");
    println!("owner's limits: {} contracts either way, {} bps from the mark, {} a fill, quotes live {} slots",
        l.cap / UNIT, l.half_bps, l.max_fill / UNIT, l.max_age);
    let mut quotes = 0;
    for _ in 0..rounds {
        let placed = match brain.decide(&sim.view()) {
            Some(q) => {
                sim.quote(&q).unwrap_or_else(|why| panic!("the desk refused the agent's quote: {why}"));
                quotes += 1;
                format!("quotes {} / {}", dollars(q.bid), dollars(q.ask))
            }
            None => "keeps its quote".to_string(),
        };
        let r = sim.round();
        let side = if r.taker_buys { "buys" } else { "sells" };
        let came = match (&r.filled, &r.refused) {
            (Some((price, qty)), _) => format!("filled {} at {}", qty / UNIT, dollars(*price)),
            (_, Some(why)) => format!("refused ({why})"),
            _ => unreachable!(),
        };
        println!("{:>3}  mark {:>7}  agent {:<24} taker {side} {}: {came}; maker holds {}",
            r.number, dollars(r.mark), placed, r.asked / UNIT, r.inventory / UNIT as i64);
    }
    sim.check();
    println!("{} rounds, {} quotes, {} fills, {} refused; maker holds {} contracts; money in Percolator {} (was {}), an open position not counted",
        rounds, quotes, sim.fills, sim.refused, sim.inventory() / UNIT as i64, dollars(sim.money()), dollars(sim.start_money));
}

fn text(args: &[String], name: &str, default: &str) -> String {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned().unwrap_or(default.to_string())
}

/// The programs as deployed on devnet on 28 Dec 2026, byte for byte `build/agent_matcher.so` and Percolator's Core
/// at `8504f03c`. `solana program dump` and `sha256sum` say whether that is still so.
const DEVNET_CORE: &str = "963B6NW5LFeMKMWmyQKWtraWBWB5FiKsWWwWhb9etCtY";
const DEVNET_DESK: &str = "AWiZxQijiL9evNh1Bw75kf9F1PUhJCdycJfo2Pizinq7";

fn devnet(args: &[String]) {
    use desk_svm_tests::live::{read_keypair, Live};
    let url = text(args, "--rpc", "https://api.devnet.solana.com");
    let Some(payer) = args.iter().position(|a| a == "--payer").and_then(|i| args.get(i + 1)) else {
        eprintln!("desk devnet needs --payer KEYPAIR.json, a devnet wallet with about 0.1 SOL for rent and fees");
        std::process::exit(2);
    };
    let state = text(args, "--state", "devnet-state.json");
    let limits = desk_svm_tests::sim::Limits { max_age: 150, ..USUAL_LIMITS };
    let (core, desk) = (text(args, "--core", DEVNET_CORE).parse().expect("--core"), text(args, "--desk", DEVNET_DESK).parse().expect("--desk"));
    println!("devnet: real transactions on a test cluster, a collateral token of this run, no money");
    let mut live = Live::open(&url, read_keypair(payer.as_ref()), core, desk, limits, state.as_ref()).unwrap_or_else(|e| panic!("setting up: {e}"));
    for (name, address) in live.addresses() {
        println!("  {name:<18} {address}");
    }
    let mut brain = Skew { edge_bps: 10, lean_bps: 40, size: 6 * UNIT };
    for _ in 0..flag(args, "--rounds", 6) {
        let mark = live.move_mark().unwrap_or_else(|e| panic!("the price: {e}"));
        let placed = match brain.decide(&live.view()) {
            Some(q) => {
                live.quote(&q).unwrap_or_else(|why| panic!("the desk refused the agent's quote: {why}"));
                format!("quotes {} / {}", dollars(q.bid), dollars(q.ask))
            }
            None => "keeps its quote".to_string(),
        };
        let r = live.round();
        let side = if r.taker_buys { "buys" } else { "sells" };
        let came = match (&r.filled, &r.refused) {
            (Some((price, qty)), _) => format!("filled {} at {}", qty / UNIT, dollars(*price)),
            (_, Some(why)) => format!("refused ({why})"),
            _ => unreachable!(),
        };
        println!("{:>3}  mark {:>7}  agent {:<24} taker {side} {}: {came}; maker holds {}",
            r.number, dollars(mark), placed, r.asked / UNIT, r.inventory / UNIT as i64);
    }
    // the agent's key on the owner's instruction, once
    let wide = desk_svm_tests::sim::Limits { cap: u64::MAX, half_bps: 0, max_fill: u64::MAX, max_age: 1_000_000 };
    match live.agent_sets_limits(wide) {
        Ok(signature) => panic!("the agent changed the owner's limits: {signature}"),
        Err(why) => println!("the agent tries SetLimits: refused ({why})"),
    }
    live.check();
    println!("{} fills, {} refused; maker holds {} contracts; the vault and the books agree", live.fills, live.refused, live.inventory() / UNIT as i64);
    for (signature, what) in &live.sent {
        println!("  {signature}  {what}");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seed = flag(&args, "--seed", 0x9E37_79B9_7F4A_7C15);
    match args.first().map(String::as_str) {
        Some("auto") => auto(flag(&args, "--rounds", 40), seed),
        Some("mcp") => desk_svm_tests::mcp::serve(&mut Sim::new(USUAL_LIMITS, seed)),
        Some("devnet") => devnet(&args),
        _ => {
            eprintln!("usage: desk auto [--rounds N] [--seed N]   the built-in market maker runs the desk");
            eprintln!("       desk mcp [--seed N]                 a model runs it, over MCP on stdin and stdout");
            eprintln!("       desk devnet --payer KEY.json [--rounds N] [--state FILE] [--rpc URL]   the same on devnet");
            eprintln!("needs PERCOLATOR_LEAN=/path/to/percolator-lean with build/percolator.so, as scripts/test.sh");
            std::process::exit(2);
        }
    }
}
