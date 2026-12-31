# Costing each turn: design

Date: 2026-12-31. Status: approved 2026-12-31.

## Why

codemason shows a dollar figure for each turn, but for most current models the figure is $0.00.
The owner wants to know what each turn costs. Ollama Cloud is the provider they use most.

| Problem | Where |
| --- | --- |
| The built-in price table dates from mid-2025. A model that is not in it counts as $0 | `codemason-agent/src/cost/mod.rs` |
| `/cost` uses the prices in the provider's model list, the banner and `/stats` use the built-in table. They can disagree | `App::cost_summary` (`codemason-app-core/src/app/models.rs`), `run_cost_summary_publisher` (`codemason-agent/src/session/processor.rs`) |
| `/cost` misses requests: it counts only replies that contain text, so steps that only call tools are left out. It forgets everything on a restart | `on_model_response` (`codemason-app-core/src/app/event_handler.rs`) |
| Every Ollama Cloud price is set to 0 when the models are discovered | `list_ollama_cloud_models` (`codemason-llm/src/providers/ollama_cloud.rs`) |
| Cached tokens are not recorded, so they are charged at the full input price | `StreamEvent::Usage` (`codemason-types/src/llm.rs`) carries input and output only |
| Gemini's thinking tokens are probably not counted | `merge_usage` (`codemason-llm/src/providers/gemini.rs`) reads `candidatesTokenCount` only |
| Usage is summed from the event bus, which drops events when a listener lags | `spawn_usage_listener` (`processor.rs`) |

## Goals

- Each turn shows its cost, from current prices, including on Ollama Cloud.
- The banner, `/cost` and `/stats` price a request the same way.
- A cost that is not known says so. It is never shown as $0.
- Prices refresh once a day. The user can switch this off; it is on by default.
- **A price source that is missing, slow or broken never delays a turn, the start or the exit of
  codemason, and never shows an error dialog.**

## Not included

- Negotiated discounts, tax, and the fee OpenRouter charges when credits are bought. The `prices`
  setting covers a discount.
- Charges per call for tools that run at the provider, such as web search, unless the provider
  reports the total itself.
- Budgets in dollars. `loop.cost_limit` stays a token limit.
- The cost tier in the model picker.
- Costing research runs and other one-shot requests outside a chat turn.

## Approaches

The owner chose A on 2026-12-31, with the Ollama Cloud additions.

| Choice | Outcome |
| --- | --- |
| **A. models.dev, plus the actual charge where a provider reports one** | **Chosen.** One source covers every hosted provider. It is maintained by a community and can lag |
| B. The providers' own price APIs only | Anthropic, OpenAI, Gemini, Copilot and Ollama Cloud have no price API, so they stay without a price |
| C. Update the built-in table by hand | Smallest change. It goes stale again |

## Design

### 1. What a request used

Three facts are added to what a provider reports for a request: cached input tokens (read), cache
write tokens, and the charge in USD. They travel in a stream event of their own, next to
`StreamEvent::Usage`, so that event and `Event::TokenUsage` stay as they are.

- **Input stays the size of the whole prompt.** Compaction depends on it. Cache reads and writes
  are parts of it, not extra. A provider that reports them apart (Anthropic, Bedrock) has them
  added to the input by its decoder.
- **Output includes thinking tokens.** xAI and Gemini can report them apart, and the total in the
  same reply decides. xAI: `completion_tokens_details.reasoning_tokens` is added if prompt,
  completion and reasoning together equal `total_tokens`. Gemini: `thoughtsTokenCount` is added,
  unless `totalTokenCount` equals prompt and candidates together.
- One request can send several usage events: Anthropic sends the input first and the output later.
  They are merged into one record per request before pricing.
- Records are collected by the turn itself, not through the event bus. A failed attempt that
  reported usage counts, because it can be billed.
- A request that was sent but never reported usage (cancelled, stalled or failed after the
  provider accepted it) counts as a request without a price, because it can be billed too. Ollama
  Cloud reports usage only in its last message, so a cancelled Ollama turn shows "at least" or
  "cost unknown". A request the provider refused with an error status does not count.
- The turn's own compaction, goal-check and security-check requests are included, each at the
  price of the model that was asked. As today, they publish no `TokenUsage`.

| Provider | Cached tokens | Reported charge |
| --- | --- | --- |
| Ollama Cloud | `prompt_eval_cached_count` | None |
| OpenAI Responses | `input_tokens_details.cached_tokens` and `.cache_write_tokens` | None |
| OpenAI-compatible chat | `prompt_tokens_details.cached_tokens` | OpenRouter `usage.cost`; xAI `usage.cost_in_usd_ticks` / 10^10 |
| Anthropic, Bedrock | `cache_read_input_tokens`, `cache_creation_input_tokens` (Bedrock Converse: `cacheReadInputTokens`, `cacheWriteInputTokens`) | None |
| Gemini | `cachedContentTokenCount`; add `thoughtsTokenCount` to the output, unless the total shows it is inside | None |

A missing field means "not reported" and is treated as 0. It is never an error.

### 2. Where a price comes from

One price book, used by every screen, looks up provider and model together. The first match wins:

1. The charge the provider reported for this request.
2. The user's `prices` setting. An entry gets optional `provider`, `cache_read_per_1m` and
   `cache_write_per_1m` fields. An entry without `provider` applies to every provider, as today.
3. The user's `provider.<id>.models.<model>.cost` setting. Only the user's own config counts for
   costing, never a project's, because a project cannot set `prices` either.
4. The price in the provider's own live model list: OpenRouter and Hugging Face only. Their
   parsers must tell "no price" from "free". It is used when the list was fetched in this run of
   codemason; otherwise the catalog answers.
5. The models.dev catalog from the last good refresh, with the Ollama corrections (section 4).
6. The snapshot of the same catalog that ships in the binary, with the same corrections.

Otherwise the cost is unknown.

- The built-in table and the prices written into the provider files are no longer used for costing.
- A catalog price can have tiers by prompt size. Each request picks its tier from its own input.
- If a price has no cache rate, cached tokens are charged at the input rate.
- A model must match by its exact id. There is no guessing from similar names. The one exception
  is the dated DeepSeek models of section 4.
- A catalog price of 0 for both input and output means free: in the catalog of 2026-12-31 nearly
  all such entries are models marked free. An entry without a price means unknown.
- Copilot is priced per token, which is how GitHub bills it now. An old annual plan that still
  counts premium requests gets a figure that does not match its bill; the documentation says so.
- Requests through the Model Router are priced as the provider and model that answered.
- `ollama` (local) and `openai_account` (a ChatGPT login) are "not billed per token". They show
  tokens only.

| codemason provider | models.dev provider |
| --- | --- |
| `anthropic`, `openai`, `xai`, `openrouter`, `huggingface` | the same name |
| `openai_responses` | `openai` |
| `gemini` | `google` |
| `bedrock` | `amazon-bedrock` |
| `azure_foundry`, `azure_resource` | `azure` |
| `copilot` | `github-copilot` |
| `ollama_cloud` | `ollama-cloud` |
| `generic_openai` | none: only the `prices` setting applies |

### 3. The daily refresh

**Source:** `https://models.dev/api.json`. It needs no key, and nothing about the user, the
project or the models in use is sent. The file is about 7.5 MB. The request sends the last `ETag`,
so an unchanged file is not downloaded again.

**Switch:** `price_refresh` in the user's config, default `true`. `/cost refresh on|off` changes
and saves it, in the same way as `/alog on|off`. It takes effect at once. When it is off,
codemason never contacts models.dev; the last catalog, or the snapshot, stays in use. A project's
config cannot change the switch, just as it cannot set `prices` today.

**When:** the app and the server check at the start and then hourly whether 24 hours have passed
since the last success. Short commands such as `cdmn stats` only read what is on disk.

**It must not hang or fail loudly:**

| Rule | Value |
| --- | --- |
| Runs in its own background task. No turn, start, exit or command waits for it | |
| Own HTTP client. The shared one allows 30 s to connect and 120 s in total | 5 s to connect, 60 s in total |
| Largest body accepted, counted while it is read | 32 MB |
| Parsing runs off the UI and async threads | |
| No retry loop. After a failure the next attempt is | 1 hour later, then 24 hours after 3 failures in a row |
| Two codemason processes refresh at the same time | Harmless: the file is replaced atomically |

**What counts as a failure:** no network, a timeout, any status other than 200 or 304, a body
that is too large, invalid JSON, or a catalog without a usable price for any provider codemason
knows. In every case:

- the last good catalog stays in use. It is never replaced by an empty or broken one and never
  expires;
- one line goes to the log. There is no dialog, no status message and no failed turn;
- `/cost` states the date of the prices, and adds "last refresh failed" when that is so.

A single bad entry (a negative, non-finite or missing number) is skipped and the rest is kept.
Unknown fields are ignored. If the cache file on disk is unreadable, the snapshot is used. If
models.dev closes for good, codemason goes on working with its last prices.

**On disk:** only prices of the providers above, the fetch time and the `ETag`, in
`price-catalog.json` in the user's codemason config directory. The snapshot has the same format
and is about 100 KB. A script in `scripts/` regenerates it. models.dev is MIT licensed; its notice
goes into `THIRD-PARTY-NOTICES.txt`.

### 4. Ollama Cloud

**Corrections.** models.dev differs from <https://ollama.com/pricing> (read on 2026-12-31). A small
file in the binary corrects it, in USD per million tokens:

| Model | Input | Cached | Output | Why |
| --- | --- | --- | --- | --- |
| `deepseek-v4.1-flash`, peak | 0.30 | 0.006 | 1.20 | models.dev has only the off-peak price |
| `deepseek-v4-pro`, peak | 1.32 | 0.044 | 3.96 | the same |
| `beam` | 0.125 | 0.015 | 0.40 | no price in models.dev |
| `mistral-large-4` | 0.70 | 0.07 | 2.10 | models.dev has 0.68 input and 2.09 output |

- Peak is 12:00 to 18:00 UTC, Monday to Friday. The start time of the request decides.
- The dated DeepSeek variants, such as `deepseek-v4.1-flash:1214`, follow their family, at peak and
  off-peak. This holds for the two DeepSeek families only: tags of other models, such as
  `gpt-oss:120b`, are sizes with prices of their own.
- A correction applies only while models.dev still shows the value it was written against. When
  models.dev changes, its price wins, so an old correction cannot hide a new price.
- The `clef` models have an input price only and are not chat models. They are left out.

**Account figures in `/cost`.** When the session used Ollama Cloud, `/cost` also shows:

- the credit left, included and purchased, from `GET /api/balance`. On an older plan it shows the
  percentage left for the session and the week instead;
- Ollama's own total for the last 24 hours, from `GET /api/usage?range=24h`. It is labelled as
  the whole account, because it includes other programs, and recent use can be missing.

`/cost` prints codemason's own figures at once and adds these lines when they arrive. Both calls
run in the background with 5 seconds in total. Results are reused for one minute (the limit is 10
requests a minute). On any failure, including 401, 404 and 429, one line says "Ollama account
figures not available". The calls go only to `https://ollama.com`, with the user's Ollama key; with
another base URL they are skipped. They happen only on `/cost`, so `price_refresh` does not govern
them.

### 5. What the user sees

| State | Meaning | Shown as |
| --- | --- | --- |
| actual | Every request had a charge reported by the provider | `$0.0123` |
| estimated | Every request was priced, at least one from a price list | `~$0.0123` |
| partial | Some requests have no price | `at least $0.0123` |
| unknown | No request has a price | `cost unknown` |
| free | The price list says the model is free | `free` |
| not billed | Local model or subscription login | tokens only |

Example of the banner and of `/cost`:

```text
* run complete * 84210+2104 tokens * ~$0.0462 * 38.2s

From: /cost
Samples: 12
Session duration: 00:41:07
Total tokens: 912400 input (688100 cached) / 20311 output
Estimated cost: ~$0.41
By provider:
  - ollama_cloud: ~$0.41 (912400 in / 20311 out, 12 samples)
Prices: models.dev, 2026-12-31. Daily refresh: on
Ollama account: $41.20 of $60.00 included credit left, $0.00 purchased
Ollama total, last 24 hours, all programs: $1.87
```

The labels `Samples:`, `Session duration:`, `Total tokens:`, `Estimated cost:` and `By provider:`
stay as they are today, because existing tests pin them. The cached count of a turn goes to the log
line, which has room for it.

The banner moves from the bottom to the top centre of the window, below the ribbon (asked for by the
owner). It covers neither the ribbon nor the model progress card. Other notices stay at the bottom.

`/cost` covers the whole stored session, also after a restart, plus the turn that is running. A
manual `/compact` counts in the session but is not a turn.

**Sub-agents** (shown separately, chosen by the owner): they run in sessions of their own and can
finish after the turn that started them. The banner shows the turn's own cost and, when sub-agents
have finished by then, theirs beside it: `~$0.0462 + sub-agents ~$0.1130`. `/cost` has a separate
sub-agents line and a total that includes them. Their cost is stored once, with their own session,
so `/stats` does not count it twice.

On an Ollama plan with included credit, the cost is credit used, not an extra charge.

### 6. What is stored

`run_cost_summaries` keeps one row per turn and gets the cached and cache write tokens, the number
of requests and the state. A new table holds the parts of a turn: one row per provider, model and
purpose (chat, compaction, goal check, security check), with its requests, tokens, cost and state.
`/cost` and `/stats` read their breakdown from the parts, so a turn that used several models is
charged to each of them. A turn from before the change has no parts and counts under its one model.
A manual compaction is stored as a part without a turn. Deleting a session deletes both.

The price is fixed when the turn ends, so a later price change does not alter an old turn. Of the rows that
exist today, those with a cost become "estimated" and those with $0 become "unknown". They are not
priced again. `/stats` adds up what is known and marks a total that contains unknown turns.

`Event::RunCostSummary`, the SSE stream, `/stats --json` and the session export get the same fields
as additions. Existing fields keep their names. `total_cost_usd` holds the known part.

## Checks before building on them

These use the owner's key and a tiny amount of credit, so ask the owner before running them.

1. **Ollama Cloud: done on 2026-12-31, with the owner's approval.** The same prompt of 2733 tokens
   was sent twice to `deepseek-v4.1-flash`. Both replies had `prompt_eval_count` 2733;
   `prompt_eval_cached_count` was 0 in the first and 2688 in the second. So the field exists and is
   part of `prompt_eval_count`: the decoder adds nothing to the input. If a reply does not have the
   field, the turn is charged at the full input rate and `/cost` says that caching is not included.
2. **Gemini: settled without a live request.** Does `candidatesTokenCount` leave out thinking tokens?
   The total in each reply decides: `thoughtsTokenCount` is added to the output, unless
   `totalTokenCount` equals `promptTokenCount` and `candidatesTokenCount` together.

## Tests

- Each decoder: a recorded reply with cached tokens, and one without.
- Price book: the order of the sources, tiers, peak edges (11:59, 12:00, 17:59, 18:00 UTC, Friday to
  Saturday), a correction that no longer applies, an unknown model.
- Refresh, against a local test server: 404, 500, a redirect loop, a server that accepts and never
  answers, a body that stalls, a body that is too large, broken JSON, an empty catalog, 304. After
  each, the old catalog is in use, and a turn that runs meanwhile finishes without waiting.
- Switch off: no request is made. A project config cannot switch it on or off.
- `/cost` returns at once while the Ollama endpoints hang, and adds the one-line notice.
- `/cost` counts a step that only calls tools, and gives the same total after a restart.
- A turn with two models, a cancelled request, and a sub-agent that ends after its parent.
- Migration of an existing database.

Tests never contact models.dev or Ollama.

`builtin_prices` goes away, so the tests that use it as their price source move to a fixed price
table inside the test. What they assert about the arithmetic stays the same.

## Documents to update when it is built

`SPEC.md` 21.2, `QUICKSTART.md`, `CHANGELOG.md` and `docs/howtos/config.md` (`prices`,
`price_refresh`).

## Left to the builder

The names of types and modules, the format of the catalog file, and how the work is split into
commits.
