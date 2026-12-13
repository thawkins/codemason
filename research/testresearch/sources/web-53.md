# Web source

- URL: https://www.crusoe.ai/resources/blog/deepseek-v4-1-flash-now-faster-on-crusoe-cloud
- Title: Fast tier for Serverless Inference: DeepSeek V4.1 Flash
- Author(s): -
- Language: English
- Published (UTC): -
- Captured (UTC): 2026-12-11T07:06:53.384452696+00:00
- Relevance: Medium - multiple title terms match query


```text
Crusoe Cloud has added a **Fast tier** to Serverless Inference for latency-critical, user-facing, and agentic workloads, with **DeepSeek V4.1 Flash** as the first supported model. It is selected per request with `"service_tier": "fast"` and keeps the same model ID, API endpoint, rate limits, weights, precision, and output quality, validated on GSM8K, GPQA, and Terminal-Bench 2.1. Crusoe reports Fast tier at **500+ output tokens/sec vs 200** on Standard, and in a 100-request benchmark (about 17K input and 1.5K output tokens per request), median output rose from **~225 to ~980 TPS (~4.4x)**, end-to-end latency fell from **~7.5s to ~2.0s (~3.75x faster)**, time to first token stayed **~430ms**, and coding tasks reached up to **~1300 TPS**. Fast tier carries a per-model price premium, bills at Standard rates if downgraded, and is also available via OpenRouter using `"provider": {"only": ["crusoe/fast"]}`.
```
