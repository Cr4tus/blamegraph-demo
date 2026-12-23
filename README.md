# blamegraph-demo

This repository is a demo and playground for [blamegraph](https://github.com/Cr4tus/blamegraph), a performance-regression gate for CI. It contains a small Rust program, `logstat`, a workflow that runs blamegraph on every pull request, and two prepared branches: one that slows the program down and one that does not. Open a pull request from each branch and watch what the gate says.

`logstat` summarises a web access log. For each endpoint it reports the request count, the number of server errors and the 50th, 95th and 99th percentile of the latency. `logstat --bench` generates a deterministic synthetic log from a seeded generator and analyses it in 24 rounds, so it needs no input files and takes about one to two seconds. The program uses only the standard library.

## See the gate work

Nothing here has been merged. Two pull requests are left open on purpose so that you can see what the gate reports: [#1](https://github.com/Cr4tus/blamegraph-demo/pull/1) from `demo/regression` and [#2](https://github.com/Cr4tus/blamegraph-demo/pull/2) from `demo/clean`. To try it on your own copy, fork this repository and open pull requests from these branches:

| Branch | What it changes | Expected result | Open a pull request |
|---|---|---|---|
| `demo/regression` | Reads each log line's fields through a new `field()` helper that rescans the line for every field | The gate fails (exit code 1) and lists `logstat::field` among the culprits | [compare](https://github.com/Cr4tus/blamegraph-demo/compare/main...demo/regression) |
| `demo/clean` | Moves the per-request counting into `Stats::record`; behaviour is unchanged | The gate passes (exit code 0) | [compare](https://github.com/Cr4tus/blamegraph-demo/compare/main...demo/clean) |

The `Performance gate` check builds the pull request's base and head, runs each ten times, samples them with `perf`, and compares the results with a Mann-Whitney test and a false discovery rate of 5 percent. It then posts one comment on the pull request, which it updates on later pushes. The comment has a verdict line, a table of likely culprits (function, base and head time, change, share of the shift, and the changed file when it can tell), and a collapsed table of every confirmed change. The check also uploads a differential flamegraph (`diff.svg`), `verdict.json` and a SARIF file as an artifact.

The exit code of the gate is the result of the check:

| Code | Meaning |
|---|---|
| 0 | No regression. |
| 1 | A confirmed regression. |
| 2 | Wrong usage or configuration. |
| 3 | The environment is unusable: `perf` is missing, not permitted, or recorded no samples; or the build failed. |
| 4 | Inconclusive: too few runs or too much noise. The tool declines to guess. |

## How it is wired

`.github/workflows/perf.yml` runs on `pull_request` with `contents: read` and, for the one job, `pull-requests: write`. It does not use `pull_request_target`. The steps are:

1. Check out with `fetch-depth: 0`, because both the base and the head commit must be present.
2. Install `perf` and set `kernel.perf_event_paranoid=-1`, as the blamegraph CI setup guide says.
3. Build blamegraph from a pinned commit of its repository and cache the binary. There is no release yet, so there is nothing to download.
4. Run the blamegraph action, pinned to the same commit, with `binary-path` pointing at that binary.

The action reads everything else from `blamegraph.toml`: the build command (`cargo build --release`), the binary, the arguments (`--bench`), the number of runs and the thresholds. Each choice has a comment next to it. In short, it uses 10 runs and one warm-up run, 999 Hz sampling of the CPU clock because hosted runners have no hardware counters, only the CPU metric, and the default thresholds (a function must get at least 10 percent and 10 ms slower to count).

The program is built with `debug = 1` in `Cargo.toml` and with frame pointers through `.cargo/config.toml`. Without them `perf` cannot attribute time to functions.

`.github/workflows/ci.yml` runs `cargo fmt --check`, `cargo clippy -- -D warnings` and `cargo test`. All third-party actions are pinned to commit SHAs.

Pull requests from forks get a read-only token, so the action cannot comment on them. The gate still runs and fails the check. The blamegraph docs describe a two-workflow setup for comments on fork pull requests.

## Try it locally

You need Linux, `perf`, git and a Rust toolchain. The gate builds both revisions in temporary git worktrees, so your working tree is not touched.

```sh
git clone https://github.com/Cr4tus/blamegraph && git -C blamegraph checkout 20aae4d930212cd6953c1eddee06b02116a67d4a
cargo build --release --locked --manifest-path blamegraph/Cargo.toml -p blamegraph
sudo sysctl kernel.perf_event_paranoid=1        # or -1; 2 only allows user-space samples

git clone https://github.com/Cr4tus/blamegraph-demo && cd blamegraph-demo
git branch demo/regression origin/demo/regression
../blamegraph/target/release/blamegraph gate --base-ref main --head-ref demo/regression
```

On macOS or Windows, use Podman. This is how the results below were produced, on a Linux aarch64 virtual machine where `perf_event_paranoid` is 2. The default seccomp profile blocks `perf_event_open`, and `--privileged` was the only option that allowed sampling there; `--cap-add=PERFMON` and `--cap-add=SYS_ADMIN` with `seccomp=unconfined` did not. At paranoid level 2 only user-space samples are recorded, and blamegraph says so.

```sh
podman build -t blamegraph-demo-env -f Containerfile .

# build blamegraph from a local checkout into a volume (once)
podman run --rm --privileged -v /path/to/blamegraph:/src:ro -v blamegraph-demo-target:/target \
  -e CARGO_TARGET_DIR=/target blamegraph-demo-env \
  sh -c 'cd /src && cargo build --release --locked -p blamegraph'

# run the gate on a clone of this repository
podman run --rm --privileged -v "$PWD":/demo:ro -v blamegraph-demo-target:/target blamegraph-demo-env \
  sh -c 'git clone -q /demo /work/r && cd /work/r && git checkout -q origin/demo/regression \
         && /target/release/blamegraph gate --base-ref origin/main --head-ref HEAD'

podman volume rm blamegraph-demo-target
```

Replace `demo/regression` with `demo/clean` for the passing case, or compare `main` with itself (`--head-ref origin/main`) for an A/A run, which should pass.

### Results of those runs

Each comparison used 10 runs per side and one warm-up run, with the settings in `blamegraph.toml`, on the Podman virtual machine described above.

| Comparison | Exit code | Verdict |
|---|---:|---|
| `main` against `demo/regression` | 1 | Regression, 17 metrics worse. The culprits include `logstat::field` (0.0 ms to 77.6 ms of self time) and the standard library functions it calls: `core::slice::memchr::memchr_aligned` (168.7 ms to 553.6 ms), the `Split<char>` iterator and `memcmp`. |
| `main` against `demo/clean` | 0 | Pass, no metric got significantly worse. |
| `main` against `main` (two runs) | 0, 0 | Pass both times. |

On a Mac, the benchmark took about 1.3 seconds of user time on `main` and about 2.2 seconds on `demo/regression` (three runs each, measured with `time`), roughly 67 percent more. That is a larger slowdown than the 10 percent threshold needs, so these runs show that the gate catches an obvious regression on this setup. They do not show how small a regression it can find on `logstat`. Four comparisons are also too few to estimate a false alarm rate.


## Once blamegraph v0.1.0 exists

Replace the cache, build and `binary-path` parts of `perf.yml` with the released action, which downloads the binary and checks its SHA-256:

```yaml
      - uses: Cr4tus/blamegraph@v0.1.0
        with:
          config: blamegraph.toml
```

Delete the `BLAMEGRAPH_COMMIT` variable and the two steps that build and cache blamegraph. As of now no release or tag exists, which is why the workflow builds from a pinned commit.

## What to expect from shared runners

GitHub-hosted runners are shared virtual machines without hardware counters. blamegraph's own calibration found no false alarms in 310 comparisons of identical binaries on hosted runners, but it used a synthetic CPU-bound program, and `logstat` is a different program. The workflow in this repository has run for the two open pull requests, once each so far. Pull request #1 failed the check with 13 metrics significantly worse and `logstat::field` among the culprits; pull request #2 passed. Two runs are not a false-positive rate, only a first look at this program on hosted hardware.

- A failing check (exit code 1) means the statistics found a slowdown larger than the thresholds in at least one function. Read the culprit table and the flamegraph, then decide whether the change is worth its cost.
- An inconclusive check (exit code 4) means the runs varied too much to decide, or there were too few. Re-run the job, or use more runs. Do not raise `max_cv` without first comparing a revision with itself on the same runner.
- Small regressions go unnoticed with the default thresholds. A function that gets 5 percent slower is not reported.
- The runner type can change between runs, because one label covers several CPU models. The gate compares base and head on the same machine within one job, which avoids this.

## Documentation

- [blamegraph README](https://github.com/Cr4tus/blamegraph#readme)
- [CI setup](https://github.com/Cr4tus/blamegraph/blob/main/docs/ci-setup.md)
- [Configuration](https://github.com/Cr4tus/blamegraph/blob/main/docs/configuration.md)
- [Calibration on hosted runners](https://github.com/Cr4tus/blamegraph/blob/main/docs/calibration.md)
- [Troubleshooting](https://github.com/Cr4tus/blamegraph/blob/main/docs/troubleshooting.md)

## License

MIT, see [LICENSE](LICENSE).
