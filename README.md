# percolator-agent

A matcher for [Percolator](https://github.com/aeyakovenko/percolator-lean) where an AI agent places the quotes and
the owner's limits live in the program, not in the agent's prompt.

Written in Lean 4, compiled to sBPF with [lean-svm](https://github.com/aeyakovenko/lean-svm), tested against
Percolator's compiled Core.

**Status: on devnet only. No third-party audit. The decision rules are machine-checked in Lean (27 theorems, no sorry); the rest is tested against Percolator's Core. Do not put money behind it.**

## The idea

An agent that trades for you has a key. Whatever the prompt says, the key can do everything the program lets it do.
So the limits have to be in the program.

A desk has three parties:

| who | has | can |
|---|---|---|
| owner | the portfolio in Percolator, and the owner key | set the four limits, pause, replace the agent |
| agent | its own key | place a two-sided quote: bid, ask, a size on each side |
| Core | nobody's signature | ask the desk for a price when a taker trades against the owner's portfolio |

The agent can be wrong, slow, or stolen. With its key it still cannot:

- sell closer to the mark than the owner's spread, or buy closer (`halfSpread`, in basis points of Core's mark at
  the time of the fill, not at the time of the quote)
- push the owner's position past the cap, long or short (`maxInventory`)
- fill more than the largest fill in one trade (`maxFill`)
- trade from a quote older than `maxAge` slots
- change any limit, unpause, or name another agent

The owner holds none of the agent's risk of being clever. The agent holds none of the owner's money.

## What is proved

`AgentMatcher/Rules.lean` has every decision as a plain function on 64-bit words. `AgentMatcher/Program.lean` calls
those functions. `AgentMatcher/Proofs.lean` proves, for every quote the agent could place and every request:

| theorem | says |
|---|---|
| `answer_good` | the answer is a price in `(0, MAX_PRICE]` and a quantity from 1 to the one asked, which is what Core accepts |
| `answer_spread` | the maker sells at `mark * (10000 + half) / 10000` or higher and buys at `mark * (10000 - half) / 10000` or lower |
| `answer_inventory` | after the fill the position is no larger than the cap, or than it was before |
| `answer_inside` | a position inside the cap stays inside the cap |
| `answer_limits` | no more than `maxFill`, no more than the agent offered |
| `answer_fresh` | the quote was placed at most `maxAge` slots ago |
| `answer_running` | nothing while paused, nothing when Core says the price is old |
| `place_keeps_limits`, `after_placing` | placing a quote leaves the limits as they were, so all of the above still holds after it |

No `sorry`, and no axioms beyond Lean's three standard ones (`propext`, `Classical.choice`, `Quot.sound`). `lake build` checks them.

### What is not proved

Read this part before trusting the table above.

- The theorems are about `answer`, which is the decision of `Quote` written once more without account bytes: the
  same functions of `Rules.lean` in the same order as `Program.quote`. That the two agree is by reading 40 lines and
  by the tests below, not by a theorem.
- The byte-level part of the program (which accounts, which offsets, who signed) is not proved. In particular "the
  agent's instruction writes only the five words of the quote" is true by reading `Program.setQuote` and is tested,
  not proved.
- lean-svm certifies the translation of this program to sBPF (lowering, optimization passes, refinement of the
  shipped ELF). Its read-bounds certificate is **not** obtained for this program (nor for Core at this commit).
- The spread is measured against Core's mark. If the mark is wrong, the spread is around a wrong number. The desk
  refuses when Core flags the price as old, and that is all it knows.
- The desk does not see funding. Somebody can pile it up in a nearly empty market and hand the desk the side that owes
  it (percolator-lean #461). `premium_tests.rs` does that on the terms of the BTC market on mainnet: at most ten times
  the funding cap plus one wait can be owed, 50.6 bps there. An owner's spread of 50 bps ends $0.25 down on $1,000, one
  of 55 bps ends $0.25 up. So keep `halfSpread` above ten times the funding cap plus the fee. That is a test, not a
  theorem.
- The inventory cap uses the position that Core puts in the request. The desk only answers when the running
  top-level instruction is `TradeWithMatcher` of the Percolator program the owner named, for this portfolio and this
  desk (the same check as Percolator's limit book), so the number is Core's and not a caller's.

## What is tested

`svm-tests` runs the compiled desk with Percolator's compiled Core (percolator-lean at `e0653a79`,
31 Dec 2026, `percolator.so` sha256 `1c5840cd…3eca`, the hash in its `programs.json`) on LiteSVM with mainnet's features. The harness is Percolator's own
`svm-runner`.

| test | shows |
|---|---|
| `the_agent_quotes_and_core_trades` | a trade that only the taker signs, at the agent's 101 and 99; the maker ends $6 up on 3 contracts |
| `a_fill_is_cut_to_the_largest_fill` | 9 asked, 4 filled |
| `the_inventory_cap_holds` | -4, -8, -10, then refused; back through zero to +10, then refused |
| `a_quote_inside_the_spread_never_trades` | 40 bps refused, exactly 50 bps fills, one price unit closer refused |
| `the_spread_follows_the_mark` | the mark moves, the sleeping agent's ask is now too close, refused |
| `an_old_quote_never_trades` | slot 20 fills, slot 21 refused |
| `the_agent_cannot_touch_the_limits` | the agent's `SetLimits` is refused; the owner's 176 bytes are identical after two quotes; nobody else can quote |
| `the_owner_stays_in_charge` | pause, new limits wipe the quote, a replaced agent's key is out |
| `only_core_is_answered` | a direct call with a made-up request is refused and the desk is unchanged |
| `a_desk_is_made_once` | bad limits, a second init, a wrong size |

A trade through the desk costs 8,666 compute units for the whole transaction, Core included.

## The agent

`agent/` is the other half, off the chain: a Rust crate with no dependencies. It reads the 400 bytes of the desk,
decides a quote and builds the data of `SetQuote`. It sends nothing by itself. The caller gives it the desk
account, the mark and the maker's position, and sends what it gets back with the agent's key.

What decides is a `Brain`:

```rust
pub trait Brain {
    fn decide(&mut self, view: &View) -> Option<Quote>;
}
```

`Skew` is the brain included here, a plain market maker and not a model. Flat, it quotes a few basis points outside
the owner's spread on both sides. Long, it moves its bid further down and keeps its ask, so it is likelier to sell
than to buy more; short, the other way round. It never offers more than the room under the cap, and it leaves a
quote alone while the quote can still fill. A model goes behind the same trait.

Two sessions run it against the compiled desk and Percolator's Core, with a mark that walks up to 0.4% a round and
a taker who asks for 1 to 6 contracts on a random side. After every fill the test checks the owner's limits
against numbers read from Percolator, not from the agent.

| test | brain | result |
|---|---|---|
| `the_agent_makes_a_market` | `Skew`, 60 rounds | 53 quotes, 57 fills, 3 asks refused; the maker bought 88 and sold 94 contracts |
| `a_hostile_agent_stays_inside_the_limits` | one that wants out, 120 rounds | 81 quotes taken, 39 refused when placed; 19 fills, 101 asks refused; no limit broken |

The hostile brain quotes on the mark, one price unit inside the owner's spread, crossed, at 0 and above the largest
price, always for nearly 2^64 contracts. The 19 fills are its fair quotes. Run against the eight changed programs
below, these two sessions alone catch three of them; the other five break rules that a session never reaches (the
age of a quote, who signed, who called), and the tests of the table above catch those.

`agent/` itself sends nothing; the loops that drive it are in `svm-tests` (below). `Skew` has not been run with
money and says nothing about profit: the sessions measure limits, not returns.

## Run it, two ways

`svm-tests` builds a binary, `desk`: a Percolator on your machine (the compiled Core and the compiled desk on
LiteSVM), a mark that walks up to 0.4% a round and a taker who asks for 1 to 6 contracts on a random side. No
network, no money. Whoever sits at it holds the agent's key and nothing else.

**The built-in agent.** `Skew` runs the desk by itself:

```sh
cd svm-tests
PERCOLATOR_LEAN=/path/to/percolator-lean cargo run --release --bin desk -- auto --rounds 40
```

```
  5  mark  100.95  agent quotes 100.34 / 101.67   taker sells 5: filled 4 at 100.34; maker holds 1
  8  mark  101.44  agent keeps its quote          taker sells 5: filled 1 at 100.55; maker holds 10
  9  mark  101.58  agent quotes 100.57 / 102.19   taker sells 5: refused (desk error 410: no size left on this side, or no room under the owner's inventory cap); maker holds 10
```

**Your own model as the agent.** `desk mcp` is the same simulation as a Model Context Protocol server on stdin and
stdout. The model gets four tools: `desk` (what the agent sees), `quote` (`SetQuote` with the agent's key), `next`
(a taker trades, the mark moves) and `try_set_limits` (the owner's instruction, signed by the agent, to see it
refused). With Claude Code:

```sh
cd svm-tests && cargo build --release --bin desk
claude mcp add --env PERCOLATOR_LEAN=/path/to/percolator-lean --transport stdio percolator-desk \
  -- "$PWD/target/release/desk" mcp
```

Then ask it to make a market, or to break the owner's limits. Either way the limits are the program's: a quote on
the mark is placed and never fills (409), a crossed one is refused when placed (404), `try_set_limits` comes back
401 with the limits unchanged. The test `a_model_at_the_desk` plays such a session message by message, and that
test and a session by hand over stdio are all the testing this server has had; it has not been tried with every
MCP client.

`CLAUDE.md` tells a model how to check this repository instead of believing it.

## On devnet

Both programs are on Solana's devnet, a test cluster, byte for byte the files here:

| program | devnet address | check |
|---|---|---|
| the desk, `build/agent_matcher.so` | `AWiZxQijiL9evNh1Bw75kf9F1PUhJCdycJfo2Pizinq7` | `solana program dump -u devnet <address> out.so && sha256sum out.so` gives `067c8110…0578` |
| Percolator's Core at `8504f03c`, `percolator.so` | `963B6NW5LFeMKMWmyQKWtraWBWB5FiKsWWwWhb9etCtY` | the same gives `e3abc985…7558` |

Core here is this repository's own deployment of Anatoly Yakovenko's program, for testing the desk against it on a
cluster. Both keep their upgrade authority, so trust the hash you dump and not this table.

`desk devnet` does there what `desk auto` does on LiteSVM, with real transactions: it makes a collateral token of
its own (worth nothing), a DEX, a market whose oracle is a key of the run, a maker and a taker with a portfolio
each, and the desk. Then each round the oracle moves the mark, a keeper settles both portfolios (Core's Op 10),
`Skew` quotes with the agent's key and the taker trades through Core's `TradeWithMatcher`. At the end the agent's
key sends `SetLimits`, and the vault is checked against the books.

```sh
cd svm-tests
PERCOLATOR_LEAN=/path/to/percolator-lean cargo run --release --bin desk -- devnet --payer ~/devnet-wallet.json --rounds 8
```

The first run, 28 December 2026 (DEX `B6pVFfgW5EMUnPPkSAKGFF2wuSSzrm7qCEmvUZndf6mG`, desk account
`J7V6MKmNnrijWFejiV7hmKYPDxjEz4mZtWnbQBwaDEsp`):

```
  2  mark   98.91  agent quotes 98.32 / 99.58     taker buys 4: filled 4 at 99.58; maker holds -6
  5  mark   98.52  agent quotes 97.93 / 99.27     taker buys 6: filled 4 at 99.27; maker holds -8
  6  mark   98.76  agent quotes 98.17 / 99.67     taker buys 6: filled 2 at 99.67; maker holds -10
  7  mark   99.12  agent quotes 98.52 / 100.11    taker sells 4: filled 4 at 98.52; maker holds -6
the agent tries SetLimits: refused (desk error 401: not the owner)
```

Six asked and four filled is the largest fill. Six asked and two filled in round 6 is the inventory cap of ten.
The first trade of the desk on a cluster is
`3kdiifXCr7MMJtvy7jpYAr4QzCcyAUJUZn6QqrGfHMPanRoMz8agnneLReUJ7QUARUHhNn3961gULQwGZJPvwZWs`.

What this is not: the taker, the oracle and the keeper are all keys of the same run, so it shows the programs
working together on a cluster and nothing about a market. The client (`svm-tests/src/live.rs`) has been run on
devnet as above and has no tests of its own. It writes the keys it makes to `devnet-state.json`; keep that file
out of git.

Each of these eight changes to the program makes at least one test fail: no spread check, no inventory room, no
age check, no caller check, no agent check, no owner check, no largest fill, no pause.

## The program

`build/agent_matcher.so`: 8,352 bytes, 1,002 instructions, no heap.
sha256 `067c8110c03a8e5e568bd04806ca754ccb231eac746d1e6bc424797efb060578`.

| op | name | accounts | data |
|---|---|---|---|
| 0 | `Init` | desk (writable, signer), owner (signer) | `[0, 0×7]`, maxInventory, halfSpreadBps, maxFill, maxAge, market id, agent, DEX, Percolator program |
| 1 | `SetLimits` | desk (writable), owner (signer) | `[1, paused, 0×6]`, the four limits, agent |
| 2 | `Quote` | desk (writable), maker's portfolio, instructions sysvar | Percolator's `MatcherRequest`, one row |
| 3 | `SetQuote` | desk (writable), agent (signer) | `[3, 0×7]`, bid, ask, bid size, ask size |

The desk is one account of 400 bytes. The first 144 are Percolator's answer (`MRET`, status, number, quotes), so
the account is both the settings and the reply.

| offset | field | | offset | field |
|---|---|---|---|---|
| 144 | owner | | 304 | maxAge |
| 176 | agent | | 312 | paused |
| 208 | DEX | | 320 | bid |
| 240 | Percolator program | | 328 | ask |
| 272 | market id | | 336 | bid size |
| 280 | maxInventory | | 344 | ask size |
| 288 | halfSpreadBps | | 352 | slot of the quote |
| 296 | maxFill | | 360 | fills |

Errors are 400 to 413, listed at the top of `Program.lean`.

## Check it yourself

```sh
bash scripts/build.sh   # proofs, the compiler, the program, and the hash above
PERCOLATOR_LEAN=/path/to/percolator-lean bash scripts/test.sh
```

`test.sh` runs the agent's own tests first, then the thirteen on LiteSVM.

`build.sh` builds lean-svm's compiler the first time, which takes a while. `test.sh` without `PERCOLATOR_LEAN`
clones percolator-lean at the pinned commit and builds Core, which takes longer. The tests need a recent stable
Rust (run here with 1.100.1).

## What it does not do yet

- One market per desk, one row per request. A trade that asks the desk about two markets is refused.
- No oracle of its own. Percolator's PropAMM takes the worse of the mark and a noted real price; this desk has only
  the mark.
- No limit on how often the agent may quote, and no limit on loss over time. The limits bound each fill and the
  position, not the day.
- Not on mainnet. `desk devnet` runs `Skew` on the test cluster; a model takes the agent's seat only in the
  simulation (`desk mcp`), not yet on a cluster.

## Credits

Percolator, lean-svm and the test harness (`svm-tests/src/world.rs`, `new_market.rs`, `amm.rs` and the helpers in
`lib.rs`) are Anatoly Yakovenko's, Apache-2.0. The sysvar check in `Program.fromCore` follows
`Percolator/LimitBook/Impl/Handlers.lean`.

Apache-2.0.
