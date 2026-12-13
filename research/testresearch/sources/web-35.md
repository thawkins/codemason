# Web source

- URL: https://github.com/catid/dgx_station_benchmarks/tree/main/deepseek-v4.1-flash
- Title: dgx_station_benchmarks/deepseek-v4.1-flash at main · catid/dgx_station_benchmarks
- Author(s): -
- Language: English
- Published (UTC): -
- Captured (UTC): 2026-12-11T07:05:18.758065244+00:00
- Relevance: Medium - partial query match


```text
The repo benchmarks the official `deepseek-ai/DeepSeek-V4.1-Flash` checkpoint at revision `dba1be0a...`—48 native FP8-dense/FP4-expert shards totaling 510,286,023,000 bytes, larger than one GB300—served across two DGX Stations over dual 400GbE RoCE rails using SGLang (TP2+EP2) and vLLM (TP1×PP2 and TP2), with autoregressive and DSpark speculative decoding. Headline results include 55,992 prompt tok/s for one 128K request with vLLM PP2, 65,966 aggregate prompt tok/s at 64K/C16, 252.9 output tok/s per user at C1 with vLLM PP2+DSpark, and 3,401.6 aggregate output tok/s at C64 with vLLM TP2+DSpark; SGLang with SWA bounded replay reached 39,133 aggregate prompt tok/s at 64K/C16 and 37,674 for a single 128K request. The repo also reports 93.7 GB/s NCCL all-reduce bus bandwidth at 2 GiB over the dual rails with a tuned 8-channel ring.
```
