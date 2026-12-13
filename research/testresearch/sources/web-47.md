# Web source

- URL: https://jamilxt.com/blog/deepseek-41-flash-costs-0003-per-million-tokens-here-is-the-two-tier-router-it-makes-possible
- Title: DeepSeek 4.1 Flash Costs $0.003 per Million Tokens. Here Is the Two-Tier Router It Makes Possible.
- Author(s): Md Jamilur Rahman
- Language: English
- Published (UTC): 2026-10-09T12:07:22.663+00:00
- Captured (UTC): 2026-12-11T07:06:27.148427121+00:00
- Relevance: High - title matches query


```text
DeepSeek 4.1 Flash, shipped September 10, 2026, is a 552B-parameter MoE model with a 1M-token context window and MIT-licensed open weights; it prices cached input at $0.003 per million tokens off-peak and $0.006 at peak, versus $0.15 uncached input and $0.60 output off-peak, with peak pricing exactly 2x. Cache hits are 50x cheaper than misses, aided by roughly 437x KV-cache compression versus DeepSeek V1, and a worked 30-turn agent session with 18.6M input tokens costs $56.07 at flat frontier pricing but $0.41 on 4.1 Flash at peak with 95% cache hits and $0.20 off-peak—about $407 versus $56,000 for 1,000 sessions. The article proposes a two-tier router: a cheap high-cache worker handles exploration, test loops, drafting, and bulk refactors, while a frontier model reviews only distilled outcomes, escalates after two cheap failures, and receives diffs/test results rather than full transcripts; it cautions that quality claims are largely self-reported, cache economics require byte-identical prompt prefixes, DeepSeek’s API processes requests in China, and provider throughput/uptime varies widely.
```
