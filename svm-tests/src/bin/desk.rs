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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seed = flag(&args, "--seed", 0x9E37_79B9_7F4A_7C15);
    match args.first().map(String::as_str) {
        Some("auto") => auto(flag(&args, "--rounds", 40), seed),
        Some("mcp") => desk_svm_tests::mcp::serve(&mut Sim::new(USUAL_LIMITS, seed)),
        _ => {
            eprintln!("usage: desk auto [--rounds N] [--seed N]   the built-in market maker runs the desk");
            eprintln!("       desk mcp [--seed N]                 a model runs it, over MCP on stdin and stdout");
            eprintln!("needs PERCOLATOR_LEAN=/path/to/percolator-lean with build/percolator.so, as scripts/test.sh");
            std::process::exit(2);
        }
    }
}
