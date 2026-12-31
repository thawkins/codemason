# /cost

> Show session token usage and cost: /cost [refresh [on|off]]

## Overview

`/cost` shows what the current session has used and cost: the requests, tokens and
cost, the share of each provider, the sub-agents, and the date of the prices. It
counts every request, also steps that only call tools, compactions, goal checks
and security checks, and a request that was cancelled or failed after it was sent.
It covers the whole stored session, also after a restart, and the requests of the
running turn that have ended.

The cost of a turn is fixed when the turn ends. A later price change does not alter
it.

## Syntax

```
/cost
/cost refresh [on|off]
```

## Options / Subcommands

| Form | Description |
| --- | --- |
| `/cost` | Show token usage and cost of the session |
| `/cost refresh` | Show which prices are in use, and whether the daily refresh is on |
| `/cost refresh on` | Download the list prices from models.dev once a day, at once if they are older than that; saved as `price_refresh` in your user config |
| `/cost refresh off` | Do not contact models.dev; the last prices stay in use |

## Examples

```
/cost
```

Typical report:

```
From: /cost
Samples: 12
Session duration: 41m 7s
Total tokens: 912400 input (688100 cached) / 20311 output
Estimated cost: ~$0.41
By provider:
  - ollama_cloud: ~$0.41 (912400 in / 20311 out, 12 samples)
Sub-agents: ~$0.11 (1000 in / 100 out, 2 samples)
Total with sub-agents: ~$0.52
Prices: models.dev, 2026-12-31. Daily refresh: on
```

With Ollama Cloud, a moment later:

```
From: /cost
Ollama account: $41.20 of $60.00 included credit left, $0.00 purchased
Ollama total, last 24 hours, all programs: $1.87
```

## Output

How a cost is written:

| Text | Meaning |
| --- | --- |
| `$0.41` | The provider reported the charge of every request |
| `~$0.41` | Estimated: at least one request is priced from a price list |
| `at least $0.41` | Some requests have no known price |
| `cost unknown` | No price is known. It is never shown as $0 |
| `free` | The price list says that the model is free |
| `~<$0.01` | Less than a cent |
| no cost | Not billed per token: `ollama` (local) or `openai_account` (a ChatGPT login) |

- `Samples:` counts requests. `(N cached)` is the part of the input that was read
  from the provider's cache.
- `Sub-agents:` and `Total with sub-agents:` are there when the session has
  sub-agents that used something. The lines above them are the session alone.
- `Prices:` says `built in` for the prices that ship with codemason, and `last
  refresh failed` when that is so.
- Turns from before the providers were stored are under `provider not recorded`.
- Nothing used yet: `No completed LLM responses yet for this session.`

### Ollama account

When the session itself used `ollama_cloud`, `/cost` also asks Ollama for the credit
left and for the total of the last 24 hours. The report does not wait: the lines
follow as a message of their own, and are part of the report when you run `/cost`
again within a minute.

- An older plan shows the percentage left of the session and of the week.
- The total is that of the whole account, so it includes other programs.
- On a plan with included credit the cost is credit used, not an extra charge.
- If Ollama does not answer within 5 seconds, or with an error, one line says
  `Ollama account figures not available`.
- Nothing is asked without a key, or when the config sets another base URL.

## Related

- [`/stats`](stats.md)  -  usage and cost across sessions
- [`prices`](../config.md#721-prices)  -  your own prices, and what a cost does not include
- [`price_refresh`](../config.md#745-price_refresh)  -  the switch of the daily refresh
