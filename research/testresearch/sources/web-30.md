# Web source

- URL: https://reapi.ai/resources/deepseek-v4-1-flash-api-guide
- Title: DeepSeek V4.1 Flash API Context Caching and Rate Limits
- Author(s): -
- Language: English
- Published (UTC): 2026-12-03T00:00:00+00:00
- Captured (UTC): 2026-12-11T07:05:08.260266015+00:00
- Relevance: Medium - multiple title terms match query


```text
DeepSeek V4.1 Flash, released Sept. 10, 2026 under MIT with the DeepSeek-V4.1-Flash-1017 checkpoint on Oct. 17, is a 552B-parameter MoE (≈8B active during prefill, 16B during decode) with a 1M-token context, 384K output ceiling, native HTTP(S) vision, default-on thinking, and 2,500-request direct concurrency. On reAPI as of Dec. 3, 2026, rates are $0.18/M uncached input and cache-write, $0.72/M output, and $0.0036/M cache read—a 98% repeated-prefix discount—with flat 24/7 billing versus DeepSeek direct’s $0.15/$0.60 off-peak and 2x weekday UTC peak, making reAPI cheaper once more than 20% of traffic falls in peak hours. A modeled 20-turn coding loop (3.05M input, 93.4% cache hit, 0.04M output) costs $0.0751/session on reAPI, or $2,251.80/month at 30,000 sessions, versus $0.5778 with broken cache, $0.3287 on V4 Pro, and $1.6590 on Claude Opus 5.5; benchmarks include 74.2% on DeepSWE v1.1, 90.9 on GPQA Diamond, and 31.2 on Terminal-Bench 4.0, with observed throughput of roughly 190–427 tokens/s.
```
