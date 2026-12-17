# Web source

- URL: https://huggingface.co/deepseek-ai/DeepSeek-V4-Flash?inference_api=true&inference_provider=deepinfra
- Title: deepseek-ai/DeepSeek-V4-Flash · Hugging Face
- Author(s): -
- Language: English
- Published (UTC): -
- Captured (UTC): 2026-12-14T11:16:12.591190709+00:00
- Relevance: Medium - partial query match


```text
DeepSeek-V4 is a preview MoE series with two models: DeepSeek-V4-Pro (1.6T total parameters, 49B activated) and DeepSeek-V4-Flash (284B total, 13B activated), both supporting 1M-token context. Its hybrid CSA+HCA attention cuts 1M-context inference cost versus DeepSeek-V3.2 to 27% of single-token FLOPs and 10% of KV cache for Pro, and adds mHC residual connections and the Muon optimizer; both were pretrained on over 32T tokens and post-trained via domain-specific SFT/RL with GRPO followed by on-policy distillation. DeepSeek-V4-Pro-Max is claimed as the best open-source model, scoring 87.5 MMLU-Pro, 90.1 GPQA Diamond, and 57.9 SimpleQA-Verified, while Flash-Max approaches Pro reasoning with a larger thinking budget but trails on pure knowledge and complex agentic workflows. The repo and weights use the MIT License.
```
