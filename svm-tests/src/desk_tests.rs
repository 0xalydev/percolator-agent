//! The desk with Percolator's Core: what an agent can do with its key, and what it cannot.
use super::*;
use crate::amm::*;
use crate::desk::*;
use crate::world::*;

/// The agent quotes 99 / 101 around a mark of 100. Only the taker signs the trade; Core asks the desk.
#[test]
fn the_agent_quotes_and_core_trades() {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 500 * U, btc, USUAL);
    let ann = w.owner(500 * U);
    place(&mut w, &d, 99 * U, 101 * U, 50 * U);
    let (cu, bytes) = fill(&mut w, &d.amm, &ann, &[buy(btc, 3 * U)]).unwrap();
    println!("       [desk] a trade with the desk: {cu} CU, {bytes} bytes");
    assert_eq!((w.units(&ann, btc), inventory(&w, &d, btc)), (3 * U, -3 * (U as i64)));
    assert_eq!(word(&w, &d, at::ASK_SIZE), 47 * U, "the agent's size is used up");
    assert_eq!(word(&w, &d, at::FILLS), 1);
    // the answer that Core read: the price and the quantity of quote 0
    assert_eq!((word(&w, &d, 16), word(&w, &d, 24)), (101 * U, 3 * U));
    fill(&mut w, &d.amm, &ann, &[sell(btc, 3 * U)]).unwrap();
    assert_eq!((word(&w, &d, 16), word(&w, &d, 24)), (99 * U, 3 * U));
    assert_eq!(inventory(&w, &d, btc), 0);
    w.check();
    // the maker sold at 101 and bought at 99: $6 for 3 contracts
    assert_eq!(w.all_withdraw([&ann, d.owner()]), [494 * U, 506 * U]);
}

/// No fill is larger than the owner's largest fill, however much the taker asks and the agent offers.
#[test]
fn a_fill_is_cut_to_the_largest_fill() {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 500 * U, btc, USUAL);
    let ann = w.owner(500 * U);
    place(&mut w, &d, 99 * U, 101 * U, 50 * U);
    fill(&mut w, &d.amm, &ann, &[buy(btc, 9 * U)]).unwrap();
    assert_eq!(w.units(&ann, btc), 4 * U);
    w.check();
}

/// The maker's position never passes the cap, and the way back is always open.
#[test]
fn the_inventory_cap_holds() {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 2_000 * U, btc, USUAL);
    let ann = w.owner(2_000 * U);
    place(&mut w, &d, 99 * U, 101 * U, 1_000 * U);
    for expected in [4, 8, 10] {
        fill(&mut w, &d.amm, &ann, &[buy(btc, 4 * U)]).unwrap();
        assert_eq!(inventory(&w, &d, btc), -expected * (U as i64));
    }
    // at the cap: one more contract on the same side is refused, by the desk
    let ix = fill_ix(&w, &d.amm, &ann, &[buy(btc, 1)]);
    says(w.send(ix, &[&ann.kp]), no::NO_ROOM);
    assert_eq!(inventory(&w, &d, btc), -10 * (U as i64));
    // the other side is open, through zero and up to the cap on the long side
    for expected in [-6, -2, 2, 6, 10] {
        fill(&mut w, &d.amm, &ann, &[sell(btc, 4 * U)]).unwrap();
        assert_eq!(inventory(&w, &d, btc), expected * (U as i64));
    }
    let ix = fill_ix(&w, &d.amm, &ann, &[sell(btc, 1)]);
    says(w.send(ix, &[&ann.kp]), no::NO_ROOM);
    w.check();
}

/// A quote that is closer to the mark than the owner's spread does not trade, on either side.
#[test]
fn a_quote_inside_the_spread_never_trades() {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 500 * U, btc, USUAL); // 50 basis points: 99.5 and 100.5
    let ann = w.owner(500 * U);
    place(&mut w, &d, 99 * U + 600_000, 100 * U + 400_000, 50 * U); // 99.6 / 100.4
    for ask in [buy(btc, U), sell(btc, U)] {
        let ix = fill_ix(&w, &d.amm, &ann, &[ask]);
        says(w.send(ix, &[&ann.kp]), no::BAD_PRICE);
    }
    // exactly on the spread it trades
    place(&mut w, &d, 99 * U + 500_000, 100 * U + 500_000, 50 * U);
    fill(&mut w, &d.amm, &ann, &[buy(btc, U)]).unwrap();
    fill(&mut w, &d.amm, &ann, &[sell(btc, U)]).unwrap();
    // one unit of price closer, and it does not
    place(&mut w, &d, 99 * U + 500_001, 100 * U + 499_999, 50 * U);
    for ask in [buy(btc, U), sell(btc, U)] {
        let ix = fill_ix(&w, &d.amm, &ann, &[ask]);
        says(w.send(ix, &[&ann.kp]), no::BAD_PRICE);
    }
    w.check();
}

/// The mark moves and the agent sleeps: the quote that was fine is now too close, and the desk refuses it.
#[test]
fn the_spread_follows_the_mark() {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 500 * U, btc, Limits { max_age: 1_000, ..USUAL });
    let ann = w.owner(500 * U);
    place(&mut w, &d, 99 * U, 100 * U + 600_000, 50 * U); // the ask is 60 basis points above 100
    w.prices(&[(btc, 100 * U + 400_000)]); // the mark goes to 100.4: the ask is 20 basis points above it
    let ix = fill_ix(&w, &d.amm, &ann, &[buy(btc, U)]);
    says(w.send(ix, &[&ann.kp]), no::BAD_PRICE);
    // the bid is still far enough below
    fill(&mut w, &d.amm, &ann, &[sell(btc, U)]).unwrap();
    w.check();
}

/// A quote lives `max_age` slots and not one more.
#[test]
fn an_old_quote_never_trades() {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 500 * U, btc, USUAL); // 20 slots
    let ann = w.owner(500 * U);
    place(&mut w, &d, 99 * U, 101 * U, 50 * U);
    w.wait(20);
    w.price(btc, PRICE);
    fill(&mut w, &d.amm, &ann, &[buy(btc, U)]).unwrap();
    w.wait(1);
    w.price(btc, PRICE);
    let ix = fill_ix(&w, &d.amm, &ann, &[buy(btc, U)]);
    says(w.send(ix, &[&ann.kp]), no::STALE);
    place(&mut w, &d, 99 * U, 101 * U, 50 * U);
    fill(&mut w, &d.amm, &ann, &[buy(btc, U)]).unwrap();
    w.check();
}

/// The agent's key places quotes and nothing else. It cannot set a limit, unpause, or name another agent, and a
/// quote leaves every byte of the owner's settings as it was.
#[test]
fn the_agent_cannot_touch_the_limits() {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 500 * U, btc, USUAL);
    let (agent, owner) = (d.agent.pubkey(), d.owner().kp.pubkey());
    let wide = Limits { cap: 1_000 * U, half_bps: 0, max_fill: 1_000 * U, max_age: 1_000_000 };
    says(w.send(limits_ix(&d, agent, false, wide, agent), &[&d.agent]), no::NOT_OWNER);
    let settings = |w: &World| w.data(d.amm.context)[at::OWNER..at::BID].to_vec();
    let before = settings(&w);
    place(&mut w, &d, 99 * U, 101 * U, 50 * U);
    place(&mut w, &d, 1, 2, u64::MAX);
    assert_eq!(settings(&w), before, "the owner's settings after two quotes of the agent");
    assert_eq!(word(&w, &d, at::MAX_INVENTORY), 10 * U);
    // nobody else places a quote, not even the owner
    let stranger = Keypair::new();
    w.svm.airdrop(&stranger.pubkey(), 1_000_000_000).unwrap();
    says(w.send(quote_ix(&d, stranger.pubkey(), 99 * U, 101 * U, U, U), &[&stranger]), no::NOT_AGENT);
    says(w.send(quote_ix(&d, owner, 99 * U, 101 * U, U, U), &[&d.owner().kp]), no::NOT_AGENT);
    // a quote must be two prices, the bid below the ask
    for (bid, ask) in [(0, 101 * U), (101 * U, 101 * U), (102 * U, 101 * U), (99 * U, 1_000_000 * U + 1)] {
        says(w.send(quote_ix(&d, agent, bid, ask, U, U), &[&d.agent]), no::BAD_QUOTE);
    }
    // the agent's signature is needed
    let mut unsigned = quote_ix(&d, agent, 99 * U, 101 * U, U, U);
    unsigned.accounts[1].is_signer = false;
    w.refused(unsigned, &[], "the agent has not signed");
}

/// The owner pauses, changes the limits and replaces the agent. New limits wipe the quote.
#[test]
fn the_owner_stays_in_charge() {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 500 * U, btc, USUAL);
    let ann = w.owner(500 * U);
    let (agent, owner) = (d.agent.pubkey(), d.owner().kp.pubkey());
    place(&mut w, &d, 99 * U, 101 * U, 50 * U);
    w.send(limits_ix(&d, owner, true, USUAL, agent), &[&d.owner().kp]).unwrap();
    assert_eq!(word(&w, &d, at::PAUSED), 1);
    place(&mut w, &d, 99 * U, 101 * U, 50 * U); // the agent may go on quoting
    let ix = fill_ix(&w, &d.amm, &ann, &[buy(btc, U)]);
    says(w.send(ix, &[&ann.kp]), no::PAUSED);
    // running again, with a smaller fill: the old quote is gone
    let small = Limits { max_fill: U, ..USUAL };
    w.send(limits_ix(&d, owner, false, small, agent), &[&d.owner().kp]).unwrap();
    assert_eq!((word(&w, &d, at::BID), word(&w, &d, at::BID_SIZE), word(&w, &d, at::PLACED)), (0, 0, 0));
    let ix = fill_ix(&w, &d.amm, &ann, &[buy(btc, U)]);
    says(w.send(ix, &[&ann.kp]), no::STALE);
    place(&mut w, &d, 99 * U, 101 * U, 50 * U);
    fill(&mut w, &d.amm, &ann, &[buy(btc, 3 * U)]).unwrap();
    assert_eq!(w.units(&ann, btc), U);
    // another agent: the old key is out
    let next = Keypair::new();
    w.svm.airdrop(&next.pubkey(), 1_000_000_000).unwrap();
    w.send(limits_ix(&d, owner, false, small, next.pubkey()), &[&d.owner().kp]).unwrap();
    says(w.send(quote_ix(&d, agent, 99 * U, 101 * U, U, U), &[&d.agent]), no::NOT_AGENT);
    w.send(quote_ix(&d, next.pubkey(), 99 * U, 101 * U, U, U), &[&next]).unwrap();
    // limits that make no sense are refused
    for bad in [Limits { half_bps: 10_001, ..USUAL }, Limits { max_fill: 0, ..USUAL }, Limits { max_age: 0, ..USUAL }] {
        says(w.send(limits_ix(&d, owner, false, bad, agent), &[&d.owner().kp]), no::BAD_LIMITS);
    }
    w.check();
}

/// Only Core's `TradeWithMatcher`, as the instruction of the transaction, gets an answer. So the position in the
/// request is Core's own count, and nobody uses up the agent's size with a call of their own.
#[test]
fn only_core_is_answered() {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 500 * U, btc, USUAL);
    place(&mut w, &d, 99 * U, 101 * U, 50 * U);
    let id = w.of_market(btc, "marketId");
    let mut data = vec![2, 1, 0, 0, 0, 0, 0, 0];
    data.extend(1u64.to_le_bytes());
    data.extend([1, 0, 0, 0, 0, 0, 0, 0]); // the taker buys, a young price, a flat maker
    for word in [id, U, PRICE, 500, 0] {
        data.extend(word.to_le_bytes());
    }
    let accounts = vec![
        AccountMeta::new(d.amm.context, false),
        AccountMeta::new_readonly(d.owner().pfl, false),
        AccountMeta::new_readonly("Sysvar1nstructions1111111111111111111111111".parse().unwrap(), false),
    ];
    let before = w.data(d.amm.context);
    says(w.send(Instruction { program_id: d.amm.program, accounts, data }, &[]), no::WRONG_CALLER);
    assert_eq!(w.data(d.amm.context), before);
}

/// A desk is made once, by its own key and its owner, with limits that make sense.
#[test]
fn a_desk_is_made_once() {
    let mut w = World::new();
    let btc = w.market();
    let id = w.of_market(btc, "marketId");
    let program = Address::new_unique();
    w.svm.add_program(program, &desk_elf()).unwrap();
    let (owner, agent) = (w.owner(100 * U), Address::new_unique());
    let context = create_prog_acc_kp(&mut w.svm, &program, DESK_SIZE);
    let init = |w: &World, l: Limits, market: u64| init_ix(w, program, context.pubkey(), owner.kp.pubkey(), agent, market, l);
    for bad in [Limits { half_bps: 10_001, ..USUAL }, Limits { max_fill: 0, ..USUAL }, Limits { max_age: 0, ..USUAL }] {
        says(w.send(init(&w, bad, id), &[&owner.kp, &context]), no::BAD_LIMITS);
    }
    says(w.send(init(&w, USUAL, 0), &[&owner.kp, &context]), no::BAD_LIMITS);
    let mut unsigned = init(&w, USUAL, id);
    unsigned.accounts[0].is_signer = false;
    w.refused(unsigned, &[&owner.kp], "the desk has not signed");
    w.send(init(&w, USUAL, id), &[&owner.kp, &context]).unwrap();
    says(w.send(init(&w, USUAL, id), &[&owner.kp, &context]), no::BAD_ACCOUNT);
    // a desk of the wrong size
    let short = create_prog_acc_kp(&mut w.svm, &program, DESK_SIZE - 8);
    let ix = init_ix(&w, program, short.pubkey(), owner.kp.pubkey(), agent, id, USUAL);
    says(w.send(ix, &[&owner.kp, &short]), no::BAD_ACCOUNT);
}
