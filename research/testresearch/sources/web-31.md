# Web source

- URL: https://deepseekai.guide/api/deepseek-api-rate-limits
- Title: DeepSeek API Rate Limits: How They Actually Work (2026)
- Author(s): -
- Language: English
- Published (UTC): 2026-04-25T13:32:37+00:00
- Captured (UTC): 2026-12-11T07:05:31.584767873+00:00
- Relevance: Medium - multiple title terms match query


```text
DeepSeek’s API rate limits are account-wide concurrency limits, not published RPM/TPM figures: as of October 2026, deepseek-flash allows 2,500 in-flight requests and deepseek-v4-pro allows 500, counted across all API keys until each response completes; exceeding them returns HTTP 429, which can also indicate requests sent too quickly or a QPS limit. DeepSeek offers user_id-based content-safety, KVCache, and scheduling isolation, plus no-cost capacity expansion requests. Requests may receive empty lines or SSE `: keep-alive` comments while waiting, and the server closes the connection if inference has not started after 10 minutes. Recommended handling includes exponential backoff with jitter, an account-wide bounded concurrency pool, a circuit breaker, and reducing work via max_tokens, non-thinking mode, caching, and streaming; legacy deepseek-chat and deepseek-reasoner IDs were scheduled for retirement on 2026-07-24 at 15:59 UTC.
```
