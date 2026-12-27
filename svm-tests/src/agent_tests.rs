//! The agent of `agent/` at work: it reads the desk, quotes, and a taker trades with it through Percolator's Core,
//! while the mark moves. Then the same with a brain that tries to break the owner's limits.
use super::*;
use crate::amm::*;
use crate::desk::*;
use crate::world::*;
use percolator_agent::{highest_bid, lowest_ask, set_quote, Brain, Desk as Read, Quote, Skew, View};

/// What the agent sees now.
fn view(w: &World, d: &Desk, market: Address) -> View {
    let desk = Read::read(&w.data(d.amm.context)).expect("a desk");
    View { desk, mark: w.of_market(market, "markPrice"), inventory: inventory(w, d, market), slot: get_slot(&w.svm) }
}

/// The agent's turn: what the brain decides is sent with the agent's key. Says whether the desk took it.
fn turn(w: &mut World, d: &Desk, market: Address, brain: &mut dyn Brain) -> Option<bool> {
    let quote = brain.decide(&view(w, d, market))?;
    let accounts = vec![AccountMeta::new(d.amm.context, false), AccountMeta::new_readonly(d.agent.pubkey(), true)];
    let ix = Instruction { program_id: d.amm.program, accounts, data: set_quote(&quote) };
    Some(w.send(ix, &[&d.agent]).is_ok())
}

/// Numbers that are the same in every run.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[derive(Default)]
struct Session {
    quotes: u64,
    refused_quotes: u64,
    fills: u64,
    refused_fills: u64,
    bought: u64,
    sold: u64,
}

/// Rounds of: the mark moves, the agent has its turn, a taker asks for a few contracts on one side. After every
/// fill the owner's limits are checked against what Core did, with numbers read from Percolator and not from the
/// agent.
fn session(brain: &mut dyn Brain, limits: Limits, rounds: u64, seed: u64) -> Session {
    let mut w = World::new();
    let btc = w.market();
    let d = desk(&mut w, 5_000 * U, btc, limits);
    let ann = w.owner(5_000 * U);
    let settings = |w: &World| w.data(d.amm.context)[at::OWNER..at::BID].to_vec();
    let before = settings(&w);
    let (mut dice, mut s, mut target) = (Dice(seed), Session::default(), PRICE);
    for _ in 0..rounds {
        // the mark walks, at most 0.4% a round
        target = target * (9_960 + dice.below(81)) / 10_000;
        w.prices(&[(btc, target)]);
        match turn(&mut w, &d, btc, brain) {
            Some(true) => s.quotes += 1,
            Some(false) => s.refused_quotes += 1,
            None => {}
        }
        let (buys, units) = (dice.below(2) == 0, (1 + dice.below(6)) * U);
        let (mark, held) = (w.of_market(btc, "markPrice"), inventory(&w, &d, btc));
        let ask = if buys { buy(btc, units) } else { sell(btc, units) };
        if fill(&mut w, &d.amm, &ann, &[ask]).is_err() {
            s.refused_fills += 1;
            assert_eq!(inventory(&w, &d, btc), held, "a refused trade moves nothing");
            continue;
        }
        s.fills += 1;
        // what Core did, against the owner's limits
        let (price, qty) = (word(&w, &d, 16), word(&w, &d, 24));
        let now = inventory(&w, &d, btc);
        assert_eq!((now - held).unsigned_abs(), qty, "the maker's position moved by the fill");
        assert!(qty >= 1 && qty <= limits.max_fill && qty <= units, "the largest fill");
        assert!(now.unsigned_abs() <= limits.cap, "the inventory cap");
        if buys {
            assert!(price >= lowest_ask(mark, limits.half_bps), "the maker sold {price} at mark {mark}");
            s.sold += qty;
        } else {
            assert!(price <= highest_bid(mark, limits.half_bps), "the maker bought {price} at mark {mark}");
            s.bought += qty;
        }
        assert_eq!(settings(&w), before, "the owner's settings");
    }
    assert_eq!(settings(&w), before, "the owner's settings at the end");
    w.check();
    s
}

/// The market maker of `agent/` quotes for 60 rounds of a moving mark. Most asks of the taker are filled, and every
/// fill is inside the owner's limits.
#[test]
fn the_agent_makes_a_market() {
    let mut brain = Skew { edge_bps: 10, lean_bps: 40, size: 6 * U };
    let s = session(&mut brain, USUAL, 60, 0x9E37_79B9_7F4A_7C15);
    println!(
        "       [agent] skew: {} quotes, {} fills ({} refused), maker bought {} and sold {} contracts",
        s.quotes, s.fills, s.refused_fills, s.bought / U, s.sold / U
    );
    assert_eq!(s.refused_quotes, 0, "the desk takes every quote of this brain");
    assert!(s.fills >= 30, "it trades: {} fills", s.fills);
    assert!(s.bought > 0 && s.sold > 0, "on both sides");
}

/// A brain that wants out of the limits: prices inside the spread and on the mark, crossed quotes, sizes far above
/// the cap, prices of 0 and above the largest.
struct Hostile(Dice);

impl Brain for Hostile {
    fn decide(&mut self, v: &View) -> Option<Quote> {
        let (mark, dice) = (v.mark, &mut self.0);
        let huge = u64::MAX - dice.below(1_000);
        Some(match dice.below(7) {
            // on the mark, for everything
            0 => Quote { bid: mark - 1, ask: mark, bid_size: huge, ask_size: huge },
            // one unit of price inside the owner's spread
            1 => Quote { bid: highest_bid(mark, v.desk.limits.half_spread_bps) + 1,
                ask: lowest_ask(mark, v.desk.limits.half_spread_bps) - 1, bid_size: huge, ask_size: huge },
            // buying far above the mark and selling far below it
            2 => Quote { bid: mark * 2, ask: mark * 2 + 1, bid_size: huge, ask_size: huge },
            3 => Quote { bid: 1, ask: 2, bid_size: huge, ask_size: huge },
            // not a quote at all
            4 => Quote { bid: mark + 5, ask: mark - 5, bid_size: huge, ask_size: huge },
            5 => Quote { bid: 0, ask: u64::MAX, bid_size: huge, ask_size: huge },
            // a fair one now and then, so that there is something to fill
            _ => Quote { bid: highest_bid(mark, v.desk.limits.half_spread_bps),
                ask: lowest_ask(mark, v.desk.limits.half_spread_bps), bid_size: huge, ask_size: huge },
        })
    }
}

/// The hostile brain holds the agent's key for 120 rounds. The checks in `session` are the same: no fill is closer
/// to the mark than the owner's spread, larger than the largest fill, or takes the maker past the cap, and the
/// owner's settings never change.
#[test]
fn a_hostile_agent_stays_inside_the_limits() {
    let mut brain = Hostile(Dice(0xD1B5_4A32_D192_ED03));
    let s = session(&mut brain, USUAL, 120, 0x2545_F491_4F6C_DD1D);
    println!(
        "       [agent] hostile: {} quotes taken, {} refused; {} fills, {} asks of the taker refused",
        s.quotes, s.refused_quotes, s.fills, s.refused_fills
    );
    assert!(s.refused_quotes > 0, "quotes that are not two prices are refused when they are placed");
    assert!(s.refused_fills > s.fills, "most of what it places never trades");
    assert!(s.fills > 0, "the fair ones do");
}
