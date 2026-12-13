# Compare cost and quality

Run the same cases with three ways of sharing work. Keep the prompts, starting
commit, time limits, tools, models and grading rules fixed. Compare each
team's results with the single-agent baseline.

| Mode | Who does the work? |
| --- | --- |
| `single-agent` | One session implements and checks the change. |
| `multi-agent` | A team delegates work through your usual system. |
| `comitia` | The same team uses Comitia for handoffs. |

The [evaluator](../scripts/evaluate_agents.py) schedules trials and scores
the results. Your runner launches agents and collects evidence.

## Credential-free smoke test

Run this example from the repository root. It uses two cases and synthetic
prices and scores. No model calls or credentials are needed.

```sh
python3 scripts/evaluate_agents.py run --spec examples/evaluation/fixture-benchmark.json \
  --runner ./scripts/evaluation_fixture_runner.py \
  --output results.json --markdown results.md
```

Open `results.md` for the comparison and `results.json` for individual trials.
The [fixture runner](../scripts/evaluation_fixture_runner.py) tests the
measurement process. Its scores tell you nothing about real agents.

## Benchmark specification

Start from the [sample spec](../examples/evaluation/fixture-benchmark.json).
Remove fixture scores, token usage and prices before a real trial.

| Field | What to set |
| --- | --- |
| `schema`, `modes` | Use `comitia.eval-spec.v1` and all three mode names above. |
| `cases` | Give each case a unique `id`, a positive `weight` and named `quality_checks` with positive `points`. Set `pass_score` or require full marks. |
| `repetitions` | Choose 1–1000. Start with at least five per case and mode. |
| `seed` | An integer. The evaluator derives a seed for each case, repetition and mode. Models may still vary. |
| `bootstrap_samples` | Use 100–100000 samples for confidence intervals. The default is 2000. |
| `runner_timeout_seconds` | A positive time limit per trial. The default is 1800 seconds. |
| `pricing_usd_per_million_tokens` | For each model snapshot, set `input`, `cached_input` and `output` rates. |
| `metadata` | Record the price date and terms, commit, model snapshots and decoding settings. |

Count every model call, including reviews, summaries, retries and failures.
Include paid tools in `non_model_cost_usd`. If you omit common infrastructure,
make the same choice across modes and record it.

## Runner adapter

Use the fixture runner's argument parser as a starting point. The evaluator
calls the executable directly, once per trial, with any repeated
`--runner-arg` values followed by these flags.

| Flag | Input |
| --- | --- |
| `--eval-spec` | Absolute path to the benchmark file |
| `--eval-mode`, `--eval-case` | Mode and case ID |
| `--eval-replicate` | Repetition index starting at zero |
| `--eval-seed` | Trial seed |

Reset the worktree or container for each trial. Run the agents and grade
their work with reproducible tests or a separate, blinded grader. Keep raw
evidence in protected storage and reference it in `metadata`. The evaluator
keeps metadata verbatim. Print one JSON object to stdout.

```json
{
  "status": "completed",
  "quality": [{"name": "required-tests", "earned": 6}],
  "model_calls": [{
    "model": "provider/model-snapshot",
    "input_tokens": 24000,
    "cached_input_tokens": 8000,
    "output_tokens": 3000
  }],
  "non_model_cost_usd": 0,
  "cost_complete": true,
  "metadata": {"artifact": "artifact:test-log"}
}
```

- Report each declared check by its exact name. For `failed`, `timeout` or `harness_error`, give every check zero points.
- Include cached tokens in `input_tokens`. The evaluator subtracts them before applying the ordinary input rate.
- Set `cost_complete` to false if usage is missing. A timeout or unreadable response scores zero with incomplete cost.
- You may publish [execution events](execution-telemetry.md) alongside the result. The evaluator reads the JSON on stdout only.

## Run and summarize

Run trials in sequence. Use fresh output paths to keep earlier evidence.

```sh
python3 scripts/evaluate_agents.py run --spec benchmark.json \
  --runner ./runner-adapter --output results.json --markdown results.md
```

To combine existing trials, supply individual runs, arrays of runs or prior
result files from the exact same spec.

```sh
python3 scripts/evaluate_agents.py summarize --spec benchmark.json \
  --observations trial-results/*.json --output combined.json --markdown combined.md
```

The evaluator checks the spec hash, one result per case, mode and repetition,
trial seeds, known models, token counts, check names and score limits. Keep
the exact spec, runner, grader, observations and report together.

Read quality, pass rate, cost coverage, tokens and duration together.
Failures count toward quality. Incomplete costs reduce coverage and suppress
quality per dollar. The report pairs trials with the baseline to estimate
cost and quality differences and their bootstrap confidence intervals.

## Jev grader runner

The optional [Jev runner](../scripts/evaluation_jev_runner.py) grades existing
artifacts. **It sends the task and artifact to an external provider.** Use
only material you may share. Keep `TYPESAFE_API_KEY` in a private environment.

Add these fields to each case.

| Field | Meaning |
| --- | --- |
| `task` | Task text sent to the grader |
| `artifacts_by_mode` | Text per mode, or `{"path":"relative/file"}` inside the spec directory |
| `quality_checks[].instructions` | Optional statement to judge. Defaults to the named check. |

The runner sends one `noul` question per check to
`POST https://api.typesafe.ai/v1/systemone` with model `jev-latest`.
A probability above 0.5 earns full marks for that check. The runner records
probabilities, model ID, artifact SHA-256 and seed. Use grader kind
`automated` in a [task evaluation](../crates/comitia-service/src/ops/messages/protocol.rs).

The [Jev example](../examples/evaluation/jev-benchmark.json) uses hand-written
artifacts and a 2026-09-17 price snapshot of USD 0.042 per million input
tokens with no output charge. Check [provider rates](https://typesafe.ai/)
and update the price before use.

```sh
python3 scripts/evaluate_agents.py run --spec examples/evaluation/jev-benchmark.json \
  --runner ./scripts/evaluation_jev_runner.py --output jev.json --markdown jev.md
```

Missing keys or artifacts, HTTP errors, 30-second timeouts and invalid
answers fail the run. Cost stays complete if no request went out. A request
with unknown usage leaves the cost incomplete.

The [tests](../scripts/test_evaluation_jev_runner.py) simulate HTTP by default.
Setting `COMITIA_LIVE=1` with a key enables a live example.

```sh
python3 -m unittest scripts.test_evaluate_agents scripts.test_evaluation_jev_runner
```
