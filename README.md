# percolator-agent

A matcher for [Percolator](https://github.com/aeyakovenko/percolator-lean) where an AI agent places the quotes and
the owner's limits live in the program, not in the agent's prompt.

Written in Lean 4, compiled to sBPF with [lean-svm](https://github.com/aeyakovenko/lean-svm), tested against
Percolator's compiled Core.

**Status: not deployed, not audited. Do not put money behind it.**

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
- The inventory cap uses the position that Core puts in the request. The desk only answers when the running
  top-level instruction is `TradeWithMatcher` of the Percolator program the owner named, for this portfolio and this
  desk (the same check as Percolator's limit book), so the number is Core's and not a caller's.

## What is tested

`svm-tests` runs the compiled desk with Percolator's compiled Core (percolator-lean at `8504f03c`,
`percolator.so` sha256 `e3abc985…7558`) on LiteSVM with mainnet's features. The harness is Percolator's own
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

A trade through the desk costs 8,604 compute units for the whole transaction, Core included.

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

`build.sh` builds lean-svm's compiler the first time, which takes a while. `test.sh` without `PERCOLATOR_LEAN`
clones percolator-lean at the pinned commit and builds Core, which takes longer. The tests need a recent stable
Rust (run here with 1.100.1).

## What it does not do yet

- One market per desk, one row per request. A trade that asks the desk about two markets is refused.
- No oracle of its own. Percolator's PropAMM takes the worse of the mark and a noted real price; this desk has only
  the mark.
- No limit on how often the agent may quote, and no limit on loss over time. The limits bound each fill and the
  position, not the day.
- The agent itself is not here. Anything that can sign `SetQuote` is an agent.

## Credits

Percolator, lean-svm and the test harness (`svm-tests/src/world.rs`, `new_market.rs`, `amm.rs` and the helpers in
`lib.rs`) are Anatoly Yakovenko's, Apache-2.0. The sysvar check in `Program.fromCore` follows
`Percolator/LimitBook/Impl/Handlers.lean`.

Apache-2.0.
