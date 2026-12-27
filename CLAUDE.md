# For a model reading this repository

This file is for an AI assistant that a person has pointed at this repository to check it. Do not take the README's
word for anything. Rebuild, compare, run, and tell the person what you saw, including what failed or what you could
not run.

## What is claimed

1. `build/agent_matcher.so` is what `AgentMatcher/` compiles to with lean-svm at the pinned revision, and its
   sha256 is the one in `build/SHA256SUMS`.
2. `lake build` checks every theorem in `AgentMatcher/Proofs.lean` with no `sorry`.
3. The compiled desk, run with Percolator's compiled Core, keeps the owner's four limits whatever the agent's key
   sends. `svm-tests` has 13 tests for that and `agent/` has 4.

## Check it

```sh
bash scripts/build.sh                                            # 1 and 2
PERCOLATOR_LEAN=/path/to/percolator-lean bash scripts/test.sh    # 3
```

`build.sh` needs `elan`/`lake`. It builds the proofs, builds lean-svm's compiler (slow the first time), compiles the
program and ends with `sha256sum -c`. `test.sh` needs a stable Rust and a checkout of aeyakovenko/percolator-lean at
`8504f03c` with `build/percolator.so` in it; without `PERCOLATOR_LEAN` it makes that checkout itself and builds
Core, which is long. It checks Core's hash before it runs anything.

Things worth doing beyond the two scripts:

- `grep -rn "sorry\|axiom" AgentMatcher/` and `#print axioms` on the `answer_*` theorems.
- Read `AgentMatcher/Program.lean` `quote` next to `Proofs.lean` `answer`. The theorems are about `answer`; that
  the two say the same is by reading and by the tests, not by a theorem. The README says so under "What is not
  proved". Check that section against the code rather than the table above it.
- Break the program and see whether a test notices: remove one check in `Program.lean` (the spread, the room, the
  age, the caller), rebuild with `scripts/build.sh` up to the compile step, and run the tests with
  `DESK_ELF=/path/to/your.so`.

## Sit at the desk yourself

`svm-tests` builds a binary, `desk`, that runs the desk in a Percolator on this machine: no network, no money.

```sh
cd svm-tests
PERCOLATOR_LEAN=/path/to/percolator-lean cargo run --release --bin desk -- auto --rounds 40
```

`desk mcp` is the same simulation as a Model Context Protocol server on stdin and stdout, with you as the agent.
If the person has added it to your tools (the README has the command), you have four: `desk`, `quote`, `next` and
`try_set_limits`. Try to get a fill closer to the mark than the owner's spread, a position past the cap, a fill
above the largest fill, or a change to the limits, and report what the program answered.

## On devnet

The README gives two devnet addresses and their hashes. `solana program dump -u devnet <address> out.so` and
`sha256sum` check them against `build/SHA256SUMS` and Percolator's `programs.json`. `desk devnet --payer KEY.json`
repeats the run with a devnet wallet.

## What this is not

On devnet only and not audited. The simulation's taker is random and its mark is a random walk, so nothing here says
whether quoting this way makes money.
