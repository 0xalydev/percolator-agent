//! percolator-lean #461 against the desk: somebody moves the premium of an empty market with trades of one unit, lets
//! funding pile up, and then hands the desk the side that owes it. The desk does not see the premium: neither the
//! request nor its accounts show it. What it has is the owner's spread.
use super::*;
use crate::amm::*;
use crate::desk::*;
use crate::new_market::Terms;
use crate::world::*;

const ZERO: i128 = 1 << 62;
const BPS: f64 = 1e8; // of a premium, in parts of PREM_FULL

struct Peg {
    mkt: Address,
    ann: Owner,
    bob: Owner,
    fees: u64,
}

fn owed_bps(w: &World, mkt: Address) -> f64 {
    (w.of_market(mkt, "fundingOwed") as i128 - ZERO) as f64 / BPS / 72_000.0
}

/// 16 trades of one unit as far above the mark as Core takes: 99% of the largest premium.
fn peg(w: &mut World, p: &mut Peg, gap_bps: u64) {
    let price = { let m = w.of_market(p.mkt, "markPrice"); m + m * gap_bps / 10_000 };
    for _ in 0..8 {
        w.send(w.trade_ix(p.mkt, &p.bob, &p.ann, 1, price), &[&p.bob.kp, &p.ann.kp]).unwrap();
        w.send(w.trade_ix(p.mkt, &p.ann, &p.bob, 1, price), &[&p.ann.kp, &p.bob.kp]).unwrap();
        p.fees += 2;
    }
}

/// Returns: bps owed when the trap closes, what the desk had at once from its spread, and what it had in the end.
fn ambush(name: &str, terms: impl Fn(&World) -> Terms, windows: u64, window: u64, limits: Limits) -> (f64, f64, f64) {
    let mut w = World::new();
    let t = terms(&w);
    let (step, gap) = (t.max_move_bps, t.im_bps - t.mm_bps);
    let mkt = w.market_with(&t);
    let d = desk(&mut w, 5_000 * U, mkt, limits);
    let (ann, bob, cat, eve) = (w.owner(100 * U), w.owner(100 * U), w.owner(100 * U), w.owner(5_000 * U));
    // one unit stays open the whole time, or nobody would owe anything
    w.send(w.trade_ix(mkt, &cat, &bob, 1, 0), &[&cat.kp, &bob.kp]).unwrap();
    let mut p = Peg { mkt, ann, bob, fees: 2 };
    for n in 0..windows {
        peg(&mut w, &mut p, gap);
        w.wait(window);
        if n + 1 < windows {
            // the price uses the whole step, so nothing of the funding is charged
            let m = w.of_market(mkt, "markPrice");
            let s = m * step / 10_000;
            w.price(mkt, if n % 2 == 0 { m + s } else { m - s });
        }
    }
    let mark = w.of_market(mkt, "markPrice");
    let start = w.money(d.owner());
    let bid = mark * (10_000 - limits.half_bps) / 10_000;
    place(&mut w, &d, bid, mark * 2, 1_000 * U);
    let mut left = limits.cap;
    while left > 0 {
        let q = left.min(limits.max_fill);
        fill(&mut w, &d.amm, &eve, &[sell(mkt, q)]).unwrap();
        left -= q;
    }
    assert_eq!(inventory(&w, &d, mkt), limits.cap as i64);
    let trap = owed_bps(&w, mkt);
    w.keeper();
    let after_fill = w.money(d.owner()) as f64 - start as f64;
    // the same price again and again, until all is charged that was owed
    let mut updates = 0;
    while owed_bps(&w, mkt) > 0.01 || updates == 0 {
        w.wait(2);
        w.price(mkt, mark);
        w.keeper();
        updates += 1;
        assert!(updates < 1000);
    }
    w.check();
    let end = w.money(d.owner()) as f64 - start as f64;
    let u = U as f64;
    println!("       [#461] {name}: {trap:.3} bps owed when the desk buys {} contracts at {} bps under the mark; \
        the desk is {:+.4} after the fills, {:+.4} after {updates} updates; pegging cost ${:.6}",
        limits.cap / U, limits.half_bps, after_fill / u, end / u, p.fees as f64 / u);
    (trap, after_fill / u, end / u)
}

/// The terms of the BTC and ETH markets on mainnet, read on 31 Dec 2026.
fn live(w: &World) -> Terms {
    Terms { im_bps: 500, mm_bps: 250, trade_fee_bps: 2, max_move_bps: 5, max_staleness: 9_000,
        funding_cfg: pack_funding_cfg(0, 0, 5, 18_000), ..w.terms() }
}

#[test]
fn a_pegged_premium_against_the_desk() {
    // one full wait for a price on the live terms
    let a = ambush("live terms, one wait of 9,000 slots", live, 1, 8_990, USUAL);
    // as much as Core lets anybody pile up: 80 hours of the largest premium
    let b = ambush("live terms, 120 waits, none charged", live, 120, 8_990, USUAL);
    let thin = Limits { half_bps: 5, ..USUAL };
    let c = ambush("the same, owner's spread of 5 bps", live, 120, 8_990, thin);
    // a market made for it: steps and cap of 75 bps, no fade, a day without a price
    let trap = |w: &World| Terms { trade_fee_bps: 2, max_staleness: 100_000, funding_cfg: pack_funding_cfg(0, 0, 75, 0), ..w.terms() };
    let e = ambush("a market made for it, one wait of 8 hours", trap, 1, 72_000, USUAL);
    // spread above what can be owed plus the fee: the desk comes out ahead even at the most
    let wide = Limits { half_bps: 55, ..USUAL };
    let f = ambush("live terms at the most, owner's spread of 55 bps", live, 120, 8_990, wide);
    // Core keeps at most ten times the largest premium (80 hours of it), and one wait comes on top
    assert!(b.0 > 50.0 && b.0 < 10.0 * 5.0 + 5.0 * 9_000.0 / 72_000.0);
    assert!(a.2 > 4.7 && b.2 < 0.0 && c.2 < -4.0 && f.2 > 0.0);
    println!("{e:?}");
}
