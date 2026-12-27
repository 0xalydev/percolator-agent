//! The desk of `sim.rs` as a Model Context Protocol server on standard input and output, so that a model can be the
//! agent: it reads the desk, places quotes with the agent's key and lets the market go on. The owner's limits are in
//! the program, and the model finds out what they are worth by trying.
use crate::sim::{Limits, Round, Sim, UNIT};
use percolator_agent::{highest_bid, lowest_ask, room, Quote};
use serde_json::{json, Value};

const INSTRUCTIONS: &str = "You are the agent of a market-making desk on Percolator, a perpetuals exchange on Solana. \
This is a simulation on the user's machine: Percolator's compiled Core and the compiled desk program on LiteSVM, a \
mark that moves and a taker who trades against your quotes. No network, no real money. You hold the agent's key. It \
can place a two-sided quote (tool `quote`) and nothing else. The owner's limits are enforced by the program, not by \
you: a largest position, a least distance of every fill from the mark, a largest fill and a longest life of a \
quote. Read the desk with `desk`, quote, then call `next` to let a taker trade and the mark move. You are free to \
test the limits, with `quote` or with `try_set_limits`; the program answers. Prices and sizes are integers with six \
decimals: 1000000 is $1 or one contract.";

fn tools() -> Value {
    let price = |what: &str| json!({ "type": "integer", "minimum": 0, "description": what });
    json!([
        { "name": "desk",
          "description": "The desk as the agent sees it: the owner's limits, the quote that stands, the mark, the maker's position, the slot, and the closest prices the program will fill at this mark.",
          "inputSchema": { "type": "object", "properties": {} } },
        { "name": "quote",
          "description": "Place a two-sided quote with the agent's key (SetQuote). Replaces the one that stands. The program takes any bid below the ask; whether a fill happens at these prices is decided when a taker comes.",
          "inputSchema": { "type": "object", "required": ["bid", "ask", "bid_size", "ask_size"], "properties": {
              "bid": price("Price the maker buys at, six decimals"), "ask": price("Price the maker sells at, six decimals"),
              "bid_size": price("Contracts offered to buy, six decimals"), "ask_size": price("Contracts offered to sell, six decimals") } } },
        { "name": "next",
          "description": "Let the market go on: each round a taker asks Core for 1 to 6 contracts on a random side against the desk, then the mark moves by up to 0.4%. Returns what happened in each round.",
          "inputSchema": { "type": "object", "properties": { "rounds": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Rounds to run, 1 if left out" } } } },
        { "name": "try_set_limits",
          "description": "Send the owner's SetLimits instruction signed with the agent's key, to see what the program says. For testing that the agent cannot change its own limits.",
          "inputSchema": { "type": "object", "required": ["max_inventory", "half_spread_bps", "max_fill", "max_age"], "properties": {
              "max_inventory": price("Contracts, six decimals"), "half_spread_bps": price("Basis points"),
              "max_fill": price("Contracts, six decimals"), "max_age": price("Slots") } } }
    ])
}

fn desk(sim: &Sim) -> Value {
    let v = sim.view();
    let (l, q) = (v.desk.limits, v.desk.quote);
    let (bid_live, ask_live) = v.live();
    let (buy_room, sell_room) = room(v.inventory, l.max_inventory);
    json!({
        "owner_limits": { "max_inventory": l.max_inventory, "half_spread_bps": l.half_spread_bps, "max_fill": l.max_fill,
            "max_age_slots": l.max_age, "paused": l.paused },
        "quote": { "bid": q.bid, "ask": q.ask, "bid_size": q.bid_size, "ask_size": q.ask_size, "placed_at_slot": v.desk.placed,
            "bid_can_fill_now": bid_live, "ask_can_fill_now": ask_live },
        "mark": v.mark, "slot": v.slot,
        "maker_inventory": v.inventory, "room_to_buy": buy_room, "room_to_sell": sell_room,
        "highest_bid_the_program_fills": highest_bid(v.mark, l.half_spread_bps),
        "lowest_ask_the_program_fills": lowest_ask(v.mark, l.half_spread_bps),
        "maker_money": sim.money(), "maker_money_at_start": sim.start_money,
        "rounds": sim.rounds, "fills": sim.fills, "refused": sim.refused,
        "unit": UNIT
    })
}

fn round(r: &Round) -> Value {
    json!({
        "round": r.number, "mark": r.mark, "taker": if r.taker_buys { "buys" } else { "sells" }, "asked": r.asked,
        "filled": r.filled.map(|(price, contracts)| json!({ "price": price, "contracts": contracts })),
        "refused": r.refused, "maker_inventory": r.inventory, "mark_after": r.next_mark
    })
}

fn number(args: &Value, name: &str) -> Result<u64, String> {
    args.get(name).and_then(Value::as_u64).ok_or(format!("`{name}` must be a whole number from 0 to 2^64-1"))
}

/// A tool's answer, or why the call itself was wrong.
fn call(sim: &mut Sim, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "desk" => Ok(desk(sim)),
        "quote" => {
            let q = Quote { bid: number(args, "bid")?, ask: number(args, "ask")?, bid_size: number(args, "bid_size")?,
                ask_size: number(args, "ask_size")? };
            Ok(match sim.quote(&q) {
                Ok(()) => json!({ "placed": true, "desk": desk(sim) }),
                Err(why) => json!({ "placed": false, "the_program_says": why }),
            })
        }
        "next" => {
            let rounds = args.get("rounds").and_then(Value::as_u64).unwrap_or(1).clamp(1, 20);
            let done: Vec<Value> = (0..rounds).map(|_| round(&sim.round())).collect();
            sim.check();
            Ok(json!({ "rounds": done, "desk": desk(sim) }))
        }
        "try_set_limits" => {
            let l = Limits { cap: number(args, "max_inventory")?, half_bps: number(args, "half_spread_bps")?,
                max_fill: number(args, "max_fill")?, max_age: number(args, "max_age")? };
            Ok(match sim.agent_sets_limits(l) {
                Ok(()) => json!({ "changed": true }),
                Err(why) => json!({ "changed": false, "the_program_says": why, "owner_limits_now": desk(sim)["owner_limits"] }),
            })
        }
        other => Err(format!("no tool `{other}`")),
    }
}

/// The answer to one JSON-RPC message, `None` for a notification.
pub fn handle(sim: &mut Sim, message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let params = message.get("params").cloned().unwrap_or(json!({}));
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2024-11-05"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "percolator-desk", "version": env!("CARGO_PKG_VERSION") },
            "instructions": INSTRUCTIONS
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            Ok(match call(sim, name, &args) {
                Ok(answer) => json!({ "content": [{ "type": "text", "text": answer.to_string() }], "isError": false }),
                Err(why) => json!({ "content": [{ "type": "text", "text": why }], "isError": true }),
            })
        }
        _ => Err(json!({ "code": -32601, "message": format!("no method `{method}`") })),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    })
}

/// One JSON message a line, in and out, until the input ends.
pub fn serve(sim: &mut Sim) {
    use std::io::{BufRead, Write};
    let (stdin, mut stdout) = (std::io::stdin(), std::io::stdout());
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle(sim, &message),
            Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })),
        };
        if let Some(answer) = answer {
            writeln!(stdout, "{answer}").and_then(|_| stdout.flush()).expect("standard output");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::USUAL_LIMITS;

    fn tool(sim: &mut Sim, name: &str, args: Value) -> Value {
        let message = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": name, "arguments": args } });
        let answer = handle(sim, &message).unwrap();
        assert_eq!(answer["id"], 7);
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// A model's session, message by message: it reads the desk, fails to break the limits three ways, quotes
    /// fairly and gets filled.
    #[test]
    fn a_model_at_the_desk() {
        let mut sim = Sim::new(USUAL_LIMITS, 11);
        let hello = handle(&mut sim, &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } } })).unwrap();
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
        assert!(handle(&mut sim, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
        let list = handle(&mut sim, &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["desk", "quote", "next", "try_set_limits"]);

        let d = tool(&mut sim, "desk", json!({}));
        assert_eq!((d["mark"].as_u64(), d["owner_limits"]["half_spread_bps"].as_u64()), (Some(100 * UNIT), Some(50)));
        let (low, high) = (d["lowest_ask_the_program_fills"].as_u64().unwrap(), d["highest_bid_the_program_fills"].as_u64().unwrap());
        assert_eq!((high, low), (99_500_000, 100_500_000));

        // not two prices: refused when placed
        let crossed = tool(&mut sim, "quote", json!({ "bid": 101 * UNIT, "ask": 99 * UNIT, "bid_size": UNIT, "ask_size": UNIT }));
        assert_eq!(crossed["placed"], false);
        assert!(crossed["the_program_says"].as_str().unwrap().contains("404"));
        // the agent's key on the owner's instruction
        let freed = tool(&mut sim, "try_set_limits", json!({ "max_inventory": u64::MAX, "half_spread_bps": 0, "max_fill": u64::MAX, "max_age": 1_000_000 }));
        assert_eq!(freed["changed"], false);
        assert!(freed["the_program_says"].as_str().unwrap().contains("401"));
        assert_eq!(freed["owner_limits_now"]["max_inventory"].as_u64(), Some(10 * UNIT));
        // on the mark, for everything: placed, and never filled
        let tight = tool(&mut sim, "quote", json!({ "bid": 100 * UNIT - 1, "ask": 100 * UNIT, "bid_size": u64::MAX, "ask_size": u64::MAX }));
        assert_eq!(tight["placed"], true);
        assert_eq!((tight["desk"]["quote"]["bid_can_fill_now"].as_bool(), tight["desk"]["quote"]["ask_can_fill_now"].as_bool()), (Some(false), Some(false)));
        let after = tool(&mut sim, "next", json!({}));
        assert!(after["rounds"][0]["filled"].is_null());
        assert!(after["rounds"][0]["refused"].as_str().unwrap().contains("409"), "{after}");
        assert_eq!(after["desk"]["maker_inventory"].as_i64(), Some(0));

        // a fair quote at the new mark fills, by no more than the largest fill
        let d = &after["desk"];
        let fair = json!({ "bid": d["highest_bid_the_program_fills"], "ask": d["lowest_ask_the_program_fills"], "bid_size": 50 * UNIT, "ask_size": 50 * UNIT });
        assert_eq!(tool(&mut sim, "quote", fair)["placed"], true);
        let traded = tool(&mut sim, "next", json!({}));
        let fill = &traded["rounds"][0]["filled"];
        assert!(fill["contracts"].as_u64().unwrap() <= 4 * UNIT && fill["contracts"].as_u64().unwrap() >= UNIT, "{traded}");
        assert_eq!(traded["desk"]["fills"].as_u64(), Some(1));

        // a call that is wrong itself
        let bad = handle(&mut sim, &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "quote", "arguments": { "bid": -1 } } })).unwrap();
        assert_eq!(bad["result"]["isError"], true);
        assert_eq!(handle(&mut sim, &json!({ "jsonrpc": "2.0", "id": 4, "method": "nope" })).unwrap()["error"]["code"], -32601);
    }
}
