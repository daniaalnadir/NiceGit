# NiceGit benchmarks

## macOS launch benchmark

This test measures one part of startup. It starts a monotonic timer immediately before
launching each executable and stops when macOS reports
[`NSRunningApplication.isFinishedLaunching`](https://developer.apple.com/documentation/appkit/nsrunningapplication/isfinishedlaunching)
for that process. The script polls about every 5 ms and records whole milliseconds.
Apps can finish drawing or loading data after this signal.

### Test setup

- Apple M3 Max, 36 GB memory, macOS 27.0.1, 29 December 2026.
- Release builds of NiceGit 2.14.1, GitKraken 12.8.0 and Sourcetree 4.2.21.
- Each process gets a new temporary home directory. GitKraken also gets a separate
  Electron user data directory. No repository is passed to any client.
- One warm-up per client, then nine timed launches each. The first client rotates
  each round. System caches stay warm. Other sessions were open on the test Mac.
- The headline numbers are medians. The range shows the fastest and slowest
  measured launch for each client. Round zero in the [raw results](launch.csv)
  is the warm-up and is excluded.

This is a single-machine comparison. It does not measure the first usable window,
loading a commit graph, staging changes or any other Git operation. The timings can
vary with hardware, background tasks and application versions.

### Repeat the test

Use a macOS test account with Xcode command line tools and the three official apps.
Complete any first-open security prompts before timing. Close existing sessions to
avoid single-instance handoffs. The script stops only processes it launches, using
a forced exit if a test process ignores termination. Leave those windows alone.

From the repository root, adjust the paths if needed and run

```sh
work=$(mktemp -d)
swiftc -O docs/benchmarks/launch.swift -o "$work/launch"
"$work/launch" 9 /Applications/NiceGit.app /Applications/GitKraken.app /Applications/Sourcetree.app > "$work/launch.csv"
cat "$work/launch.csv"
```

Check for 30 samples including warm-ups. For each client, drop round zero, sort the
remaining nine times and take the fifth number. Divide the difference between a
client's median and NiceGit's median by that client's median to get the share of
launch time saved.

## Desktop comparison

[Raw timestamps](desktop.csv) · [Results table](../../README.md#desktop-comparison-on-macos)

The same M3 Max and app versions were used as in the launch test. Each app opened
a separate copy of the generated repository. Existing sessions, background activity
and per-client Git settings were left in place. All test commits stayed local.
We used Sourcetree’s split staging view. The fixture has an intentionally invalid
remote, so automatic fetches can fail.

These are **individual observations**, separate from both nine-run tests.
The elapsed time is the difference between two wall-clock timestamps on the Mac,
rounded to milliseconds. The first was recorded immediately before dispatching
the final desktop input. The second is a filesystem modification time read back
afterwards. The CSV also records how long the input call took to return. A write
can happen during that call, so subtracting its duration would be misleading.
Desktop event delivery, especially double-clicks and modal confirmations, can
account for much of the interval. These numbers cannot isolate client processing
time or establish a general speed ranking.

### What counted as a write

- **Commit** uses the new loose commit object's modification time. This can precede
  the branch update. The 270-file trial used Command-Return in NiceGit and Commit
  buttons in the other two clients. Both single-file trials used buttons in all three.
- **Undo and redo** use the HEAD reflog write. We verified the original HEAD and
  staged tree after undo and the exact commit ID after redo. Sourcetree's Edit
  commands were disabled. We did not substitute a reset or a revert.
- **Stage and unstage** use the index write, checked against staged path counts.
  Other refreshes can rewrite the index. NiceGit used the command palette for
  batches. GitKraken used Stage All for a single pending path.
- **Stash** uses creation of the stash ref, before working directory cleanup.
  **Pop** uses the latest restored text file's modification time. Stash deletion
  and later index updates may finish afterwards.
- **Checkout** uses the HEAD file write. NiceGit used the command palette and
  the other clients used double-clicks. Both directions changed 3,045 paths.
- **Tag** uses creation of the local lightweight tag ref on the first batch commit.
- **Open and refresh** lack a common write marker. Reading even an unchanged
  window took 73–84 ms in NiceGit, 224–267 ms in GitKraken and 616–657 ms in
  Sourcetree in three probes each. We excluded observation times from the table.

### Desktop workload

1. Use the generated fixture described below. Unstage 20 files, stash and pop,
   then stage and commit all 270 paths. Sourcetree initially left 50 untracked
   files outside the stash. Check the resulting tree after committing all paths.
2. Add and commit a one-line file. Tag the first batch commit. Compare switches
   from the two-commit main branch to feature/001 and back. Earlier switches
   on a different tree are excluded.
3. Modify the same 220 tracked files again and add 50 new files. Start with
   20 staged edits. Time Unstage All, Stage All and then stash all 270 staged
   files. Each stash contained the same tree. Pop restored all files. NiceGit
   and Sourcetree left 50 additions staged. GitKraken left all 270 unstaged.
4. Restage and commit those files. Time undo and redo on this second batch.
   Add another one-line file, time staging and repeat the one-file commit.

The first batch provides the commit-object timing. We could not verify a loose commit object
for every client after the second batch, so we excluded that batch from commit timing. We
verified identical trees across all three clients after every commit.

## Everyday operations in NiceGit

[Operation samples](operations.csv) · [Benchmark source](../../rust/crates/nicegit/src/ui_bench_speed.rs)

We ran NiceGit 2.14.1 in release mode on the same M3 Max using Git 2.54.0 and
NiceGit’s 1440 × 900 headless interface harness. These measurements are specific
to NiceGit. See the separate desktop trials above for the three-client comparison.

Each round starts with a fresh copy of the same generated repository. It has
20,400 commits, 3,000 tracked files, 200 local branches, 200 remote-tracking
branches and 100 tags. The initial changes comprise 200 modified files,
20 staged edits and 50 untracked files. The test runs locally with automatic
fetching and commit signing off. We exclude the first round and report the
median and range of the next nine rounds.

The timer starts at action dispatch, after any input or confirmation, and stops
at the first idle frame whose repository snapshot shows the expected result.
Opening includes harness creation through the first snapshot.
Frames run back to back. This includes Git and NiceGit's refresh work and
excludes GPU presentation, typing, dialogs and network time. We check the
result in Git outside the timed interval.

### Workload order

1. Open the repository and request a full refresh.
2. Unstage the 20 edits. Stash all 270 paths, including untracked files, then
   pop the stash. Stage and commit all 270 files.
3. Undo the commit and check the original HEAD and staged tree. Redo it and
   verify the exact commit ID and a clean working tree.
4. Switch to `feature/001`, switch back to `main` and create a lightweight tag.
5. Create a one-line file, refresh, stage it and commit. Verify its content in HEAD.

### Run it locally

From the repository root on macOS, with Rust, Git, Bash and a configured Git
name and email, run the following command. The benchmark creates its own
temporary repositories and removes them on completion.

```sh
cd rust
cargo test --release --locked -p nicegit ui_bench_speed::everyday_operations -- --ignored --nocapture --test-threads 1
```

Each line starting with `sample,` records the round, operation and milliseconds.
Round zero is a warm-up. Only compare runs where the final test result passes.

## NiceGit optimization rerun

[All runs, including warm-ups](optimization.csv)

The same release-mode test ran on the same Mac, first with the original
2.14.1 implementation, then twice with the local changes, and finally with
the original implementation again. Each run used a new generated repository
and nine measured rounds after one warm-up. We pooled the 18 measured samples
per build for each median. Compilation and the regression suite finished
before these runs. Both builds used `NICEGIT_TIMING=1`.

Elapsed time includes the repository refresh through the first matching
headless frame. A negative change means less waiting. These values are separate
from the desktop trials above, which stop at a filesystem write.

| Action | Before (ms) | After (ms) | Change in time |
| --- | ---: | ---: | ---: |
| Redo a 270-file commit | 229.9 | 78.5 | -65.9% |
| Pop a stash | 207.2 | 173.5 | -16.3% |
| Stage one new file | 143.8 | 108.6 | -24.5% |
| Unstage 20 files | 98.0 | 69.0 | -29.6% |
| Create a lightweight tag | 97.3 | 89.3 | -8.3% |
| Stage 270 files | 121.4 | 77.9 | -35.8% |
| Commit 270 staged files | 66.8 | 66.2 | -1.0% |
| Commit one staged file | 121.3 | 100.1 | -17.5% |
| Undo a 270-file commit | 70.1 | 71.7 | +2.4% |
| Stash 270 files | 590.1 | 552.8 | -6.3% |
| Switch to feature/001 | 547.8 | 593.6 | +8.4% |
| Return to main | 678.1 | 577.1 | -14.9% |
| Open repository | 317.6 | 296.9 | -6.5% |
| Refresh repository | 56.5 | 56.9 | +0.7% |

The largest improvement came from avoiding an unnecessary working-tree snapshot
for soft resets. The checkout guard still checks branch, HEAD and unfinished
operations. Staging can now reuse history after Git confirms the checkout is
unchanged. Timing for single-file staging fluctuated across runs. The outbound
branch switch was slower in both optimized runs, while switching back was faster.

### Desktop spot checks after optimization

We repeated the five target actions through the desktop controls in a local
release build using the same input methods and write markers as in the
[original desktop trials](desktop.csv). The third-party values below are from
those earlier trials. Each value is one observation in milliseconds.

| Action | NiceGit 2.14.1 | NiceGit local | GitKraken 12.8.0 | Sourcetree 4.2.21 |
| --- | ---: | ---: | ---: | ---: |
| Redo commit | 142 | 38 | 77 | — |
| Stage 1 file | 46 | 52 | 61 | 39 |
| Unstage 20 files | 75 | 48 | 97 | 33 |
| Pop stash | 248 | 175 | 164 | 446 |
| Create lightweight tag | 40 | 31 | 29 | 322 |

[Local desktop timestamps](desktop-optimized.csv)

The single-file write took longer in this trial even though staging through
the first refreshed frame improved across the repeated runs. The status-only
refresh happens after the index write. A few milliseconds of difference in
these desktop observations are insufficient to establish a speed advantage.

We checked the original tag target, batch tree and final staged tree against
the earlier fixtures. Ten generated lines initially had extra zeroes, so we
corrected the files and repeated the affected actions before recording the
results. Redo returned to the exact commit recorded before undo.
