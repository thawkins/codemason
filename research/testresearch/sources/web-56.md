# Web source

- URL: https://modal.com/resources/best-deepseek-v4-flash-api-providers
- Title: Best DeepSeek V4 Flash API Providers in 2027
- Author(s): -
- Language: English
- Published (UTC): -
- Captured (UTC): 2026-12-11T07:06:57.232636364+00:00
- Relevance: Medium - partial query match


```text
The page compares third-party providers serving the original **DeepSeek V4 Flash 0731** checkpoint—a July 2026 open-weight MoE model with **284B total/~13B active parameters**, a **1M-token model-level context**, tool calling, low/high/max reasoning effort, and a **DSpark speculative-decoding** module—after DeepSeek retired it from its first-party API on **Sept. 10, 2026** and redirected the legacy name to **V4.1 Flash**. It profiles **Modal** (Dedicated Endpoints/custom serving; SGLang+DSpark recipe at **268,000 tokens** on one **B300**; SOC 2 Type II, HIPAA BAA, region pinning), **Chutes.ai** and **Phala Network** (TEE/confidential-computing routes with attestation; Phala disclosed that 0731 requests routed via OpenRouter from **Oct. 21 to Nov. 8, 2026** should be treated as exposed), **Together AI** (dedicated 0731 serving after removing it from serverless on **Oct. 22, 2026**), **CoreWeave** (Forge lists **262K** context with reasoning, JSON mode, structured output, and tool calling), and **DeepInfra/Novita.ai** (hosted 0731 APIs advertising **1,048,576-token** context, with scheduling or dedicated options). It stresses that effective context and API features vary by serving implementation—CoreWeave’s **262K** and Modal’s **268,000-token** recipe differ from the 1M model spec—and that provider choice should weigh checkpoint identity, deployment mode, OpenAI compatibility, autoscaling, inference-engine control, and security.
```
